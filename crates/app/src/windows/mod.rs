//! `AppKit` window and floating panel controllers hosting `slacker_ui` views.

mod editor;
mod fix_panel;
mod settings;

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
