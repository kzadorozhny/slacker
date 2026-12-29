//! Main-thread active-editor coordinator wiring observer, checking engine,
//! click-through underline overlay, non-activating fix panel, status menu, and
//! flash-free write-back (ADR 0001, ADR 0004, ADR 0006, ADR 0009).

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::{Rc, Weak},
    sync::{
        Arc,
        atomic::{AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use dispatch2::{DispatchQueue, DispatchTime};
use objc2::MainThreadMarker;
use slacker_ui::{
    FallbackReason, FixPanelContent, FixPanelPayload, SuggestionBadge, SuggestionContent,
    SuggestionVariantsContent,
};
use tokio::{runtime::Builder as RuntimeBuilder, sync::oneshot};

use crate::{
    active_editor::{
        engine::{
            ActiveEditorEngine, DEFAULT_DEBOUNCE, DraftKind, ObserverEvent, SuggestionSnapshot,
            SuggestionSpan, TextChecker,
        },
        hit_test::UnderlineHit,
        observer::ActiveEditorObserver,
        overlay::{OverlayWindowInfo, UnderlineOverlay},
        soft_ignore::SoftIgnoreTracker,
        writeback::{
            WritebackRequest, WritebackResult, apply_utf16_replacement, execute_writeback,
            large_rewrite_fallback, read_live_draft_state, stale_text_fallback,
        },
    },
    ax::{
        AppInstance, AxFieldEvent, BoundsStrategy, Rect as AxRect, equal_utf16, frontmost_app,
        paragraphs_to_text, strategy_for_app, visible_frame_appkit,
    },
    backend::{BackendKind, FixBackend, FixError},
    menu::{AppState, StatusMenu},
    pasteboard::FlashStyle,
    prefs::{AppEnabled, AppPrefs, FixPanelTriggerMode},
    windows::{
        DismissCause, EditorAppearance, FixPanel, FixPanelTriggerState, PanelRect, PopupTarget,
        TriggerAction, detect_editor_appearance,
    },
};

/// Idle poll interval used only while an opted-in app is frontmost without an attached field.
const IDLE_POLL_INTERVAL: Duration = Duration::from_millis(500);
/// Short grace period before auto-dismissing the panel in `Hover` mode so users
/// can move diagonally across the gap from an underline onto the panel.
const HOVER_DISMISS_GRACE: Duration = Duration::from_millis(150);
/// Minimum differing word threshold for classifying a span as a sentence/selection rewrite.
const MIN_REWRITE_WORDS: usize = 3;
/// Fallback screen anchor when a field's visible frame cannot be resolved.
const DEFAULT_ANCHOR: PanelRect = PanelRect::new(510.0, 420.0, 420.0, 40.0);

static NEXT_COORDINATOR_ID: AtomicU64 = AtomicU64::new(1);

thread_local! {
    /// Main-thread registry so the Tokio event forwarder and dispatch timers can hop back
    /// to AppKit without `unsafe impl Send`.
    static COORDINATOR_REGISTRY: RefCell<HashMap<u64, Weak<ActiveEditorCoordinator>>> =
        RefCell::new(HashMap::new());
}

/// Pure routing decision emitted for one [`ObserverEvent`] from [`ActiveEditorEngine`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CoordinatorAction {
    SetMenuState(AppState),
    ClearOverlays {
        menu_state: AppState,
    },
    SetFailure {
        label: String,
        menu_state: AppState,
    },
    ApplyUnderlines {
        snapshot: SuggestionSnapshot,
    },
    ShowLargeRewrite {
        snapshot: SuggestionSnapshot,
        content: FixPanelContent,
    },
    IgnoreStale,
}

/// Routes an [`ObserverEvent`] against the live focused field ID and text.
pub(crate) fn route_observer_event(
    event: ObserverEvent,
    live_field_id: Option<u64>,
    live_text: Option<&str>,
) -> CoordinatorAction {
    match event {
        ObserverEvent::Preparing(_) => CoordinatorAction::SetMenuState(AppState::Preparing),
        ObserverEvent::Cleared => CoordinatorAction::ClearOverlays {
            menu_state: AppState::Ready,
        },
        ObserverEvent::CheckFailed { error, .. } => {
            let menu_state = if matches!(error, FixError::NotConfigured(_)) {
                AppState::ClaudeNotConfigured
            } else {
                AppState::Ready
            };
            CoordinatorAction::SetFailure {
                label: error.label().to_owned(),
                menu_state,
            }
        }
        ObserverEvent::Suggestions(snapshot) => {
            let is_fresh = live_field_id == Some(snapshot.field_id)
                && live_text.is_some_and(|text| equal_utf16(text, &snapshot.checked_text));
            if !is_fresh {
                return CoordinatorAction::IgnoreStale;
            }
            if let Some(rewritten) = snapshot.large_rewrite.clone() {
                let content = large_rewrite_fallback(&snapshot.checked_text, &rewritten);
                return CoordinatorAction::ShowLargeRewrite { snapshot, content };
            }
            CoordinatorAction::ApplyUnderlines { snapshot }
        }
    }
}

/// Converts a suggestion span and underline hit index into a popup payload.
pub(crate) fn build_suggestion_content(
    span_index: usize,
    span: &SuggestionSpan,
) -> SuggestionContent {
    SuggestionContent {
        paragraph_index: span.paragraph_index,
        span_index,
        start_utf16: span.start_utf16,
        end_utf16: span.end_utf16,
        original: span.original.clone(),
        replacement: span.replacement.clone(),
        explanation: SuggestionContent::default_explanation(&span.original, &span.replacement),
        detail: None,
    }
}

/// Returns `true` when `span` represents a multi-word full-sentence or selection rewrite.
pub(crate) fn is_sentence_or_selection_rewrite(span: &SuggestionSpan) -> bool {
    let orig_words = span.original.split_whitespace().count();
    let repl_words = span.replacement.split_whitespace().count();
    orig_words >= MIN_REWRITE_WORDS || repl_words >= MIN_REWRITE_WORDS
}

/// Builds a [`FixPanelPayload`] for an active-editor span, honoring the 3-state AI
/// backend selection from ADR 0012.
///
/// When `ai_backend` is `Some(_)`, full-sentence / selection rewrites or multi-variant
/// AI rewrites emit `SuggestionVariantsContent` tagged with [`SuggestionBadge::AiRewrite`].
/// When `ai_backend` is `None`, AI rewrite badges are never emitted.
pub(crate) fn build_panel_payload_for_span(
    span_index: usize,
    span: &SuggestionSpan,
    ai_backend: Option<BackendKind>,
    extra_ai_variants: &[String],
) -> FixPanelPayload {
    let primary = build_suggestion_content(span_index, span);
    if let Some(backend) = ai_backend
        && (!extra_ai_variants.is_empty() || is_sentence_or_selection_rewrite(span))
    {
        let mut variants = Vec::with_capacity(1 + extra_ai_variants.len());
        let mut first = primary;
        first.explanation = String::from("Suggested rewrite.");
        first.detail = Some(format!("Via {}", backend.label()));
        variants.push(first);
        for alt in extra_ai_variants {
            let trimmed = alt.trim();
            if trimmed.is_empty() || variants.iter().any(|v| v.replacement == trimmed) {
                continue;
            }
            variants.push(SuggestionContent {
                paragraph_index: span.paragraph_index,
                span_index,
                start_utf16: span.start_utf16,
                end_utf16: span.end_utf16,
                original: span.original.clone(),
                replacement: trimmed.to_owned(),
                explanation: String::from("Alternative rewrite."),
                detail: Some(format!("Via {}", backend.label())),
            });
        }
        return FixPanelPayload::SuggestionVariants(SuggestionVariantsContent {
            badge: SuggestionBadge::AiRewrite,
            initial_index: 0,
            variants,
        });
    }
    FixPanelPayload::Suggestion(primary)
}

/// Builds a full-sentence or selection AI rewrite payload when an AI backend is enabled.
///
/// Returns `None` when `ai_backend` is `None` or `candidates` contains no usable rewrite.
pub(crate) fn build_ai_rewrite_payload(
    paragraph_index: usize,
    start_utf16: usize,
    end_utf16: usize,
    original: &str,
    candidates: &[String],
    ai_backend: Option<BackendKind>,
) -> Option<FixPanelPayload> {
    let backend = ai_backend?;
    let mut variants = Vec::new();
    for candidate in candidates {
        let trimmed = candidate.trim();
        if trimmed.is_empty()
            || trimmed == original
            || variants
                .iter()
                .any(|v: &SuggestionContent| v.replacement == trimmed)
        {
            continue;
        }
        let explanation = if variants.is_empty() {
            String::from("Suggested rewrite.")
        } else {
            String::from("Alternative rewrite.")
        };
        variants.push(SuggestionContent {
            paragraph_index,
            span_index: 0,
            start_utf16,
            end_utf16,
            original: original.to_owned(),
            replacement: trimmed.to_owned(),
            explanation,
            detail: Some(format!("Via {}", backend.label())),
        });
    }
    if variants.is_empty() {
        return None;
    }
    Some(FixPanelPayload::SuggestionVariants(
        SuggestionVariantsContent {
            badge: SuggestionBadge::AiRewrite,
            initial_index: 0,
            variants,
        },
    ))
}

/// Filters soft-ignored suggestions out of a snapshot without altering `checked_text`.
pub(crate) fn filter_soft_ignored_snapshot(
    mut snapshot: SuggestionSnapshot,
    soft_ignores: &SoftIgnoreTracker,
    now: Instant,
) -> SuggestionSnapshot {
    snapshot.suggestions = soft_ignores.filter_suggestions(snapshot.suggestions, now);
    snapshot
}

/// Removes an ignored span from the active snapshot and returns whether anything changed.
pub(crate) fn remove_ignored_span(
    snapshot: &mut SuggestionSnapshot,
    suggestion: &SuggestionContent,
) -> bool {
    let before = snapshot.suggestions.len();
    snapshot.suggestions.retain(|span| {
        !(span.start_utf16 == suggestion.start_utf16
            && span.end_utf16 == suggestion.end_utf16
            && span.original == suggestion.original)
    });
    snapshot.suggestions.len() != before
}

/// Coordinates active-editor observation, background Tokio checking, underlines,
/// suggestion/fallback popups, soft-ignore backoff, trigger modes, status menu updates,
/// and write-back on the main thread.
pub(crate) struct ActiveEditorCoordinator {
    id: u64,
    mtm: MainThreadMarker,
    observer: RefCell<ActiveEditorObserver>,
    overlay: RefCell<UnderlineOverlay>,
    fix_panel: Rc<FixPanel>,
    status_menu: Rc<StatusMenu>,
    active_snapshot: RefCell<Option<SuggestionSnapshot>>,
    last_anchor: RefCell<Option<PanelRect>>,
    attached_field_id: Cell<Option<u64>>,
    pending_reposition: Cell<bool>,
    idle_poll_scheduled: Cell<bool>,
    trigger_state: RefCell<FixPanelTriggerState>,
    hover_dismiss_gen: Cell<u64>,
    soft_ignores: RefCell<SoftIgnoreTracker>,
    ai_backend: Cell<Option<BackendKind>>,
    shutdown_tx: RefCell<Option<oneshot::Sender<()>>>,
    runtime_thread: RefCell<Option<std::thread::JoinHandle<()>>>,
}

impl std::fmt::Debug for ActiveEditorCoordinator {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ActiveEditorCoordinator")
            .field("id", &self.id)
            .field("has_snapshot", &self.active_snapshot.borrow().is_some())
            .field("attached_field_id", &self.attached_field_id.get())
            .field("trigger_mode", &self.trigger_state.borrow().mode())
            .field("ai_backend", &self.ai_backend.get())
            .finish_non_exhaustive()
    }
}

