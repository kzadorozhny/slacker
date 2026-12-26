//! Slacker: a macOS menu bar app that fixes typos and grammar in other apps' text fields.

mod active_editor;
mod apple;
mod ax;
mod backend;
mod claude;
mod host;
mod hotkey;
mod logging;
mod menu;
mod pasteboard;
mod prefs;
mod windows;

fn main() {
    logging::init();
    host::run();
}
