//! Slacker: a macOS menu bar app that fixes typos and grammar in other apps' text fields.

mod active_editor;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "wired into hotkey flow and Settings in slacker-y9x / slacker-fgz"
    )
)]
mod apple_intelligence;
mod ax;
#[cfg_attr(
    not(test),
    expect(
        dead_code,
        reason = "wired into hotkey flow and Settings in slacker-y9x / slacker-fgz"
    )
)]
mod backend;
#[cfg_attr(
    not(test),
    expect(dead_code, reason = "wired into hotkey flow in slacker-y9x")
)]
mod claude;
mod host;
mod hotkey;
mod logging;
mod menu;
mod panel;
#[expect(
    dead_code,
    reason = "wired into fix panel and hotkey flow in slacker-y9x"
)]
mod pasteboard;
mod prefs;
mod settings_window;

fn main() {
    logging::init();
    host::run();
}