impl ActiveEditorCoordinator {
    /// Starts the background Tokio checking runtime and wires all main-thread observers,
    /// overlays, and fix-panel callbacks.
    pub(crate) fn new(
        mtm: MainThreadMarker,
        status_menu: Rc<StatusMenu>,
        fix_panel: Rc<FixPanel>,
    ) -> Result<Rc<Self>, std::io::Error> {
        let prefs = AppPrefs::standard();
        let ai_backend = prefs.ai_backend();
        let trigger_mode = prefs.fix_panel_trigger_mode();

        let runtime = RuntimeBuilder::new_current_thread().enable_all().build()?;
        let checker = activate_checker(ai_backend);
        let (engine, mut event_rx) =
            ActiveEditorEngine::new(checker, DEFAULT_DEBOUNCE, runtime.handle());

        let id = NEXT_COORDINATOR_ID.fetch_add(1, Ordering::Relaxed);
        let forwarder_task = runtime.handle().spawn(async move {
            while let Some(event) = event_rx.recv().await {
                DispatchQueue::main().exec_async(move || {
                    with_coordinator(id, |coord| coord.handle_observer_event(event));
                });
            }
        });

        let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
        let runtime_thread = std::thread::Builder::new()
            .name(String::from("slacker-editor-rt"))
            .spawn(move || {
                runtime.block_on(async move {
                    let _ = shutdown_rx.await;
                    forwarder_task.abort();
                });
            })?;

        let menu_for_opt_in = Rc::clone(&status_menu);
        let observer = ActiveEditorObserver::new(engine, move |bundle_id| {
            menu_for_opt_in.is_app_enabled(bundle_id)
        });
        let overlay = UnderlineOverlay::new(mtm);
        overlay.set_trigger_mode(trigger_mode);

        let coord = Rc::new(Self {
            id,
            mtm,
            observer: RefCell::new(observer),
            overlay: RefCell::new(overlay),
            fix_panel,
            status_menu,
            active_snapshot: RefCell::new(None),
            last_anchor: RefCell::new(None),
            attached_field_id: Cell::new(None),
            pending_reposition: Cell::new(false),
            idle_poll_scheduled: Cell::new(false),
            trigger_state: RefCell::new(FixPanelTriggerState::new(trigger_mode)),
            hover_dismiss_gen: Cell::new(0),
            soft_ignores: RefCell::new(SoftIgnoreTracker::new()),
            ai_backend: Cell::new(ai_backend),
            shutdown_tx: RefCell::new(Some(shutdown_tx)),
            runtime_thread: RefCell::new(Some(runtime_thread)),
        });

        COORDINATOR_REGISTRY.with_borrow_mut(|registry| {
            registry.insert(id, Rc::downgrade(&coord));
        });

        coord.install_callbacks();
        coord.poll_and_attach();
        Ok(coord)
    }

