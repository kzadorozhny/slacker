//! `AppKit` window and floating panel controllers hosting `slacker_ui` views.

mod editor;
mod fix_panel;
mod settings;

pub(crate) use editor::EditorWindow;
pub(crate) use fix_panel::{
    DismissCause, EditorAppearance, FixPanel, FixPanelTriggerState, FixPanelWindowInfo,
    PanelKeyAction, PopupTarget, Rect as PanelRect, TriggerAction, detect_editor_appearance,
};
pub(crate) use settings::SettingsWindow;
