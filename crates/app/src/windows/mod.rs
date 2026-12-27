//! `AppKit` window and floating panel controllers hosting `slacker_ui` views.

mod editor;
mod fix_panel;
mod settings;

pub(crate) use editor::EditorWindow;
pub(crate) use fix_panel::{FixPanel, FixPanelWindowInfo, PopupTarget, Rect as PanelRect};
pub(crate) use settings::SettingsWindow;
