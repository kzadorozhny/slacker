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
use objc2_application_services::AXUIElement;
use slacker_ui::{
    DictionaryChoicesContent, FallbackReason, FixPanelContent, FixPanelPayload,
    HighlightsAvailability, LoadingContent, MAX_DICTIONARY_CHOICES, SuggestionBadge,
    SuggestionContent, SuggestionVariantsContent, UnderlineCategory,
};
use tokio::{
    runtime::{Builder as RuntimeBuilder, Handle as RuntimeHandle},
    sync::oneshot,
    task::JoinHandle,
};

use crate::{
    active_editor::{
        engine::{
            ActiveEditorEngine, DEFAULT_DEBOUNCE, DraftKind, ObserverEvent, SuggestionSnapshot,
            SuggestionSource, SuggestionSpan, TextChecker,
        },
        hit_test::UnderlineHit,
        hotkey_mode::{
            HotkeyCommand, HotkeyKeyTap, HotkeyNavKey, HotkeySession, InterceptMode,
            NavigableUnderline, UnderlinesRefreshOutcome, advance_snapshot_after_apply,
            build_navigable_underlines, next_underline_index_after_removal, resolve_selection_span,
        },
        observer::ActiveEditorObserver,
        overlay::{
            OverlayWindowInfo, UnderlineOverlay, adjust_suggestions_for_text_edit,
            offset_mode_for_snapshot,
        },
        soft_ignore::SoftIgnoreTracker,
        writeback::{
            RewriteGuard, WritebackRequest, WritebackResult, apply_utf16_replacement,
            execute_writeback, large_rewrite_fallback, read_live_draft_state, stale_text_fallback,
        },
    },
    ax::{
        AppInstance, AxFieldEvent, BoundsStrategy, RangeSpan, Rect as AxRect, SpanBoundsResult,
        equal_utf16, frontmost_app, paragraphs_to_text, resolve_span_bounds, selected_range,
        strategy_for_app, text_attr, utf16_len, visible_frame_appkit,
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

fn menu_state_for_error(ai_backend: Option<BackendKind>, error: &FixError) -> AppState {
    match (ai_backend, error) {
        (Some(BackendKind::Claude), FixError::NotConfigured(_)) => AppState::ClaudeNotConfigured,
        (Some(BackendKind::AppleIntelligence), FixError::Unavailable(_)) => {
            AppState::AppleIntelligenceUnavailable
        }
        _ => AppState::Ready,
    }
}

/// Routes an [`ObserverEvent`] against the live focused field ID, text, and active AI backend.
pub(crate) fn route_observer_event(
    event: ObserverEvent,
    live_field_id: Option<u64>,
    live_text: Option<&str>,
    ai_backend: Option<BackendKind>,
) -> CoordinatorAction {
    match event {
        ObserverEvent::Preparing(_) => CoordinatorAction::IgnoreStale,
        ObserverEvent::Cleared => CoordinatorAction::ClearOverlays {
            menu_state: AppState::Ready,
        },
        ObserverEvent::CheckFailed { error, .. } => CoordinatorAction::SetFailure {
            label: error.label().to_owned(),
            menu_state: menu_state_for_error(ai_backend, &error),
        },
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
    if span.category == UnderlineCategory::Spelling
        && !span.alternatives.is_empty()
        && is_single_word(&span.original)
        && is_single_word(&span.replacement)
        && span.alternatives.iter().all(|alt| is_single_word(alt))
    {
        let mut choices =
            Vec::with_capacity((1 + span.alternatives.len()).min(MAX_DICTIONARY_CHOICES));
        choices.push(span.replacement.clone());
        for alt in &span.alternatives {
            if choices.len() >= MAX_DICTIONARY_CHOICES {
                break;
            }
            if !choices.iter().any(|existing| existing == alt) {
                choices.push(alt.clone());
            }
        }
        if choices.len() > 1 {
            return FixPanelPayload::DictionaryChoices(DictionaryChoicesContent {
                paragraph_index: span.paragraph_index,
                span_index,
                start_utf16: span.start_utf16,
                end_utf16: span.end_utf16,
                original: span.original.clone(),
                choices,
                explanation: DictionaryChoicesContent::default_explanation(&span.original),
                detail: None,
            });
        }
    }
    let primary = build_suggestion_content(span_index, span);
    if let Some(backend) = ai_backend
        && (span.source == SuggestionSource::AiRewrite
            || !extra_ai_variants.is_empty()
            || is_sentence_or_selection_rewrite(span))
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ApplyOrigin {
    Pointer,
    Hotkey,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PostApplyMode {
    Pointer,
    HotkeyUnderlines,
}

#[derive(Debug, Clone)]
struct RewriteContext {
    app: AppInstance,
    field_id: u64,
    kind: DraftKind,
    checked_text: String,
}

struct InlineRewriteRequest {
    app: AppInstance,
    field_id: u64,
    kind: DraftKind,
    checked_text: String,
    paragraph_index: usize,
    start_utf16: usize,
    end_utf16: usize,
    text: String,
    anchor: PanelRect,
}

struct InlineRewriteCompletion {
    generation: u64,
    request: InlineRewriteRequest,
    backend: BackendKind,
    outcome: Result<crate::backend::Correction, FixError>,
}

/// Coordinates active-editor observation, background Tokio checking, underlines,
/// suggestion/fallback popups, soft-ignore backoff, trigger modes, status menu updates,
/// hotkey keyboard mode (ADR 0015), and write-back on the main thread.
pub(crate) struct ActiveEditorCoordinator {
    id: u64,
    mtm: MainThreadMarker,
    observer: RefCell<ActiveEditorObserver>,
    overlay: RefCell<UnderlineOverlay>,
    fix_panel: Rc<FixPanel>,
    status_menu: Rc<StatusMenu>,
    active_snapshot: RefCell<Option<SuggestionSnapshot>>,
    active_rewrite_context: RefCell<Option<RewriteContext>>,
    last_anchor: RefCell<Option<PanelRect>>,
    attached_field_id: Cell<Option<u64>>,
    pending_reposition: Cell<bool>,
    idle_poll_scheduled: Cell<bool>,
    trigger_state: RefCell<FixPanelTriggerState>,
    hover_dismiss_gen: Cell<u64>,
    soft_ignores: RefCell<SoftIgnoreTracker>,
    ai_backend: Cell<Option<BackendKind>>,
    ai_rewriter: RefCell<Option<Arc<FixBackend>>>,
    runtime_handle: RuntimeHandle,
    hotkey_session: RefCell<HotkeySession>,
    hotkey_tap: RefCell<Option<HotkeyKeyTap>>,
    ai_rewrite_task: RefCell<Option<JoinHandle<()>>>,
    rewrite_gen: Cell<u64>,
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
        let runtime_handle = runtime.handle().clone();
        let live_checker: Arc<dyn TextChecker> = Arc::new(crate::harper::HarperChecker::new());
        let ai_rewriter = activate_ai_backend(ai_backend);
        let ai_checker = ai_rewriter.as_ref().map(as_text_checker);
        let (engine, mut event_rx) = ActiveEditorEngine::with_ai_checker(
            Some(live_checker),
            ai_checker,
            DEFAULT_DEBOUNCE,
            runtime.handle(),
        );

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
        let menu_for_host = Rc::clone(&status_menu);
        let observer = ActiveEditorObserver::new(
            engine,
            move |bundle_id| menu_for_opt_in.is_app_enabled(bundle_id),
            move |host| menu_for_host.is_host_excluded(host),
        );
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
            active_rewrite_context: RefCell::new(None),
            last_anchor: RefCell::new(None),
            attached_field_id: Cell::new(None),
            pending_reposition: Cell::new(false),
            idle_poll_scheduled: Cell::new(false),
            trigger_state: RefCell::new(FixPanelTriggerState::new(trigger_mode)),
            hover_dismiss_gen: Cell::new(0),
            soft_ignores: RefCell::new(SoftIgnoreTracker::new()),
            ai_backend: Cell::new(ai_backend),
            ai_rewriter: RefCell::new(ai_rewriter),
            runtime_handle,
            hotkey_session: RefCell::new(HotkeySession::new()),
            hotkey_tap: RefCell::new(None),
            ai_rewrite_task: RefCell::new(None),
            rewrite_gen: Cell::new(0),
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

    /// Switches the optional AI rewrite backend (`None`, `Claude`, or `AppleIntelligence`)
    /// without disrupting live offline Harper checking (ADR 0012, ADR 0017, ADR 0019).
    pub(crate) fn set_ai_backend(&self, backend: Option<BackendKind>) {
        if self.ai_backend.replace(backend) == backend {
            return;
        }
        let rewriter = activate_ai_backend(backend);
        let ai_checker = rewriter.as_ref().map(as_text_checker);
        *self.ai_rewriter.borrow_mut() = rewriter;
        self.observer.borrow().set_ai_checker(ai_checker);
        if self.ai_rewrite_task.borrow().is_some() || self.active_rewrite_context.borrow().is_some()
        {
            self.dismiss_loading_panel();
        }
    }

    /// Updates the active fix-panel trigger/dismissal mode (`Hover` or `RightClick`).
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
                coord.exit_hotkey_mode();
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
                coord.exit_hotkey_mode();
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

    /// Handles a browser-host exclusion toggle from the menu bar.
    pub(crate) fn on_host_toggle(self: &Rc<Self>, _host: &str, state: AppEnabled) {
        if state == AppEnabled::Disabled {
            self.observer.borrow_mut().clear_browser_focus();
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

    /// Handles the global hotkey (ADR 0015, ADR 0019): active only inside eligible opted-in fields.
    ///
    /// Priority order:
    /// 1. Non-empty selection -> immediately open `FixPanel` in Loading mode and request
    ///    an inline AI rewrite (if AI enabled).
    /// 2. Active visible underlines (Harper + merged AI) -> keyboard-driven mode on the first underline.
    /// 3. No selection and no active underlines -> no-op.
    pub(crate) fn on_global_hotkey(self: &Rc<Self>) {
        self.exit_hotkey_mode();
        self.poll_and_attach();
        let Some((app, field_id, field)) = self.observer.borrow().focused_field() else {
            return;
        };
        let (kind, live_text) = match read_live_draft_state(&field) {
            crate::active_editor::writeback::LiveDraftState::Plain(paragraphs) => {
                (DraftKind::Plain, paragraphs_to_text(&paragraphs))
            }
            crate::active_editor::writeback::LiveDraftState::Rich(text) => (DraftKind::Rich, text),
            crate::active_editor::writeback::LiveDraftState::Unreadable => return,
        };
        if live_text.trim().is_empty() {
            return;
        }
        let raw_selection = selected_range(&field);
        if self.try_hotkey_selection_rewrite(
            &field,
            &app,
            field_id,
            kind,
            &live_text,
            raw_selection,
        ) {
            return;
        }
        let _ = self.try_hotkey_underlines(field_id, &live_text);
    }

    fn try_hotkey_selection_rewrite(
        self: &Rc<Self>,
        field: &AXUIElement,
        app: &AppInstance,
        field_id: u64,
        kind: DraftKind,
        live_text: &str,
        raw_selection: Option<(usize, usize)>,
    ) -> bool {
        let selected_text = text_attr(field, "AXSelectedText");
        let Some(sel) = resolve_selection_span(
            live_text,
            kind,
            &app.bundle_id,
            raw_selection,
            selected_text.as_deref(),
        ) else {
            return false;
        };
        if self.ai_backend.get().is_none() {
            return true;
        }
        let anchor = resolve_span_anchor(
            field,
            app,
            kind,
            live_text,
            sel.start_utf16,
            sel.end_utf16,
            self.mtm,
        )
        .unwrap_or_else(|| self.fallback_anchor());
        self.start_inline_ai_rewrite(InlineRewriteRequest {
            app: app.clone(),
            field_id,
            kind,
            checked_text: live_text.to_owned(),
            paragraph_index: sel.paragraph_index,
            start_utf16: sel.start_utf16,
            end_utf16: sel.end_utf16,
            text: sel.text,
            anchor,
        });
        true
    }

    fn try_hotkey_underlines(self: &Rc<Self>, field_id: u64, live_text: &str) -> bool {
        let nav = {
            let overlay = self.overlay.borrow();
            if overlay.active_field_id() == Some(field_id)
                && overlay
                    .active_checked_text()
                    .is_some_and(|checked| equal_utf16(checked, live_text))
            {
                build_navigable_underlines(
                    field_id,
                    overlay.active_segments(),
                    overlay.active_suggestions(),
                )
            } else {
                Vec::new()
            }
        };
        if nav.is_empty() {
            return false;
        }
        let Some(first) = self
            .hotkey_session
            .borrow_mut()
            .start_underlines(field_id, nav)
        else {
            return false;
        };
        self.ensure_hotkey_tap(InterceptMode::AllSevenKeys);
        self.show_hotkey_underline(&first);
        true
    }

    /// Releases Chromium AX activation flags and hides active overlays before exit.
    pub(crate) fn shutdown(&self) {
        self.exit_hotkey_mode();
        self.observer.borrow_mut().shutdown();
        if let Some(tx) = self.shutdown_tx.borrow_mut().take() {
            let _ = tx.send(());
        }
        self.overlay.borrow_mut().clear();
        self.status_menu
            .set_highlights_availability(HighlightsAvailability::Available);
        self.fix_panel.hide();
        self.active_snapshot.borrow_mut().take();
        self.attached_field_id.set(None);
        if let Some(handle) = self.runtime_thread.borrow_mut().take() {
            let _ = handle.join();
        }
    }

    fn exit_hotkey_mode(&self) {
        self.rewrite_gen.set(self.rewrite_gen.get().wrapping_add(1));
        if let Some(task) = self.ai_rewrite_task.borrow_mut().take() {
            task.abort();
        }
        self.active_rewrite_context.borrow_mut().take();
        self.hotkey_session.borrow_mut().exit();
        self.hotkey_tap.borrow_mut().take();
    }

    fn ensure_hotkey_tap(self: &Rc<Self>, mode: InterceptMode) {
        if let Some(tap) = self.hotkey_tap.borrow().as_ref() {
            tap.set_intercept_mode(mode);
            return;
        }
        let weak = Rc::downgrade(self);
        let tap = HotkeyKeyTap::install(mode, move |key| {
            if let Some(coord) = weak.upgrade() {
                coord.handle_hotkey_nav_key(key);
            }
        });
        *self.hotkey_tap.borrow_mut() = Some(tap);
    }

    fn set_hotkey_tap_mode(&self, mode: InterceptMode) {
        if let Some(tap) = self.hotkey_tap.borrow().as_ref() {
            tap.set_intercept_mode(mode);
        }
    }

    fn handle_hotkey_nav_key(self: &Rc<Self>, key: HotkeyNavKey) {
        let command = self.hotkey_session.borrow_mut().handle_key(key);
        match command {
            HotkeyCommand::None => {}
            HotkeyCommand::ClosePanel => {
                self.exit_hotkey_mode();
                self.cancel_hover_dismiss();
                let _ = self
                    .trigger_state
                    .borrow_mut()
                    .on_dismiss(DismissCause::Escape);
                self.fix_panel.hide();
            }
            HotkeyCommand::StepVariant(delta) => self.fix_panel.step_variant(delta),
            HotkeyCommand::FocusUnderline(nav) => self.show_hotkey_underline(&nav),
            HotkeyCommand::TriggerAction(action) => {
                if !self.hotkey_session.borrow().is_active() {
                    self.hotkey_tap.borrow_mut().take();
                }
                self.fix_panel.trigger_action(action);
            }
        }
    }

    fn show_hotkey_underline(&self, nav: &NavigableUnderline) {
        self.active_rewrite_context.borrow_mut().take();
        let (payload, checked_text, start_utf16) = {
            let overlay = self.overlay.borrow();
            let Some(span) = overlay.active_suggestion_for(nav.span_index) else {
                drop(overlay);
                self.exit_hotkey_mode();
                let _ = self
                    .trigger_state
                    .borrow_mut()
                    .on_dismiss(DismissCause::CloseButton);
                self.fix_panel.hide();
                return;
            };
            let Some(checked_text) = overlay.active_checked_text().map(str::to_owned) else {
                drop(overlay);
                self.exit_hotkey_mode();
                let _ = self
                    .trigger_state
                    .borrow_mut()
                    .on_dismiss(DismissCause::CloseButton);
                self.fix_panel.hide();
                return;
            };
            let payload =
                build_panel_payload_for_span(nav.span_index, span, self.ai_backend.get(), &[]);
            (payload, checked_text, span.start_utf16)
        };
        let appearance = self.observer.borrow().focused_field().map_or(
            EditorAppearance::System,
            |(app, _, field)| {
                detect_editor_appearance(Some(&field), Some(&app.bundle_id), start_utf16)
            },
        );
        let anchor = panel_rect(nav.anchor_rect);
        *self.last_anchor.borrow_mut() = Some(anchor);
        self.cancel_hover_dismiss();
        let _ = self.trigger_state.borrow_mut().on_show_hotkey();
        self.fix_panel.show_payload_for_target(
            anchor,
            payload,
            PopupTarget {
                field_id: nav.field_id,
                checked_text,
            },
            appearance,
        );
    }

    fn start_inline_ai_rewrite(self: &Rc<Self>, request: InlineRewriteRequest) {
        let Some(rewriter) = self.ai_rewriter.borrow().as_ref().map(Arc::clone) else {
            return;
        };
        let backend = rewriter.kind();
        let generation = self.rewrite_gen.get().wrapping_add(1);
        self.rewrite_gen.set(generation);
        if let Some(prev) = self.ai_rewrite_task.borrow_mut().take() {
            prev.abort();
        }
        self.hotkey_session
            .borrow_mut()
            .start_pending_ai_rewrite(generation, request.field_id);
        self.ensure_hotkey_tap(InterceptMode::EscapeOnly);

        let appearance = self.observer.borrow().focused_field().map_or(
            EditorAppearance::System,
            |(app, _, field)| {
                detect_editor_appearance(Some(&field), Some(&app.bundle_id), request.start_utf16)
            },
        );
        *self.last_anchor.borrow_mut() = Some(request.anchor);
        self.cancel_hover_dismiss();
        let _ = self.trigger_state.borrow_mut().on_show_hotkey();
        self.fix_panel.show_payload_for_target(
            request.anchor,
            FixPanelPayload::Loading(LoadingContent::default()),
            PopupTarget {
                field_id: request.field_id,
                checked_text: request.checked_text.clone(),
            },
            appearance,
        );

        let coord_id = self.id;
        let task = self.runtime_handle.spawn(async move {
            let outcome = rewriter.fix(&request.text).await;
            let completion = InlineRewriteCompletion {
                generation,
                request,
                backend,
                outcome,
            };
            DispatchQueue::main().exec_async(move || {
                with_coordinator(coord_id, |coord| {
                    coord.handle_ai_rewrite_completion(completion);
                });
            });
        });
        *self.ai_rewrite_task.borrow_mut() = Some(task);
    }

    fn dismiss_loading_panel(&self) {
        self.exit_hotkey_mode();
        self.cancel_hover_dismiss();
        let _ = self
            .trigger_state
            .borrow_mut()
            .on_dismiss(DismissCause::CloseButton);
        self.fix_panel.hide();
    }

    fn handle_ai_rewrite_completion(&self, completion: InlineRewriteCompletion) {
        if completion.generation != self.rewrite_gen.get() {
            return;
        }
        self.ai_rewrite_task.borrow_mut().take();
        let request = completion.request;
        if self.hotkey_session.borrow().active_field_id() != Some(request.field_id) {
            return;
        }
        let focused = self.observer.borrow().focused_field();
        let Some((app, field_id, field)) = focused else {
            self.dismiss_loading_panel();
            return;
        };
        let live_text = match read_live_draft_state(&field) {
            crate::active_editor::writeback::LiveDraftState::Plain(paragraphs) => {
                paragraphs_to_text(&paragraphs)
            }
            crate::active_editor::writeback::LiveDraftState::Rich(text) => text,
            crate::active_editor::writeback::LiveDraftState::Unreadable => {
                self.dismiss_loading_panel();
                return;
            }
        };
        if field_id != request.field_id || !equal_utf16(&live_text, &request.checked_text) {
            self.dismiss_loading_panel();
            return;
        }

        let correction = match completion.outcome {
            Ok(corr) => corr,
            Err(error) => {
                let menu_state = menu_state_for_error(self.ai_backend.get(), &error);
                self.status_menu
                    .set_last_failure(Some(error.label().to_owned()));
                self.status_menu.set_state(menu_state);
                self.dismiss_loading_panel();
                return;
            }
        };
        self.status_menu.set_last_failure(None);
        let Some(payload) = build_ai_rewrite_payload(
            request.paragraph_index,
            request.start_utf16,
            request.end_utf16,
            &request.text,
            &[correction.text],
            Some(completion.backend),
        ) else {
            self.dismiss_loading_panel();
            return;
        };

        let appearance =
            detect_editor_appearance(Some(&field), Some(&app.bundle_id), request.start_utf16);
        *self.active_rewrite_context.borrow_mut() = Some(RewriteContext {
            app: request.app,
            field_id,
            kind: request.kind,
            checked_text: request.checked_text.clone(),
        });
        *self.last_anchor.borrow_mut() = Some(request.anchor);
        self.hotkey_session.borrow_mut().enter_ai_rewrite(field_id);
        self.set_hotkey_tap_mode(InterceptMode::AllSevenKeys);
        self.cancel_hover_dismiss();
        let _ = self.trigger_state.borrow_mut().on_show_hotkey();
        self.fix_panel.show_payload_for_target(
            request.anchor,
            payload,
            PopupTarget {
                field_id,
                checked_text: request.checked_text,
            },
            appearance,
        );
    }

    fn handle_text_changed(&self, field_id: u64, live_text: &str) {
        self.exit_hotkey_mode();
        let needs_reposition = self
            .overlay
            .borrow_mut()
            .on_text_changed(field_id, live_text);
        if needs_reposition {
            self.pending_reposition.set(true);
        }
        self.fix_panel.on_target_text_changed(field_id, live_text);
        let mut active = self.active_snapshot.borrow_mut();
        if let Some(snapshot) = active.as_mut()
            && snapshot.field_id == field_id
            && let Some(adjusted) = adjust_suggestions_for_text_edit(
                &snapshot.suggestions,
                &snapshot.checked_text,
                live_text,
            )
        {
            if adjusted.suggestions.is_empty() {
                *active = None;
                self.status_menu
                    .set_highlights_availability(HighlightsAvailability::Available);
            } else {
                snapshot.suggestions = adjusted.suggestions;
                live_text.clone_into(&mut snapshot.checked_text);
            }
        }
    }

    fn handle_focus_cleared(&self) {
        self.exit_hotkey_mode();
        self.overlay.borrow_mut().clear();
        self.status_menu
            .set_highlights_availability(HighlightsAvailability::Available);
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
        if let Some(availability) =
            self.overlay
                .borrow_mut()
                .reposition(field_id, &field, kind, &app.bundle_id, strategy)
        {
            self.status_menu.set_highlights_availability(availability);
            if self.hotkey_session.borrow().is_underlines_mode() {
                let active_span_visible = {
                    let session = self.hotkey_session.borrow();
                    let overlay = self.overlay.borrow();
                    session.active_underline().is_some_and(|nav| {
                        overlay
                            .active_segments()
                            .iter()
                            .any(|seg| seg.span_index == nav.span_index)
                    })
                };
                if !active_span_visible {
                    self.exit_hotkey_mode();
                    self.cancel_hover_dismiss();
                    let _ = self
                        .trigger_state
                        .borrow_mut()
                        .on_dismiss(DismissCause::CloseButton);
                    self.fix_panel.hide();
                }
            }
        }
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

        match route_observer_event(
            event,
            live_field_id,
            live_text.as_deref(),
            self.ai_backend.get(),
        ) {
            CoordinatorAction::ClearOverlays { menu_state } => {
                self.exit_hotkey_mode();
                self.overlay.borrow_mut().clear();
                self.status_menu
                    .set_highlights_availability(HighlightsAvailability::Available);
                self.fix_panel.on_target_focus_changed(None);
                self.active_snapshot.borrow_mut().take();
                self.status_menu.set_state(menu_state);
            }
            CoordinatorAction::SetFailure { label, menu_state } => {
                self.status_menu.set_last_failure(Some(label));
                self.status_menu.set_state(menu_state);
            }
            CoordinatorAction::ApplyUnderlines { snapshot } => {
                self.apply_underlines_snapshot(
                    snapshot,
                    focused
                        .as_ref()
                        .map(|(app, field_id, field)| (app, *field_id, field.as_ref())),
                );
            }
            CoordinatorAction::ShowLargeRewrite { snapshot, content } => {
                self.exit_hotkey_mode();
                self.status_menu.set_last_failure(None);
                self.status_menu.set_state(AppState::Ready);
                self.status_menu
                    .set_highlights_availability(HighlightsAvailability::Available);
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
            }
            CoordinatorAction::IgnoreStale => {}
        }
    }

    fn apply_underlines_snapshot(
        &self,
        snapshot: SuggestionSnapshot,
        focused: Option<(&AppInstance, u64, &AXUIElement)>,
    ) {
        let was_underlines_mode = self.hotkey_session.borrow().is_underlines_mode();
        let prev_hotkey_span = was_underlines_mode
            .then(|| {
                let session = self.hotkey_session.borrow();
                let active = session.active_underline()?;
                self.overlay
                    .borrow()
                    .active_suggestion_for(active.span_index)
                    .cloned()
            })
            .flatten();
        self.status_menu.set_last_failure(None);
        self.status_menu.set_state(AppState::Ready);
        let filtered =
            filter_soft_ignored_snapshot(snapshot, &self.soft_ignores.borrow(), Instant::now());
        if filtered.suggestions.is_empty() {
            self.overlay.borrow_mut().clear();
            self.status_menu
                .set_highlights_availability(HighlightsAvailability::Available);
            *self.active_snapshot.borrow_mut() = Some(filtered);
            if was_underlines_mode {
                self.dismiss_hotkey_underlines();
            }
            return;
        }
        let Some((app, field_id, field)) = focused else {
            if was_underlines_mode {
                self.dismiss_hotkey_underlines();
            }
            return;
        };
        let strategy = strategy_for_instance(app);
        let availability = self
            .overlay
            .borrow_mut()
            .apply_suggestions(field, &filtered, strategy);
        self.status_menu.set_highlights_availability(availability);
        *self.active_snapshot.borrow_mut() = Some(filtered);
        if !was_underlines_mode {
            return;
        }
        let nav = {
            let overlay = self.overlay.borrow();
            build_navigable_underlines(
                field_id,
                overlay.active_segments(),
                overlay.active_suggestions(),
            )
        };
        match self
            .hotkey_session
            .borrow_mut()
            .reconcile_underlines(field_id, nav)
        {
            UnderlinesRefreshOutcome::Exit => self.dismiss_hotkey_underlines(),
            UnderlinesRefreshOutcome::KeepActive(target) => {
                let current_span = self
                    .overlay
                    .borrow()
                    .active_suggestion_for(target.span_index)
                    .cloned();
                if prev_hotkey_span.as_ref() != current_span.as_ref()
                    || !self.fix_panel.is_visible()
                {
                    self.set_hotkey_tap_mode(InterceptMode::AllSevenKeys);
                    self.show_hotkey_underline(&target);
                }
            }
            UnderlinesRefreshOutcome::FocusUnderline(target) => {
                self.set_hotkey_tap_mode(InterceptMode::AllSevenKeys);
                self.show_hotkey_underline(&target);
            }
        }
    }

    fn dismiss_hotkey_underlines(&self) {
        self.exit_hotkey_mode();
        self.cancel_hover_dismiss();
        let _ = self
            .trigger_state
            .borrow_mut()
            .on_dismiss(DismissCause::CloseButton);
        self.fix_panel.hide();
    }

    fn show_suggestion_popup(&self, hit: &UnderlineHit) {
        self.exit_hotkey_mode();
        self.active_rewrite_context.borrow_mut().take();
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
        self.active_rewrite_context.borrow_mut().take();
        let was_underlines = self.hotkey_session.borrow().is_underlines_mode();
        let was_hotkey_active = self.hotkey_session.borrow().is_active();
        let _cooldown = self
            .soft_ignores
            .borrow_mut()
            .record_ignore(suggestion, Instant::now());
        if !was_underlines && was_hotkey_active {
            self.exit_hotkey_mode();
            return;
        }
        let updated = {
            let mut active = self.active_snapshot.borrow_mut();
            let Some(snapshot) = active.as_mut() else {
                if was_underlines {
                    self.exit_hotkey_mode();
                }
                return;
            };
            if !remove_ignored_span(snapshot, suggestion) {
                if was_underlines {
                    self.hotkey_session.borrow_mut().clear_awaiting();
                }
                return;
            }
            snapshot.clone()
        };
        if updated.suggestions.is_empty() {
            self.overlay.borrow_mut().clear();
            self.status_menu
                .set_highlights_availability(HighlightsAvailability::Available);
            if was_underlines {
                self.exit_hotkey_mode();
            }
            return;
        }
        if let Some((app, field_id, field)) = self.observer.borrow().focused_field() {
            let strategy = strategy_for_instance(&app);
            let availability = self
                .overlay
                .borrow_mut()
                .apply_suggestions(&field, &updated, strategy);
            self.status_menu.set_highlights_availability(availability);
            if was_underlines {
                let nav = {
                    let overlay = self.overlay.borrow();
                    build_navigable_underlines(
                        field_id,
                        overlay.active_segments(),
                        overlay.active_suggestions(),
                    )
                };
                if let Some(next_idx) =
                    next_underline_index_after_removal(&nav, suggestion.start_utf16)
                    && let Some(target) = self
                        .hotkey_session
                        .borrow_mut()
                        .replace_underlines(field_id, nav, next_idx)
                {
                    self.set_hotkey_tap_mode(InterceptMode::AllSevenKeys);
                    self.show_hotkey_underline(&target);
                } else {
                    self.exit_hotkey_mode();
                }
            }
        } else if was_underlines {
            self.exit_hotkey_mode();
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
        let rewrite_ctx = self.active_rewrite_context.borrow_mut().take();
        let post_apply_mode =
            if rewrite_ctx.is_none() && self.hotkey_session.borrow().is_underlines_mode() {
                PostApplyMode::HotkeyUnderlines
            } else {
                PostApplyMode::Pointer
            };
        let origin = if self.hotkey_session.borrow().is_active() {
            ApplyOrigin::Hotkey
        } else {
            ApplyOrigin::Pointer
        };
        let target_state = rewrite_ctx.map_or_else(
            || {
                self.active_snapshot.borrow().clone().map(|snap| {
                    (
                        snap.app.clone(),
                        snap.field_id,
                        snap.kind,
                        snap.checked_text.clone(),
                        Some(snap),
                    )
                })
            },
            |ctx| Some((ctx.app, ctx.field_id, ctx.kind, ctx.checked_text, None)),
        );
        let focused = self.observer.borrow().focused_field();
        let (
            Some((target_app, target_field_id, target_kind, checked_text, maybe_snapshot)),
            Some((_app, field_id, field)),
        ) = (target_state, focused)
        else {
            let anchor = self.fallback_anchor();
            let active_id = self.hotkey_session.borrow().active_field_id().unwrap_or(0);
            self.show_apply_fallback(
                origin,
                active_id,
                anchor,
                stale_text_fallback(&suggestion.replacement, None),
            );
            return;
        };
        let anchor = resolve_apply_fallback_anchor(
            *self.last_anchor.borrow(),
            visible_frame_appkit(&field, self.mtm).map(panel_rect_from_ns),
        );
        if field_id != target_field_id {
            self.show_apply_fallback(
                origin,
                field_id,
                anchor,
                stale_text_fallback(&suggestion.replacement, None),
            );
            return;
        }
        let Some(corrected_text) = apply_utf16_replacement(
            &checked_text,
            suggestion.start_utf16,
            suggestion.end_utf16,
            &suggestion.replacement,
        ) else {
            self.show_apply_fallback(
                origin,
                field_id,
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
            app: target_app,
            field_id,
            kind: target_kind,
            checked_text,
            corrected_text: corrected_text.clone(),
            rewrite_guard: RewriteGuard::UserConfirmed,
        };
        // Pause key interception synchronously so caret_keys synthetic backspaces pass through.
        self.set_hotkey_tap_mode(InterceptMode::Paused);
        match execute_writeback(&field, &request) {
            WritebackResult::Applied | WritebackResult::Unchanged => {
                if let Some(snapshot) = maybe_snapshot {
                    self.advance_underlines_after_apply(
                        &field,
                        &snapshot,
                        suggestion,
                        corrected_text,
                        post_apply_mode,
                    );
                } else {
                    self.finish_applied_write(field_id, corrected_text);
                }
            }
            WritebackResult::Fallback(content) => {
                self.show_apply_fallback(origin, field_id, anchor, content);
            }
        }
    }

    fn finish_applied_write(self: &Rc<Self>, field_id: u64, corrected_text: String) {
        self.observer
            .borrow_mut()
            .record_applied_text(field_id, corrected_text);
        self.exit_hotkey_mode();
        self.overlay.borrow_mut().clear();
        self.status_menu
            .set_highlights_availability(HighlightsAvailability::Available);
        self.active_snapshot.borrow_mut().take();
        self.poll_and_attach();
    }

    fn show_apply_fallback(
        &self,
        origin: ApplyOrigin,
        field_id: u64,
        anchor: PanelRect,
        content: FixPanelContent,
    ) {
        log::warn!(
            "writeback fallback ({:?}): {}",
            content.reason,
            content.detail.as_deref().unwrap_or("no detail")
        );
        if origin == ApplyOrigin::Hotkey {
            self.hotkey_session.borrow_mut().enter_fallback(field_id);
            self.set_hotkey_tap_mode(InterceptMode::AllSevenKeys);
        }
        self.show_fallback(anchor, content);
    }

    fn advance_underlines_after_apply(
        self: &Rc<Self>,
        field: &AXUIElement,
        snapshot: &SuggestionSnapshot,
        suggestion: &SuggestionContent,
        corrected_text: String,
        mode: PostApplyMode,
    ) {
        let field_id = snapshot.field_id;
        self.observer
            .borrow_mut()
            .record_applied_text(field_id, corrected_text.clone());
        let updated = advance_snapshot_after_apply(
            snapshot,
            suggestion.start_utf16,
            suggestion.end_utf16,
            &suggestion.replacement,
            corrected_text,
        );
        if updated.suggestions.is_empty() {
            self.overlay.borrow_mut().clear();
            self.status_menu
                .set_highlights_availability(HighlightsAvailability::Available);
            *self.active_snapshot.borrow_mut() = Some(updated);
            self.exit_hotkey_mode();
            if mode == PostApplyMode::Pointer {
                self.poll_and_attach();
            }
            return;
        }
        let strategy = strategy_for_instance(&snapshot.app);
        let availability = self
            .overlay
            .borrow_mut()
            .apply_suggestions(field, &updated, strategy);
        self.status_menu.set_highlights_availability(availability);
        *self.active_snapshot.borrow_mut() = Some(updated);
        if mode == PostApplyMode::Pointer {
            self.exit_hotkey_mode();
            self.poll_and_attach();
            return;
        }
        let nav = {
            let overlay = self.overlay.borrow();
            build_navigable_underlines(
                field_id,
                overlay.active_segments(),
                overlay.active_suggestions(),
            )
        };
        let pivot = suggestion
            .start_utf16
            .saturating_add(utf16_len(&suggestion.replacement));
        if let Some(next_idx) = next_underline_index_after_removal(&nav, pivot)
            && let Some(target) = self
                .hotkey_session
                .borrow_mut()
                .replace_underlines(field_id, nav, next_idx)
        {
            self.set_hotkey_tap_mode(InterceptMode::AllSevenKeys);
            self.show_hotkey_underline(&target);
        } else {
            self.exit_hotkey_mode();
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
    }

    fn fallback_anchor(&self) -> PanelRect {
        self.last_anchor.borrow().unwrap_or(DEFAULT_ANCHOR)
    }
}

fn resolve_span_anchor(
    field: &AXUIElement,
    app: &AppInstance,
    kind: DraftKind,
    live_text: &str,
    start_utf16: usize,
    end_utf16: usize,
    mtm: MainThreadMarker,
) -> Option<PanelRect> {
    let strategy = strategy_for_instance(app);
    let offset_mode = offset_mode_for_snapshot(kind, &app.bundle_id, live_text);
    let spans = [RangeSpan {
        start_utf16,
        end_utf16,
    }];
    match resolve_span_bounds(field, live_text, &spans, strategy, &offset_mode, mtm) {
        SpanBoundsResult::Resolved {
            visible_frame,
            spans,
            ..
        } => spans
            .first()
            .and_then(|s| s.rects.first().copied())
            .or(Some(visible_frame))
            .map(panel_rect),
        SpanBoundsResult::Unavailable => visible_frame_appkit(field, mtm).map(panel_rect_from_ns),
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

fn activate_ai_backend(backend: Option<BackendKind>) -> Option<Arc<FixBackend>> {
    backend.map(|kind| Arc::new(FixBackend::activate(kind)))
}

fn as_text_checker(backend: &Arc<FixBackend>) -> Arc<dyn TextChecker> {
    let concrete: Arc<FixBackend> = Arc::clone(backend);
    concrete
}

fn is_single_word(text: &str) -> bool {
    !text.is_empty() && !text.chars().any(char::is_whitespace)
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
                alternatives: Vec::new(),
                category: UnderlineCategory::Spelling,
                source: SuggestionSource::Harper,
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
            route_observer_event(
                ObserverEvent::Preparing(app.clone()),
                None,
                None,
                Some(BackendKind::Claude),
            ),
            CoordinatorAction::IgnoreStale,
            "Preparing no longer overrides the menu bar state"
        );

        assert_eq!(
            route_observer_event(
                ObserverEvent::Cleared,
                Some(1),
                Some("hi"),
                Some(BackendKind::Claude),
            ),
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
                Some(BackendKind::Claude),
            ),
            CoordinatorAction::SetFailure {
                label: String::from("Claude not configured"),
                menu_state: AppState::ClaudeNotConfigured,
            },
            "NotConfigured sets ClaudeNotConfigured when Claude is selected"
        );

        assert_eq!(
            route_observer_event(
                ObserverEvent::CheckFailed {
                    app: app.clone(),
                    error: FixError::NotConfigured(String::from("missing key")),
                },
                Some(1),
                Some("hi"),
                None,
            ),
            CoordinatorAction::SetFailure {
                label: String::from("Claude not configured"),
                menu_state: AppState::Ready,
            },
            "AI None never switches to backend notice state (ADR 0016)"
        );

        assert_eq!(
            route_observer_event(
                ObserverEvent::CheckFailed {
                    app: app.clone(),
                    error: FixError::Unavailable(String::from("unsupported")),
                },
                Some(1),
                Some("hi"),
                Some(BackendKind::AppleIntelligence),
            ),
            CoordinatorAction::SetFailure {
                label: String::from("Apple Intelligence unavailable"),
                menu_state: AppState::AppleIntelligenceUnavailable,
            },
            "Unavailable sets AppleIntelligenceUnavailable when selected"
        );

        assert_eq!(
            route_observer_event(
                ObserverEvent::CheckFailed {
                    app,
                    error: FixError::Timeout,
                },
                Some(1),
                Some("hi"),
                Some(BackendKind::Claude),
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
                None,
            ),
            CoordinatorAction::IgnoreStale,
            "different field_id must be ignored"
        );
        assert_eq!(
            route_observer_event(
                ObserverEvent::Suggestions(snap.clone()),
                Some(7),
                Some("teh dog"),
                None,
            ),
            CoordinatorAction::IgnoreStale,
            "changed live text must be ignored"
        );
        assert_eq!(
            route_observer_event(
                ObserverEvent::Suggestions(snap.clone()),
                Some(7),
                Some("teh cat"),
                None,
            ),
            CoordinatorAction::ApplyUnderlines { snapshot: snap },
            "fresh snapshot applies underlines"
        );

        let rewrite = "one two three four five six SEVEN EIGHT NINE TEN";
        let orig = "one two three four five six seven eight nine ten";
        let large_snap = snapshot(7, orig, Some(rewrite));
        match route_observer_event(
            ObserverEvent::Suggestions(large_snap),
            Some(7),
            Some(orig),
            None,
        ) {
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
        match route_observer_event(ObserverEvent::Suggestions(snap), Some(7), Some(&orig), None) {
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
            None,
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
            alternatives: Vec::new(),
            category: UnderlineCategory::Spelling,
            source: SuggestionSource::Harper,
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
            alternatives: Vec::new(),
            category: UnderlineCategory::Spelling,
            source: SuggestionSource::Harper,
        };
        let sentence = SuggestionSpan {
            paragraph_index: 0,
            start_utf16: 0,
            end_utf16: 24,
            original: String::from("this sentence are broken"),
            replacement: String::from("this sentence is fixed"),
            alternatives: Vec::new(),
            category: UnderlineCategory::Clarity,
            source: SuggestionSource::Harper,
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

    #[tokio::test]
    async fn harper_runs_always_and_ai_backend_is_optional_for_rewrites() {
        assert!(
            activate_ai_backend(None).is_none(),
            "ai_rewriter must be None when aiBackend is unset (ADR 0017)"
        );
        assert!(
            activate_ai_backend(Some(BackendKind::Claude)).is_some(),
            "ai_rewriter activates FixBackend when Claude is selected"
        );
        let harper = crate::harper::HarperChecker::new();
        let cached = harper
            .check_paragraph("teh cat")
            .await
            .expect("local Harper checker must succeed");
        assert!(
            !cached.spans.is_empty(),
            "local Harper checker must detect 'teh'"
        );
        assert_eq!(
            cached.large_rewrite, None,
            "local Harper checker never emits AI large_rewrite"
        );
    }

    #[test]
    fn builds_dictionary_choices_for_multi_option_spelling_span() {
        let multi = SuggestionSpan {
            paragraph_index: 0,
            start_utf16: 0,
            end_utf16: 3,
            original: String::from("teh"),
            replacement: String::from("the"),
            alternatives: vec![String::from("ten"), String::from("tea")],
            category: UnderlineCategory::Spelling,
            source: SuggestionSource::Harper,
        };
        match build_panel_payload_for_span(0, &multi, None, &[]) {
            FixPanelPayload::DictionaryChoices(dict) => {
                assert_eq!(dict.original, "teh", "original word preserved");
                assert_eq!(
                    dict.choices,
                    vec![
                        String::from("the"),
                        String::from("ten"),
                        String::from("tea"),
                    ],
                    "primary replacement and alternatives ordered cleanly"
                );
            }
            other => panic!("expected DictionaryChoices, got {other:?}"),
        }

        let single = SuggestionSpan {
            alternatives: Vec::new(),
            ..multi.clone()
        };
        assert!(
            matches!(
                build_panel_payload_for_span(0, &single, None, &[]),
                FixPanelPayload::Suggestion(_)
            ),
            "single spelling option stays Suggestion"
        );

        let grammar = SuggestionSpan {
            category: UnderlineCategory::Grammar,
            ..multi
        };
        assert!(
            matches!(
                build_panel_payload_for_span(0, &grammar, None, &[]),
                FixPanelPayload::Suggestion(_)
            ),
            "non-spelling multi-option span stays Suggestion"
        );
    }

    #[test]
    fn tags_short_live_ai_rewrite_spans_with_ai_rewrite_badge() {
        let short_ai = SuggestionSpan {
            paragraph_index: 0,
            start_utf16: 0,
            end_utf16: 7,
            original: String::from("utilize"),
            replacement: String::from("use"),
            alternatives: Vec::new(),
            category: UnderlineCategory::Clarity,
            source: SuggestionSource::AiRewrite,
        };
        match build_panel_payload_for_span(0, &short_ai, Some(BackendKind::AppleIntelligence), &[])
        {
            FixPanelPayload::SuggestionVariants(group) => {
                assert_eq!(group.badge, SuggestionBadge::AiRewrite);
                assert_eq!(group.variants.len(), 1);
                assert_eq!(group.variants[0].replacement, "use");
                assert_eq!(
                    group.variants[0].detail.as_deref(),
                    Some("Via Apple Intelligence (On-Device)")
                );
            }
            other => panic!("expected AiRewrite SuggestionVariants, got {other:?}"),
        }
        assert!(
            matches!(
                build_panel_payload_for_span(0, &short_ai, None, &[]),
                FixPanelPayload::Suggestion(_)
            ),
            "disabled AI backend never emits AI Rewrite badge even for stale AI span"
        );
    }
}
