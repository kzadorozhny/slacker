//! Slacker: a macOS menu bar app that fixes typos and grammar in other apps' text fields.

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
mod logging;
#[expect(dead_code, reason = "wired up during host integration")]
mod menu;
mod panel;
#[expect(
    dead_code,
    reason = "wired into fix panel and hotkey flow in slacker-y9x"
)]
mod pasteboard;
#[expect(dead_code, reason = "wired up during host integration")]
mod prefs;
#[expect(dead_code, reason = "wired up during host integration (slacker-y9x)")]
mod settings_window;
mod ui;

fn main() {
    logging::init();
    host::run();
}