    /// Switches the active AI backend (`None`, `Claude`, or `AppleIntelligence`) per ADR 0012.
    #[expect(dead_code, reason = "wired into Settings backend selector")]
    pub(crate) fn set_ai_backend(&self, backend: Option<BackendKind>) {
        if self.ai_backend.replace(backend) == backend {
            return;
        }
        let checker = activate_checker(backend);
        if backend.is_none() {
            self.overlay.borrow_mut().clear();
            self.fix_panel.hide();
            self.active_snapshot.borrow_mut().take();
            let _ = self
                .trigger_state
                .borrow_mut()
                .on_dismiss(DismissCause::CloseButton);
            self.cancel_hover_dismiss();
        }
        self.observer.borrow().set_checker(checker);
    }

    /// Updates the active fix-panel trigger/dismissal mode (`Hover` or `RightClick`).
    #[expect(dead_code, reason = "wired into Settings trigger mode picker")]
    pub(crate) fn set_trigger_mode(&self, mode: FixPanelTriggerMode) {
        self.overlay.borrow().set_trigger_mode(mode);
        let action = self.trigger_state.borrow_mut().set_mode(mode);
        self.apply_trigger_action(action);
    }

    /// Displays a full-sentence or selection AI rewrite in the fix panel when an AI
    /// backend is enabled per ADR 0012.
    #[expect(dead_code, reason = "wired into selection rewrite hotkey/menu trigger")]
    pub(crate) fn show_selection_ai_rewrite(
        &self,
        anchor: PanelRect,
        start_utf16: usize,
        end_utf16: usize,
        original: &str,
        candidates: &[String],
    ) {
        let Some(payload) = build_ai_rewrite_payload(
            0,
            start_utf16,
            end_utf16,
            original,
            candidates,
            self.ai_backend.get(),
        ) else {
            return;
        };
        let Some((app, field_id, field)) = self.observer.borrow().focused_field() else {
            return;
        };
        let appearance = detect_editor_appearance(Some(&field), Some(&app.bundle_id), start_utf16);
        let checked_text = match read_live_draft_state(&field) {
            crate::active_editor::writeback::LiveDraftState::Plain(paragraphs) => {
                paragraphs_to_text(&paragraphs)
            }
            crate::active_editor::writeback::LiveDraftState::Rich(text) => text,
            crate::active_editor::writeback::LiveDraftState::Unreadable => return,
        };
        *self.last_anchor.borrow_mut() = Some(anchor);
        let _ = self.trigger_state.borrow_mut().on_show_fallback();
        self.fix_panel.show_payload_for_target(
            anchor,
            payload,
            PopupTarget {
                field_id,
                checked_text,
            },
            appearance,
        );
    }

    fn install_callbacks(self: &Rc<Self>) {
        self.install_observer_callbacks();
        self.install_overlay_callbacks();
        self.install_panel_callbacks();
    }

    fn install_observer_callbacks(self: &Rc<Self>) {
        // Observer callbacks never re-borrow `self.observer` because `poll_frontmost()`
        // invokes them synchronously while holding a mutable borrow.
        let weak_text = Rc::downgrade(self);
        let weak_geom = Rc::downgrade(self);
        let weak_clear = Rc::downgrade(self);
        let weak_workspace = Rc::downgrade(self);
        let mut observer = self.observer.borrow_mut();
        observer.on_text_changed(move |field_id, live_text| {
            if let Some(coord) = weak_text.upgrade() {
                coord.handle_text_changed(field_id, live_text);
            }
        });
        observer.on_geometry_changed(move |_field_id| {
            if let Some(coord) = weak_geom.upgrade() {
                coord.pending_reposition.set(true);
            }
        });
        observer.on_focus_cleared(move || {
            if let Some(coord) = weak_clear.upgrade() {
                coord.handle_focus_cleared();
            }
        });
        observer.install_workspace_observer(move || {
            if let Some(coord) = weak_workspace.upgrade() {
                coord.poll_and_attach();
            }
        });
    }

