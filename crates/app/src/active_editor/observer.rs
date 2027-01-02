//! `NSWorkspace` frontmost-app observer and Accessibility draft reader.

use std::{cell::RefCell, rc::Rc, sync::Arc};

use block2::RcBlock;
use objc2::{
    MainThreadMarker,
    rc::Retained,
    runtime::{AnyObject, ProtocolObject},
};
use objc2_app_kit::{NSWorkspace, NSWorkspaceDidActivateApplicationNotification};
use objc2_application_services::AXUIElement;
use objc2_core_foundation::CFRetained;
use objc2_foundation::{NSNotification, NSObjectProtocol};

use slacker_ui::ActiveBrowserPage;

use crate::{
    active_editor::engine::{ActiveEditorEngine, DraftKind, DraftSnapshot},
    ax::{
        ActivationState, AppActivation, AppInstance, AxEventSubscription, AxFieldEvent, Rect,
        SurfaceOrigin, TextAreaPresence, app_element, discover_focused_field,
        enclosing_clip_elements, frontmost_app, has_text_area, has_web_area_ancestor,
        inspect_placeholder_signals, is_placeholder_only_draft, is_supported_browser_bundle,
        is_trusted, is_web_or_electron_app, paragraphs_to_text, read_active_browser_page,
        read_ax_value, read_plain_paragraphs, split_paragraphs, visible_frame_cg, voice_over_state,
    },
};

type OptInPredicate = Box<dyn Fn(&str) -> bool>;
type HostExcludedPredicate = Box<dyn Fn(&str) -> bool>;
type TextChangedCallback = Box<dyn Fn(u64, &str)>;
type GeometryChangedCallback = Box<dyn Fn(u64)>;
type FocusClearedCallback = Box<dyn Fn()>;

/// Watches the frontmost app and polls its focused AX field only when opted in.
pub(crate) struct ActiveEditorObserver {
    activation: AppActivation,
    engine: ActiveEditorEngine,
    is_opted_in: OptInPredicate,
    is_host_excluded: HostExcludedPredicate,
    last_field: Option<(AppInstance, CFRetained<AXUIElement>, u64)>,
    last_observed_text: Option<String>,
    last_field_frame: Option<Rect>,
    next_field_id: u64,
    workspace_token: Option<Retained<ProtocolObject<dyn NSObjectProtocol>>>,
    ax_subscription: Option<AxEventSubscription>,
    on_text_changed: Option<TextChangedCallback>,
    on_geometry_changed: Option<GeometryChangedCallback>,
    on_focus_cleared: Option<FocusClearedCallback>,
}

impl std::fmt::Debug for ActiveEditorObserver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ActiveEditorObserver")
            .field("activation", &self.activation)
            .field("engine", &self.engine)
            .field("next_field_id", &self.next_field_id)
            .field("has_workspace_token", &self.workspace_token.is_some())
            .field("has_ax_subscription", &self.ax_subscription.is_some())
            .finish_non_exhaustive()
    }
}

impl ActiveEditorObserver {
    /// Creates an observer wired to `engine` and opt-in / browser-host exclusion predicates.
    pub(crate) fn new(
        engine: ActiveEditorEngine,
        is_opted_in: impl Fn(&str) -> bool + 'static,
        is_host_excluded: impl Fn(&str) -> bool + 'static,
    ) -> Self {
        Self {
            activation: AppActivation::new(),
            engine,
            is_opted_in: Box::new(is_opted_in),
            is_host_excluded: Box::new(is_host_excluded),
            last_field: None,
            last_observed_text: None,
            last_field_frame: None,
            next_field_id: 1,
            workspace_token: None,
            ax_subscription: None,
            on_text_changed: None,
            on_geometry_changed: None,
            on_focus_cleared: None,
        }
    }

    /// Registers a callback invoked immediately when the focused field's text changes
    /// (before the debounce timer elapses), allowing overlays to clear stale underlines.
    pub(crate) fn on_text_changed(&mut self, callback: impl Fn(u64, &str) + 'static) {
        self.on_text_changed = Some(Box::new(callback));
    }

    /// Registers a callback invoked when the focused field's visible frame moves, scrolls,
    /// or resizes while its text remains unchanged.
    pub(crate) fn on_geometry_changed(&mut self, callback: impl Fn(u64) + 'static) {
        self.on_geometry_changed = Some(Box::new(callback));
    }

