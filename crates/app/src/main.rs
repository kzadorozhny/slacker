//! Slacker: a macOS menu bar app that fixes typos and grammar in other apps' text fields.

mod active_editor;
mod app_test_hook;
mod apple;
mod ax;
mod backend;
mod claude;
mod harper;
mod host;
mod hotkey;
mod logging;
mod menu;
mod pasteboard;
mod prefs;
mod status_icon;
mod system;
mod windows;

fn main() {
    logging::init();
    host::run();
}