    fn install_overlay_callbacks(self: &Rc<Self>) {
        let weak_hover = Rc::downgrade(self);
        let weak_click = Rc::downgrade(self);
        let weak_right_click = Rc::downgrade(self);
        let overlay = self.overlay.borrow();
        overlay.on_hover(move |hit| {
            if let Some(coord) = weak_hover.upgrade() {
                let span = hit.as_ref().map(|h| (h.field_id, h.span_index));
                let action = coord.trigger_state.borrow_mut().on_hover_highlight(span);
                if let (TriggerAction::ShowSuggestion { .. }, Some(hit)) = (action, hit) {
                    coord.cancel_hover_dismiss();
                    coord.show_suggestion_popup(&hit);
                } else {
                    coord.apply_trigger_action(action);
                }
            }
        });
        overlay.on_click(move |hit| {
            if let Some(coord) = weak_click.upgrade() {
                let action = coord
                    .trigger_state
                    .borrow_mut()
                    .on_left_click_highlight((hit.field_id, hit.span_index));
                if matches!(action, TriggerAction::ShowSuggestion { .. }) {
                    coord.cancel_hover_dismiss();
                    coord.show_suggestion_popup(&hit);
                }
            }
        });
        overlay.on_right_click(move |hit| {
            if let Some(coord) = weak_right_click.upgrade() {
                let action = coord
                    .trigger_state
                    .borrow_mut()
                    .on_right_click_highlight((hit.field_id, hit.span_index));
                if matches!(action, TriggerAction::ShowSuggestion { .. }) {
                    coord.cancel_hover_dismiss();
                    coord.show_suggestion_popup(&hit);
                }
            }
        });
    }

    fn install_panel_callbacks(self: &Rc<Self>) {
        let weak_apply = Rc::downgrade(self);
        self.fix_panel.on_apply(move |suggestion| {
            if let Some(coord) = weak_apply.upgrade() {
                coord.cancel_hover_dismiss();
                let _ = coord
                    .trigger_state
                    .borrow_mut()
                    .on_dismiss(DismissCause::Apply);
                coord.handle_apply(suggestion);
            }
        });

        let weak_copy = Rc::downgrade(self);
        self.fix_panel.on_copy(move |_copied_text| {
            // `FixPanel` writes via `pasteboard::copy_text` before invoking this hook.
            if let Some(coord) = weak_copy.upgrade() {
                coord.cancel_hover_dismiss();
                let _ = coord
                    .trigger_state
                    .borrow_mut()
                    .on_dismiss(DismissCause::Copy);
                coord.status_menu.flash(FlashStyle::Copied);
            }
        });

        let weak_dismiss = Rc::downgrade(self);
        self.fix_panel.on_dismiss(move || {
            // Closing via `[×]`, Escape, or outside click never records soft-ignore.
            if let Some(coord) = weak_dismiss.upgrade() {
                coord.cancel_hover_dismiss();
                let _ = coord
                    .trigger_state
                    .borrow_mut()
                    .on_dismiss(DismissCause::CloseButton);
            }
        });

        let weak_ignore = Rc::downgrade(self);
        self.fix_panel.on_ignore(move |suggestion| {
            if let Some(coord) = weak_ignore.upgrade() {
                coord.cancel_hover_dismiss();
                let _ = coord
                    .trigger_state
                    .borrow_mut()
                    .on_dismiss(DismissCause::Ignore);
                coord.handle_ignore(suggestion);
            }
        });

        let weak_panel_hover = Rc::downgrade(self);
        self.fix_panel.on_panel_hover(move |presence| {
            if let Some(coord) = weak_panel_hover.upgrade() {
                let action = coord
                    .trigger_state
                    .borrow_mut()
                    .on_pointer_in_panel(presence);
                coord.apply_trigger_action(action);
            }
        });
    }

    /// Handles an app opt-in toggle from the menu bar.
    pub(crate) fn on_app_toggle(self: &Rc<Self>, bundle_id: &str, state: AppEnabled) {
        if state == AppEnabled::Disabled {
            self.observer.borrow_mut().on_app_disabled(bundle_id);
            self.attached_field_id.set(None);
        }
        self.poll_and_attach();
    }

    /// Handles an Accessibility trust transition from the menu bar.
    pub(crate) fn on_trust_change(self: &Rc<Self>) {
        self.attached_field_id.set(None);
        self.poll_and_attach();
    }

    /// Polls the frontmost app, updates overlays/popups, and ensures an `AXObserver`
    /// is attached whenever a new focused field becomes active.
    pub(crate) fn poll_and_attach(self: &Rc<Self>) {
        self.pending_reposition.set(false);
        self.observer.borrow_mut().poll_frontmost();

        if self.pending_reposition.replace(false) {
            self.reposition_overlay();
        }

        let focused = self.observer.borrow().focused_field();
        let next_field_id = focused.as_ref().map(|(_, id, _)| *id);
        if next_field_id != self.attached_field_id.get() {
            self.attached_field_id.set(next_field_id);
            if next_field_id.is_some() {
                let weak = Rc::downgrade(self);
                self.observer
                    .borrow_mut()
                    .attach_ax_observer(self.mtm, move |event| {
                        if let Some(coord) = weak.upgrade() {
                            coord.handle_ax_event(event);
                        }
                    });
            }
        }

        if next_field_id.is_none()
            && frontmost_app().is_some_and(|app| self.status_menu.is_app_enabled(&app.bundle_id))
        {
            self.schedule_idle_poll();
        }
    }

    /// Snapshots live underline overlay window properties for opt-in Tier 3 smoke verification.
    pub(crate) fn overlay_window_info(&self) -> OverlayWindowInfo {
        self.overlay.borrow().window_info()
    }

    /// Shows a single underline bar inside `rect` for opt-in Tier 3 smoke verification.
    pub(crate) fn show_smoke_test_overlay(&self, rect: AxRect) {
        self.overlay.borrow_mut().show_smoke_test_rect(rect);
    }

    /// Hides any active overlay panel for opt-in Tier 3 smoke verification.
    pub(crate) fn clear_smoke_test_overlay(&self) {
        self.overlay.borrow_mut().force_hide();
    }

    /// Releases Chromium AX activation flags and hides active overlays before exit.
    pub(crate) fn shutdown(&self) {
        self.observer.borrow_mut().shutdown();
        if let Some(tx) = self.shutdown_tx.borrow_mut().take() {
            let _ = tx.send(());
        }
        self.overlay.borrow_mut().clear();
        self.fix_panel.hide();
        self.active_snapshot.borrow_mut().take();
        self.attached_field_id.set(None);
        if let Some(handle) = self.runtime_thread.borrow_mut().take() {
            let _ = handle.join();
        }
    }

