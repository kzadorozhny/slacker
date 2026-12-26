//! `NSWorkspace` frontmost-app observer and Accessibility draft reader.

use std::{cell::RefCell, rc::Rc};

use block2::RcBlock;
use objc2::{
    rc::Retained,
    runtime::{AnyObject, ProtocolObject},
};
use objc2_app_kit::{NSWorkspace, NSWorkspaceDidActivateApplicationNotification};
use objc2_application_services::AXUIElement;
use objc2_core_foundation::CFRetained;
use objc2_foundation::{NSNotification, NSObjectProtocol};

use crate::{
    active_editor::engine::{ActiveEditorEngine, DraftKind, DraftSnapshot},
    ax::{
        ActivationState, AppActivation, AppInstance, app_element, discover_focused_field,
        frontmost_app, has_text_area, is_trusted, paragraphs_to_text, read_ax_value,
        read_plain_paragraphs, split_paragraphs, voice_over_state,
    },
};

type OptInPredicate = Box<dyn Fn(&str) -> bool>;

/// Watches the frontmost app and polls its focused AX field only when opted in.
pub(crate) struct ActiveEditorObserver {
    activation: AppActivation,
    engine: ActiveEditorEngine,
    is_opted_in: OptInPredicate,
    last_field: Option<(AppInstance, CFRetained<AXUIElement>, u64)>,
    next_field_id: u64,
    workspace_token: Option<Retained<ProtocolObject<dyn NSObjectProtocol>>>,
}

impl std::fmt::Debug for ActiveEditorObserver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ActiveEditorObserver")
            .field("activation", &self.activation)
            .field("engine", &self.engine)
            .field("next_field_id", &self.next_field_id)
            .field("has_workspace_token", &self.workspace_token.is_some())
            .finish_non_exhaustive()
    }
}

impl ActiveEditorObserver {
    /// Creates an observer wired to `engine` and an opt-in predicate checking bundle IDs.
    pub(crate) fn new(
        engine: ActiveEditorEngine,
        is_opted_in: impl Fn(&str) -> bool + 'static,
    ) -> Self {
        Self {
            activation: AppActivation::new(),
            engine,
            is_opted_in: Box::new(is_opted_in),
            last_field: None,
            next_field_id: 1,
            workspace_token: None,
        }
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

        let instance = AppInstance::from(&app);
        let state = self.activation.prepare_app(&app);
        let app_el = app_element(app.pid);

        if state == ActivationState::Preparing {
            self.engine.emit_preparing(instance.clone());
            if !has_text_area(&app_el) {
                return;
            }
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
        if full_text.trim().is_empty() {
            self.clear_focus();
            return;
        }

        self.engine.observe(DraftSnapshot {
            app: instance,
            field_id,
            paragraphs,
            full_text,
            kind,
        });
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

    /// Releases all Slacker-owned Chromium AX flags before quitting.
    pub(crate) fn shutdown(&mut self) {
        self.clear_focus();
        self.activation.cleanup_all(voice_over_state());
    }

    fn clear_focus(&mut self) {
        if self.last_field.take().is_some() {
            self.engine.clear_focus();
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
        self.last_field = Some((instance.clone(), field.clone(), id));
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
    if let Ok(paragraphs) = read_plain_paragraphs(field) {
        let full_text = paragraphs_to_text(&paragraphs);
        return Some((paragraphs, full_text, DraftKind::Plain));
    }
    let raw = read_ax_value(field)?;
    let paragraphs = split_paragraphs(&raw);
    let full_text = paragraphs_to_text(&paragraphs);
    Some((paragraphs, full_text, DraftKind::Rich))
}
