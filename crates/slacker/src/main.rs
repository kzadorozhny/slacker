//! Slacker: a macOS menu bar app that fixes typos and grammar in other apps' text fields.

mod ax;
mod host;
#[expect(dead_code, reason = "wired up during host integration")]
mod menu;
mod panel;
#[expect(dead_code, reason = "wired up during host integration")]
mod prefs;
mod ui;

fn main() {
    host::run();
}
