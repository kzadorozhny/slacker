//! `AppKit` window and floating panel controllers hosting `slacker_ui` views.

mod editor;
mod fix_panel;
mod settings;

pub(crate) use editor::EditorWindow;
#[expect(unused_imports, reason = "wired up in hotkey flow (slacker-y9x)")]
pub(crate) use fix_panel::FixPanel;
pub(crate) use settings::SettingsWindow;