    /// Registers a callback invoked immediately when focus is lost, the app is switched,
    /// or the field becomes empty.
    pub(crate) fn on_focus_cleared(&mut self, callback: impl Fn() + 'static) {
        self.on_focus_cleared = Some(Box::new(callback));
    }

    /// Attaches an `AXObserver` to the currently focused field (and its enclosing window
    /// and scroll area) so move/resize/edit/focus events notify immediately.
    pub(crate) fn attach_ax_observer(
        &mut self,
        mtm: MainThreadMarker,
        on_event: impl FnMut(AxFieldEvent) + 'static,
    ) {
        let Some((instance, field, _)) = self.last_field.as_ref() else {
            self.ax_subscription = None;
            return;
        };
        let app_el = app_element(instance.pid);
        let (scroll_el, window_el) = enclosing_clip_elements(field);
        self.ax_subscription = AxEventSubscription::attach(
            mtm,
            instance.pid,
            &app_el,
            field,
            window_el.as_ref(),
            scroll_el.as_ref(),
            on_event,
        );
    }

    /// Returns a clone of the currently tracked focused `AXUIElement`, if any.
    pub(crate) fn focused_field(&self) -> Option<(AppInstance, u64, CFRetained<AXUIElement>)> {
        self.last_field
            .as_ref()
            .map(|(app, field, id)| (app.clone(), *id, field.clone()))
    }

    /// Subscribes to `NSWorkspaceDidActivateApplicationNotification`, invoking `on_activate`
    /// whenever the user switches apps.
    pub(crate) fn install_workspace_observer(&mut self, on_activate: impl Fn() + 'static) {
        if self.workspace_token.is_some() {
            return;
        }
        let callback = Rc::new(RefCell::new(on_activate));
        let block = RcBlock::new(move |_notification: std::ptr::NonNull<NSNotification>| {
            if let Ok(cb) = callback.try_borrow() {
                cb();
            }
        });
        let center = NSWorkspace::sharedWorkspace().notificationCenter();
        // SAFETY: `NSWorkspaceDidActivateApplicationNotification` is a static immutable
        // notification name constant; `queue: None` delivers synchronously on the posting
        // thread (main thread for AppKit workspace notifications).
        let name = unsafe { NSWorkspaceDidActivateApplicationNotification };
        // SAFETY: `block` does not escape past `removeObserver` in `Drop`.
        let token = unsafe {
            center.addObserverForName_object_queue_usingBlock(Some(name), None, None, &block)
        };
        self.workspace_token = Some(token);
    }

    /// Swaps or disables the parallel background AI checker without disrupting Harper.
    pub(crate) fn set_ai_checker(
        &self,
        checker: Option<Arc<dyn crate::active_editor::TextChecker>>,
    ) {
        self.engine.set_ai_checker(checker);
    }

    /// Reads the current frontmost app's focused draft if opted in and submits it to
    /// the checking engine without altering selection or clipboard state.
    pub(crate) fn poll_frontmost(&mut self) {
        let Some(app) = frontmost_app() else {
            self.clear_focus();
            return;
        };
        if !(self.is_opted_in)(&app.bundle_id) || !is_trusted() {
            self.clear_focus();
            return;
        }
        if is_supported_browser_bundle(&app.bundle_id)
            && let ActiveBrowserPage::Host(host) = read_active_browser_page(app.pid, &app.bundle_id)
            && (self.is_host_excluded)(&host)
        {
            self.clear_focus();
            return;
        }

        let instance = AppInstance::from(&app);
        let state = self.activation.prepare_app(&app);
        let app_el = app_element(app.pid);

        if state == ActivationState::Preparing {
            self.engine.emit_preparing(instance.clone());
            if !has_text_area(&app_el) {
                return;
            }
            let _ = self
                .activation
                .refresh_electron_state(&instance, TextAreaPresence::Present);
        } else if state == ActivationState::Failed {
            self.clear_focus();
            return;
        }

        let Ok(Some(field)) = discover_focused_field(&app_el) else {
            self.clear_focus();
            return;
        };

        let field_id = self.field_id_for(&instance, &field);
        let Some((paragraphs, full_text, kind)) = read_draft(&field) else {
            self.clear_focus();
            return;
        };
        let origin = if is_web_or_electron_app(&app) || has_web_area_ancestor(&field) {
            SurfaceOrigin::WebOrElectron
        } else {
            SurfaceOrigin::Native
        };
        let placeholder_info = inspect_placeholder_signals(&field, origin);
        if is_placeholder_only_draft(&full_text, &placeholder_info) {
            self.clear_focus();
            return;
        }

        let current_frame = visible_frame_cg(&field);
        if self.last_observed_text.as_deref() != Some(full_text.as_str()) {
            self.last_observed_text = Some(full_text.clone());
            self.last_field_frame = current_frame;
            if let Some(cb) = &self.on_text_changed {
                cb(field_id, &full_text);
            }
        } else if self.last_field_frame != current_frame {
            self.last_field_frame = current_frame;
            if let Some(cb) = &self.on_geometry_changed {
                cb(field_id);
            }
        }

        self.engine.observe(DraftSnapshot {
            app: instance,
            field_id,
            paragraphs,
            full_text,
            kind,
        });
    }