    fn handle_text_changed(&self, field_id: u64, live_text: &str) {
        self.overlay
            .borrow_mut()
            .on_text_changed(field_id, live_text);
        self.fix_panel.on_target_text_changed(field_id, live_text);
        let mut active = self.active_snapshot.borrow_mut();
        if active
            .as_ref()
            .is_some_and(|s| s.field_id == field_id && !equal_utf16(&s.checked_text, live_text))
        {
            *active = None;
        }
    }

    fn handle_focus_cleared(&self) {
        self.overlay.borrow_mut().clear();
        self.fix_panel.on_target_focus_changed(None);
        self.active_snapshot.borrow_mut().take();
        self.attached_field_id.set(None);
    }

    fn handle_ax_event(self: &Rc<Self>, event: AxFieldEvent) {
        match event {
            AxFieldEvent::MovedOrResized => self.reposition_overlay(),
            AxFieldEvent::ValueChanged
            | AxFieldEvent::FocusChanged
            | AxFieldEvent::ElementDestroyed => self.poll_and_attach(),
        }
    }

    fn reposition_overlay(&self) {
        let Some((app, field_id, field)) = self.observer.borrow().focused_field() else {
            return;
        };
        let kind = self
            .active_snapshot
            .borrow()
            .as_ref()
            .filter(|snapshot| snapshot.field_id == field_id)
            .map_or(DraftKind::Rich, |snapshot| snapshot.kind);
        let strategy = strategy_for_instance(&app);
        self.overlay
            .borrow_mut()
            .reposition(field_id, &field, kind, &app.bundle_id, strategy);
    }

    fn handle_observer_event(&self, event: ObserverEvent) {
        let is_suggestions = matches!(event, ObserverEvent::Suggestions(_));
        let focused = is_suggestions
            .then(|| self.observer.borrow().focused_field())
            .flatten();
        let live_field_id = focused.as_ref().map(|(_, id, _)| *id);
        let live_text =
            focused
                .as_ref()
                .and_then(|(_, _, field)| match read_live_draft_state(field) {
                    crate::active_editor::writeback::LiveDraftState::Plain(paragraphs) => {
                        Some(paragraphs_to_text(&paragraphs))
                    }
                    crate::active_editor::writeback::LiveDraftState::Rich(text) => Some(text),
                    crate::active_editor::writeback::LiveDraftState::Unreadable => None,
                });

        match route_observer_event(event, live_field_id, live_text.as_deref()) {
            CoordinatorAction::SetMenuState(state) => self.status_menu.set_state(state),
            CoordinatorAction::ClearOverlays { menu_state } => {
                self.overlay.borrow_mut().clear();
                self.fix_panel.on_target_focus_changed(None);
                self.active_snapshot.borrow_mut().take();
                self.status_menu.set_state(menu_state);
            }
            CoordinatorAction::SetFailure { label, menu_state } => {
                self.status_menu.set_last_failure(Some(label));
                self.status_menu.set_state(menu_state);
            }
            CoordinatorAction::ApplyUnderlines { snapshot } => {
                self.status_menu.set_last_failure(None);
                self.status_menu.set_state(AppState::Ready);
                let filtered = filter_soft_ignored_snapshot(
                    snapshot,
                    &self.soft_ignores.borrow(),
                    Instant::now(),
                );
                if filtered.suggestions.is_empty() {
                    self.overlay.borrow_mut().clear();
                    *self.active_snapshot.borrow_mut() = Some(filtered);
                } else if let Some((app, _, field)) = focused {
                    let strategy = strategy_for_instance(&app);
                    self.overlay
                        .borrow_mut()
                        .apply_suggestions(&field, &filtered, strategy);
                    *self.active_snapshot.borrow_mut() = Some(filtered);
                }
            }
            CoordinatorAction::ShowLargeRewrite { snapshot, content } => {
                self.status_menu.set_last_failure(None);
                self.status_menu.set_state(AppState::Ready);
                self.overlay.borrow_mut().clear();
                let anchor = focused
                    .as_ref()
                    .and_then(|(_, _, field)| visible_frame_appkit(field, self.mtm))
                    .map_or_else(|| self.fallback_anchor(), panel_rect_from_ns);
                let appearance =
                    focused
                        .as_ref()
                        .map_or(EditorAppearance::System, |(app, _, field)| {
                            detect_editor_appearance(Some(field), Some(&app.bundle_id), 0)
                        });
                *self.last_anchor.borrow_mut() = Some(anchor);
                *self.active_snapshot.borrow_mut() = Some(snapshot);
                self.cancel_hover_dismiss();
                let _ = self.trigger_state.borrow_mut().on_show_fallback();
                self.fix_panel
                    .show_with_appearance(anchor, content, appearance);
                self.status_menu.flash(FlashStyle::Fallback);
            }
            CoordinatorAction::IgnoreStale => {}
        }
    }

    fn show_suggestion_popup(&self, hit: &UnderlineHit) {
        let (payload, checked_text, start_utf16) = {
            let overlay = self.overlay.borrow();
            let Some(span) = overlay.active_suggestion_for(hit.span_index) else {
                return;
            };
            let Some(checked_text) = overlay.active_checked_text().map(str::to_owned) else {
                return;
            };
            let payload =
                build_panel_payload_for_span(hit.span_index, span, self.ai_backend.get(), &[]);
            (payload, checked_text, span.start_utf16)
        };
        let appearance = self.observer.borrow().focused_field().map_or(
            EditorAppearance::System,
            |(app, _, field)| {
                detect_editor_appearance(Some(&field), Some(&app.bundle_id), start_utf16)
            },
        );
        let anchor = panel_rect(hit.anchor_rect);
        *self.last_anchor.borrow_mut() = Some(anchor);
        self.fix_panel.show_payload_for_target(
            anchor,
            payload,
            PopupTarget {
                field_id: hit.field_id,
                checked_text,
            },
            appearance,
        );
    }

