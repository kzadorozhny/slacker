//! `AppKit` window and floating panel controllers hosting `slacker_ui` views.

mod editor;
mod fix_panel;
mod settings;

use nsh_platform_macos::{
    objc2::MainThreadMarker,
    objc2_app_kit::{NSApplication, NSWindow},
};

#[expect(
    unused_imports,
    reason = "kept until standalone editor launch path is wired"
)]
pub(crate) use editor::EditorWindow;
pub(crate) use fix_panel::{
    DismissCause, EditorAppearance, FixPanel, FixPanelTriggerState, FixPanelWindowInfo,
    PanelKeyAction, PopupTarget, Rect as PanelRect, TriggerAction, detect_editor_appearance,
};
pub(crate) use settings::{SettingsHooks, SettingsWindow};

/// Forcefully activates Slacker and brings `window` to the front with key focus.
///
/// Cooperative `NSApplication::activate()` is ignored when another app is active,
/// which is always true when opening a window from an `NSStatusItem` menu in an
/// `LSUIElement` (`Accessory`) app on macOS 14+.
pub(super) fn activate_app_for_window(mtm: MainThreadMarker, window: &NSWindow) {
    #[expect(
        deprecated,
        reason = "cooperative NSApplication::activate() does not activate LSUIElement Accessory apps from an NSStatusItem menu on macOS 14+"
    )]
    NSApplication::sharedApplication(mtm).activateIgnoringOtherApps(true);
    window.makeKeyAndOrderFront(None);
    window.orderFrontRegardless();
}