    /// Updates `last_observed_text` after an in-place hotkey apply so the
    /// resulting `AXValueChanged` event does not clear remaining shifted underlines.
    pub(crate) fn record_applied_text(&mut self, field_id: u64, text: String) {
        if self
            .last_field
            .as_ref()
            .is_some_and(|(_, _, id)| *id == field_id)
        {
            self.last_observed_text = Some(text);
        }
    }

    /// Releases Chromium AX activation flags when a bundle is opted out in prefs.
    pub(crate) fn on_app_disabled(&mut self, bundle_id: &str) {
        self.activation
            .disable_bundle(bundle_id, voice_over_state());
        if self
            .last_field
            .as_ref()
            .is_some_and(|(app, _, _)| app.bundle_id == bundle_id)
        {
            self.clear_focus();
        }
    }

    /// Clears active focus when a browser host is excluded so overlays disappear immediately.
    pub(crate) fn clear_browser_focus(&mut self) {
        if self
            .last_field
            .as_ref()
            .is_some_and(|(app, _, _)| is_supported_browser_bundle(&app.bundle_id))
        {
            self.clear_focus();
        }
    }

    /// Releases all Slacker-owned Chromium AX flags before quitting.
    pub(crate) fn shutdown(&mut self) {
        self.clear_focus();
        self.activation.cleanup_all(voice_over_state());
    }

    fn clear_focus(&mut self) {
        self.ax_subscription = None;
        self.last_observed_text = None;
        self.last_field_frame = None;
        if self.last_field.take().is_some() {
            self.engine.clear_focus();
            if let Some(cb) = &self.on_focus_cleared {
                cb();
            }
        }
    }

    fn field_id_for(&mut self, instance: &AppInstance, field: &CFRetained<AXUIElement>) -> u64 {
        if let Some((prev_app, prev_field, id)) = &self.last_field {
            let prev: &AXUIElement = prev_field;
            let cur: &AXUIElement = field;
            if prev_app == instance && prev == cur {
                return *id;
            }
        }
        let id = self.next_field_id;
        self.next_field_id = self.next_field_id.wrapping_add(1);
        let had_previous = self.last_field.is_some();
        self.ax_subscription = None;
        self.last_observed_text = None;
        self.last_field_frame = None;
        self.last_field = Some((instance.clone(), field.clone(), id));
        if had_previous {
            self.engine.clear_focus();
            if let Some(cb) = &self.on_focus_cleared {
                cb();
            }
        }
        id
    }
}

impl Drop for ActiveEditorObserver {
    fn drop(&mut self) {
        if let Some(token) = self.workspace_token.take() {
            let center = NSWorkspace::sharedWorkspace().notificationCenter();
            let observer: &AnyObject = (*token).as_ref();
            // SAFETY: `token` was returned by `addObserverForName_object_queue_usingBlock`
            // on the same notification center and is removed exactly once.
            unsafe {
                center.removeObserver(observer);
            }
        }
    }
}

fn read_draft(field: &AXUIElement) -> Option<(Vec<String>, String, DraftKind)> {
    if let Ok(paragraphs) = read_plain_paragraphs(field)
        && !paragraphs.is_empty()
    {
        let full_text = paragraphs_to_text(&paragraphs);
        return Some((paragraphs, full_text, DraftKind::Plain));
    }
    let raw = read_ax_value(field)?;
    let paragraphs = split_paragraphs(&raw);
    let full_text = paragraphs_to_text(&paragraphs);
    Some((paragraphs, full_text, DraftKind::Rich))
}