    fn handle_ignore(&self, suggestion: &SuggestionContent) {
        let _cooldown = self
            .soft_ignores
            .borrow_mut()
            .record_ignore(suggestion, Instant::now());
        let updated = {
            let mut active = self.active_snapshot.borrow_mut();
            let Some(snapshot) = active.as_mut() else {
                return;
            };
            if !remove_ignored_span(snapshot, suggestion) {
                return;
            }
            snapshot.clone()
        };
        if updated.suggestions.is_empty() {
            self.overlay.borrow_mut().clear();
        } else if let Some((app, _, field)) = self.observer.borrow().focused_field() {
            let strategy = strategy_for_instance(&app);
            self.overlay
                .borrow_mut()
                .apply_suggestions(&field, &updated, strategy);
        }
    }

    fn apply_trigger_action(&self, action: TriggerAction) {
        match action {
            TriggerAction::None | TriggerAction::ShowSuggestion { .. } => {}
            TriggerAction::CancelHoverDismiss => self.cancel_hover_dismiss(),
            TriggerAction::ScheduleHoverDismiss => self.schedule_hover_dismiss(),
            TriggerAction::Dismiss => {
                self.cancel_hover_dismiss();
                self.fix_panel.hide();
            }
        }
    }

    fn cancel_hover_dismiss(&self) {
        self.hover_dismiss_gen
            .set(self.hover_dismiss_gen.get().wrapping_add(1));
    }

    fn schedule_hover_dismiss(&self) {
        let generation = self.hover_dismiss_gen.get().wrapping_add(1);
        self.hover_dismiss_gen.set(generation);
        let Ok(when) = DispatchTime::try_from(HOVER_DISMISS_GRACE) else {
            return;
        };
        let id = self.id;
        let _ = DispatchQueue::main().after(when, move || {
            with_coordinator(id, |coord| {
                if coord.hover_dismiss_gen.get() != generation {
                    return;
                }
                let action = coord.trigger_state.borrow_mut().on_hover_dismiss_timeout();
                if action == TriggerAction::Dismiss {
                    coord.fix_panel.hide();
                }
            });
        });
    }

    fn handle_apply(self: &Rc<Self>, suggestion: &SuggestionContent) {
        let snapshot = self.active_snapshot.borrow().clone();
        let focused = self.observer.borrow().focused_field();
        let (Some(snapshot), Some((app, field_id, field))) = (snapshot, focused) else {
            let anchor = self.fallback_anchor();
            self.show_fallback(anchor, stale_text_fallback(&suggestion.replacement, None));
            return;
        };
        let anchor = resolve_apply_fallback_anchor(
            *self.last_anchor.borrow(),
            visible_frame_appkit(&field, self.mtm).map(panel_rect_from_ns),
        );
        if field_id != snapshot.field_id {
            self.show_fallback(anchor, stale_text_fallback(&suggestion.replacement, None));
            return;
        }
        let Some(corrected_text) = apply_utf16_replacement(
            &snapshot.checked_text,
            suggestion.start_utf16,
            suggestion.end_utf16,
            &suggestion.replacement,
        ) else {
            self.show_fallback(
                anchor,
                FixPanelContent {
                    reason: FallbackReason::RichDraftMarkerOrFocusFailed,
                    suggested_text: suggestion.replacement.clone(),
                    detail: Some(String::from("Suggestion span is no longer valid.")),
                },
            );
            return;
        };

        let request = WritebackRequest {
            app,
            field_id,
            kind: snapshot.kind,
            checked_text: snapshot.checked_text,
            corrected_text,
        };
        match execute_writeback(&field, &request) {
            WritebackResult::Applied | WritebackResult::Unchanged => {
                self.overlay.borrow_mut().clear();
                self.active_snapshot.borrow_mut().take();
                self.poll_and_attach();
            }
            WritebackResult::Fallback(content) => self.show_fallback(anchor, content),
        }
    }

    fn show_fallback(&self, anchor: PanelRect, content: FixPanelContent) {
        let appearance = self
            .observer
            .borrow()
            .focused_field()
            .map_or(EditorAppearance::System, |(app, _, field)| {
                detect_editor_appearance(Some(&field), Some(&app.bundle_id), 0)
            });
        *self.last_anchor.borrow_mut() = Some(anchor);
        self.cancel_hover_dismiss();
        let _ = self.trigger_state.borrow_mut().on_show_fallback();
        self.fix_panel
            .show_with_appearance(anchor, content, appearance);
        self.status_menu.flash(FlashStyle::Fallback);
    }

    fn fallback_anchor(&self) -> PanelRect {
        self.last_anchor.borrow().unwrap_or(DEFAULT_ANCHOR)
    }
}

fn resolve_apply_fallback_anchor(
    last_anchor: Option<PanelRect>,
    field_frame: Option<PanelRect>,
) -> PanelRect {
    last_anchor.or(field_frame).unwrap_or(DEFAULT_ANCHOR)
}

impl ActiveEditorCoordinator {
    fn schedule_idle_poll(&self) {
        if self.idle_poll_scheduled.replace(true) {
            return;
        }
        let Ok(when) = DispatchTime::try_from(IDLE_POLL_INTERVAL) else {
            self.idle_poll_scheduled.set(false);
            return;
        };
        let id = self.id;
        let _ = DispatchQueue::main().after(when, move || {
            with_coordinator(id, |coord| {
                coord.idle_poll_scheduled.set(false);
                if coord.attached_field_id.get().is_none() {
                    coord.poll_and_attach();
                }
            });
        });
    }
}

impl Drop for ActiveEditorCoordinator {
    fn drop(&mut self) {
        COORDINATOR_REGISTRY.with_borrow_mut(|registry| {
            registry.remove(&self.id);
        });
        self.shutdown();
    }
}

fn activate_checker(backend: Option<BackendKind>) -> Option<Arc<dyn TextChecker>> {
    let kind = backend?;
    let checker: Arc<dyn TextChecker> = Arc::new(FixBackend::activate(kind));
    Some(checker)
}

fn strategy_for_instance(app: &AppInstance) -> BoundsStrategy {
    frontmost_app()
        .filter(|running| running.pid == app.pid)
        .map_or(BoundsStrategy::RangeFirst, |running| {
            strategy_for_app(&running)
        })
}

fn with_coordinator(id: u64, f: impl FnOnce(&Rc<ActiveEditorCoordinator>)) {
    let weak = COORDINATOR_REGISTRY.with_borrow(|registry| registry.get(&id).cloned());
    if let Some(coord) = weak.and_then(|w| w.upgrade()) {
        f(&coord);
    }
}

const fn panel_rect(rect: crate::ax::Rect) -> PanelRect {
    PanelRect::new(rect.x, rect.y, rect.width, rect.height)
}

const fn panel_rect_from_ns(rect: objc2_foundation::NSRect) -> PanelRect {
    PanelRect::new(
        rect.origin.x,
        rect.origin.y,
        rect.size.width,
        rect.size.height,
    )
}

#[cfg(test)]
mod tests {
    use crate::ax::AppInstance;

    use super::*;

    fn snapshot(
        field_id: u64,
        checked_text: &str,
        large_rewrite: Option<&str>,
    ) -> SuggestionSnapshot {
        SuggestionSnapshot {
            app: AppInstance {
                pid: 42,
                bundle_id: String::from("com.tinyspeck.slackmacgap"),
            },
            field_id,
            checked_text: checked_text.to_owned(),
            kind: DraftKind::Plain,
            suggestions: vec![SuggestionSpan {
                paragraph_index: 0,
                start_utf16: 0,
                end_utf16: 3,
                original: String::from("teh"),
                replacement: String::from("the"),
            }],
            large_rewrite: large_rewrite.map(str::to_owned),
        }
    }

    #[test]
    fn routes_observer_events_for_preparing_cleared_failures_and_suggestions() {
        let app = AppInstance {
            pid: 42,
            bundle_id: String::from("com.tinyspeck.slackmacgap"),
        };

        assert_eq!(
            route_observer_event(ObserverEvent::Preparing(app.clone()), None, None),
            CoordinatorAction::SetMenuState(AppState::Preparing),
            "Preparing maps to menu Preparing state"
        );

        assert_eq!(
            route_observer_event(ObserverEvent::Cleared, Some(1), Some("hi")),
            CoordinatorAction::ClearOverlays {
                menu_state: AppState::Ready,
            },
            "Cleared hides overlays and restores Ready"
        );

        assert_eq!(
            route_observer_event(
                ObserverEvent::CheckFailed {
                    app: app.clone(),
                    error: FixError::NotConfigured(String::from("missing key")),
                },
                Some(1),
                Some("hi"),
            ),
            CoordinatorAction::SetFailure {
                label: String::from("Claude not configured"),
                menu_state: AppState::ClaudeNotConfigured,
            },
            "NotConfigured sets ClaudeNotConfigured state"
        );

        assert_eq!(
            route_observer_event(
                ObserverEvent::CheckFailed {
                    app,
                    error: FixError::Timeout,
                },
                Some(1),
                Some("hi"),
            ),
            CoordinatorAction::SetFailure {
                label: String::from("Timed out"),
                menu_state: AppState::Ready,
            },
            "transient error keeps Ready state with last failure label"
        );
    }

    #[test]
    fn ignores_stale_suggestions_and_routes_large_rewrite_to_fallback() {
        let snap = snapshot(7, "teh cat", None);
        assert_eq!(
            route_observer_event(
                ObserverEvent::Suggestions(snap.clone()),
                Some(8),
                Some("teh cat"),
            ),
            CoordinatorAction::IgnoreStale,
            "different field_id must be ignored"
        );
        assert_eq!(
            route_observer_event(
                ObserverEvent::Suggestions(snap.clone()),
                Some(7),
                Some("teh dog"),
            ),
            CoordinatorAction::IgnoreStale,
            "changed live text must be ignored"
        );
        assert_eq!(
            route_observer_event(
                ObserverEvent::Suggestions(snap.clone()),
                Some(7),
                Some("teh cat"),
            ),
            CoordinatorAction::ApplyUnderlines { snapshot: snap },
            "fresh snapshot applies underlines"
        );

        let rewrite = "one two three four five six SEVEN EIGHT NINE TEN";
        let orig = "one two three four five six seven eight nine ten";
        let large_snap = snapshot(7, orig, Some(rewrite));
        match route_observer_event(ObserverEvent::Suggestions(large_snap), Some(7), Some(orig)) {
            CoordinatorAction::ShowLargeRewrite { content, .. } => {
                assert_eq!(
                    content.reason,
                    FallbackReason::LargeRewrite {
                        distance_percent: Some(40),
                    },
                    "large_rewrite should route to LargeRewrite fallback with percentage"
                );
                assert_eq!(content.suggested_text, rewrite, "rewritten text preserved");
            }
            other => panic!("expected ShowLargeRewrite, got {other:?}"),
        }
    }

    #[test]
    fn reports_per_paragraph_percent_or_none_for_multi_paragraph_large_rewrite() {
        let unchanged = "alpha beta gamma delta epsilon zeta eta theta iota kappa";
        let orig_para = "one two three four five six seven eight nine ten";
        let rewritten_para = "one two three four five six SEVEN EIGHT NINE TEN";
        let orig = format!("{unchanged}\n{unchanged}\n{unchanged}\n{orig_para}");
        let rewritten = format!("{unchanged}\n{unchanged}\n{unchanged}\n{rewritten_para}");

        let snap = snapshot(7, &orig, Some(&rewritten));
        match route_observer_event(ObserverEvent::Suggestions(snap), Some(7), Some(&orig)) {
            CoordinatorAction::ShowLargeRewrite { content, .. } => {
                assert_eq!(
                    content.reason,
                    FallbackReason::LargeRewrite {
                        distance_percent: Some(40),
                    },
                    "per-paragraph 40% rewrite must not report misleading 10% whole-draft value"
                );
            }
            other => panic!("expected ShowLargeRewrite, got {other:?}"),
        }

        // Paragraph-count mismatch with whole-draft <= 30% reports None rather than <= 30%.
        let orig_mismatch = format!("{unchanged}\n{unchanged}\n{orig_para}");
        let rewritten_mismatch = format!("{unchanged}\n{unchanged}\n{orig_para}\nextra");
        let mismatch_snap = snapshot(7, &orig_mismatch, Some(&rewritten_mismatch));
        match route_observer_event(
            ObserverEvent::Suggestions(mismatch_snap),
            Some(7),
            Some(&orig_mismatch),
        ) {
            CoordinatorAction::ShowLargeRewrite { content, .. } => {
                assert_eq!(
                    content.reason,
                    FallbackReason::LargeRewrite {
                        distance_percent: None,
                    },
                    "never report <= 30% for a large_rewrite fallback"
                );
            }
            other => panic!("expected ShowLargeRewrite, got {other:?}"),
        }
    }

    #[test]
    fn builds_suggestion_popup_content_from_span() {
        let span = SuggestionSpan {
            paragraph_index: 1,
            start_utf16: 12,
            end_utf16: 15,
            original: String::from("teh"),
            replacement: String::from("the"),
        };
        let content = build_suggestion_content(3, &span);
        assert_eq!(content.paragraph_index, 1, "paragraph index preserved");
        assert_eq!(content.span_index, 3, "span index preserved");
        assert_eq!(content.start_utf16, 12, "start_utf16 preserved");
        assert_eq!(content.end_utf16, 15, "end_utf16 preserved");
        assert_eq!(content.original, "teh", "original preserved");
        assert_eq!(content.replacement, "the", "replacement preserved");
        assert_eq!(
            content.explanation, "Replace \"teh\" with \"the\".",
            "default explanation populated"
        );
    }

    #[test]
    fn wires_ai_rewrite_payloads_based_on_three_state_backend_and_variants() {
        let typo = SuggestionSpan {
            paragraph_index: 0,
            start_utf16: 0,
            end_utf16: 3,
            original: String::from("teh"),
            replacement: String::from("the"),
        };
        let sentence = SuggestionSpan {
            paragraph_index: 0,
            start_utf16: 0,
            end_utf16: 24,
            original: String::from("this sentence are broken"),
            replacement: String::from("this sentence is fixed"),
        };

        // Disabled AI backend never emits AI Rewrite payloads.
        assert!(
            matches!(
                build_panel_payload_for_span(0, &sentence, None, &[]),
                FixPanelPayload::Suggestion(_)
            ),
            "disabled backend must emit plain Suggestion"
        );
        assert_eq!(
            build_ai_rewrite_payload(
                0,
                0,
                24,
                "this sentence are broken",
                &[String::from("this sentence is fixed")],
                None
            ),
            None,
            "disabled backend suppresses selection AI rewrites"
        );

        // Enabled AI backend keeps localized typos as plain Suggestion,
        // and promotes multi-word / sentence rewrites to AiRewrite badge.
        assert!(
            matches!(
                build_panel_payload_for_span(0, &typo, Some(BackendKind::Claude), &[]),
                FixPanelPayload::Suggestion(_)
            ),
            "single-word typo stays plain Suggestion"
        );
        match build_panel_payload_for_span(0, &sentence, Some(BackendKind::Claude), &[]) {
            FixPanelPayload::SuggestionVariants(group) => {
                assert_eq!(group.badge, SuggestionBadge::AiRewrite);
                assert_eq!(group.variants.len(), 1);
                assert!(!FixPanelPayload::SuggestionVariants(group).has_multiple_variants());
            }
            other => panic!("expected single-variant AiRewrite, got {other:?}"),
        }

        // Multiple unique rewrite variants expose `<` / `>` cycling.
        let alts = vec![
            String::from("this sentence is corrected"),
            String::from("this sentence is fixed"), // duplicate dropped
            String::from("   "),                    // blank dropped
        ];
        match build_panel_payload_for_span(
            0,
            &sentence,
            Some(BackendKind::AppleIntelligence),
            &alts,
        ) {
            FixPanelPayload::SuggestionVariants(group) => {
                assert_eq!(group.badge, SuggestionBadge::AiRewrite);
                assert_eq!(group.variants.len(), 2);
                assert_eq!(group.variants[0].replacement, "this sentence is fixed");
                assert_eq!(group.variants[1].replacement, "this sentence is corrected");
                assert!(FixPanelPayload::SuggestionVariants(group).has_multiple_variants());
            }
            other => panic!("expected multi-variant AiRewrite, got {other:?}"),
        }

        // Selection AI rewrite helper drops unchanged and blank candidates.
        let sel = build_ai_rewrite_payload(
            0,
            0,
            10,
            "old phrase",
            &[
                String::from("old phrase"),
                String::from("better phrase"),
                String::from("cleaner phrase"),
            ],
            Some(BackendKind::Claude),
        )
        .expect("selection rewrite payload");
        match sel {
            FixPanelPayload::SuggestionVariants(group) => {
                assert_eq!(group.badge, SuggestionBadge::AiRewrite);
                assert_eq!(group.variants.len(), 2);
                assert_eq!(group.variants[0].replacement, "better phrase");
                assert_eq!(group.variants[1].replacement, "cleaner phrase");
            }
            other => panic!("expected AiRewrite variants, got {other:?}"),
        }
    }

    #[test]
    fn soft_ignore_hides_span_immediately_and_filters_subsequent_snapshots() {
        let mut tracker = SoftIgnoreTracker::new();
        let now = Instant::now();
        let mut snap = snapshot(7, "teh cat", None);
        let ignored = build_suggestion_content(0, &snap.suggestions[0]);

        assert!(tracker.record_ignore(&ignored, now).is_some());
        assert!(remove_ignored_span(&mut snap, &ignored));
        assert!(
            snap.suggestions.is_empty(),
            "ignored span removed immediately from active snapshot"
        );

        let fresh_snap = snapshot(7, "teh cat", None);
        let filtered = filter_soft_ignored_snapshot(fresh_snap, &tracker, now);
        assert!(
            filtered.suggestions.is_empty(),
            "subsequent snapshot suppresses soft-ignored word during cooldown"
        );
    }

    #[test]
    fn apply_fallback_anchor_prefers_span_rect_over_field_rect() {
        let span_rect = PanelRect::new(220.0, 410.0, 42.0, 18.0);
        let field_rect = PanelRect::new(100.0, 300.0, 600.0, 220.0);

        assert_eq!(
            resolve_apply_fallback_anchor(Some(span_rect), Some(field_rect)),
            span_rect,
            "span anchor must take priority over enclosing edit control frame"
        );
        assert_eq!(
            resolve_apply_fallback_anchor(None, Some(field_rect)),
            field_rect,
            "falls back to edit control frame when no span anchor exists"
        );
        assert_eq!(
            resolve_apply_fallback_anchor(None, None),
            DEFAULT_ANCHOR,
            "falls back to DEFAULT_ANCHOR when neither span nor field frame exists"
        );
    }
}
