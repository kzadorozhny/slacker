//! Opt-in Tier 3 smoke-test hook gated on `SLACKER_APP_TEST_DIR` (`slacker-b87`).
//!
//! Completely inert on normal launches: when `SLACKER_APP_TEST_DIR` is unset or
//! empty, [`maybe_start`] returns `None` immediately with zero timers, threads,
//! or filesystem activity.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    env, fs,
    path::{Path, PathBuf},
    rc::{Rc, Weak},
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

use dispatch2::{DispatchQueue, DispatchTime};
use nsh_platform_macos::{objc2::MainThreadMarker, objc2_app_kit::NSApplication};
use serde_json::{Value as JsonValue, json};
use slacker_ui::{FallbackReason, FixPanelContent, TrustStatus};

use crate::{
    active_editor::ActiveEditorCoordinator,
    ax::Rect as AxRect,
    menu::check_accessibility_trust,
    windows::{FixPanel, FixPanelWindowInfo, PanelRect},
};

const APP_TEST_DIR_ENV: &str = "SLACKER_APP_TEST_DIR";
const COMMAND_FILE_NAME: &str = "command.json";
const STATE_FILE_NAME: &str = "state.json";
const STATE_TMP_FILE_NAME: &str = "state.json.tmp";
const POLL_INTERVAL: Duration = Duration::from_millis(50);

static NEXT_HOOK_ID: AtomicU64 = AtomicU64::new(1);

thread_local! {
    static HOOK_REGISTRY: RefCell<HashMap<u64, Weak<HookState>>> = RefCell::new(HashMap::new());
}

/// Active guard keeping the opt-in smoke-test hook registered for the app lifetime.
pub(crate) struct AppTestHook {
    id: u64,
    state: Rc<HookState>,
}

impl Drop for AppTestHook {
    fn drop(&mut self) {
        self.state.stopped.set(true);
        HOOK_REGISTRY.with_borrow_mut(|registry| {
            registry.remove(&self.id);
        });
    }
}

struct HookState {
    id: u64,
    mtm: MainThreadMarker,
    dir: PathBuf,
    fix_panel: Rc<FixPanel>,
    coordinator: Option<Rc<ActiveEditorCoordinator>>,
    last_seq: Cell<u64>,
    dismiss_count: Rc<Cell<u64>>,
    stopped: Cell<bool>,
}

/// Starts the smoke-test control loop only when `SLACKER_APP_TEST_DIR` is set and non-empty.
pub(crate) fn maybe_start(
    mtm: MainThreadMarker,
    fix_panel: Rc<FixPanel>,
    coordinator: Option<Rc<ActiveEditorCoordinator>>,
) -> Option<AppTestHook> {
    let dir = env::var_os(APP_TEST_DIR_ENV)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)?;

    let dismiss_count = Rc::new(Cell::new(0_u64));
    let dismiss_counter = Rc::clone(&dismiss_count);
    // Safe while `app_test_hook` is the sole `on_dismiss` subscriber; guarded by `SLACKER_APP_TEST_DIR`.
    fix_panel.on_dismiss(move || {
        dismiss_counter.set(dismiss_counter.get().saturating_add(1));
    });

    let id = NEXT_HOOK_ID.fetch_add(1, Ordering::Relaxed);
    let state = Rc::new(HookState {
        id,
        mtm,
        dir,
        fix_panel,
        coordinator,
        last_seq: Cell::new(0),
        dismiss_count,
        stopped: Cell::new(false),
    });

    HOOK_REGISTRY.with_borrow_mut(|registry| {
        registry.insert(id, Rc::downgrade(&state));
    });

    log::info!("Tier 3 app-test hook active in {}", state.dir.display());
    state.write_state();
    state.schedule_poll();

    Some(AppTestHook { id, state })
}

impl HookState {
    fn schedule_poll(&self) {
        if self.stopped.get() {
            return;
        }
        let Ok(when) = DispatchTime::try_from(POLL_INTERVAL) else {
            return;
        };
        let id = self.id;
        let _ = DispatchQueue::main().after(when, move || {
            with_hook(id, |hook| {
                hook.poll_command();
                hook.schedule_poll();
            });
        });
    }

    fn poll_command(&self) {
        if self.stopped.get() {
            return;
        }
        let cmd_path = self.dir.join(COMMAND_FILE_NAME);
        let Ok(raw) = fs::read_to_string(&cmd_path) else {
            return;
        };
        let Ok(value) = serde_json::from_str::<JsonValue>(&raw) else {
            log::warn!(
                "app-test hook ignoring invalid JSON in {}",
                cmd_path.display()
            );
            return;
        };
        let Some(seq) = value.get("seq").and_then(JsonValue::as_u64) else {
            return;
        };
        if seq <= self.last_seq.get() {
            return;
        }

        let Some(action) = value.get("action").and_then(JsonValue::as_str) else {
            self.last_seq.set(seq);
            self.write_state();
            return;
        };

        self.last_seq.set(seq);
        match action {
            "snapshot" => {}
            "show_fix_panel" => self.handle_show_fix_panel(&value),
            "hide_fix_panel" => self.fix_panel.hide(),
            "show_overlay" => self.handle_show_overlay(&value),
            "hide_overlay" => {
                if let Some(coord) = self.coordinator.as_ref() {
                    coord.clear_smoke_test_overlay();
                }
            }
            "quit" => {
                self.write_state();
                self.stopped.set(true);
                NSApplication::sharedApplication(self.mtm).terminate(None);
                return;
            }
            other => {
                log::warn!("app-test hook ignoring unknown action: {other}");
            }
        }
        self.write_state();
    }

    fn handle_show_fix_panel(&self, value: &JsonValue) {
        let Some(anchor) = value.get("anchor").and_then(parse_panel_rect) else {
            log::warn!("app-test hook show_fix_panel missing valid anchor");
            return;
        };
        let suggested_text = value
            .get("suggested_text")
            .and_then(JsonValue::as_str)
            .unwrap_or("The quick brown fox jumps over the lazy dog.")
            .to_owned();
        let detail = value
            .get("detail")
            .and_then(JsonValue::as_str)
            .map(ToOwned::to_owned);
        self.fix_panel.show(
            anchor,
            FixPanelContent {
                reason: FallbackReason::LargeRewrite {
                    distance_percent: Some(42),
                },
                suggested_text,
                detail,
            },
        );
    }

    fn handle_show_overlay(&self, value: &JsonValue) {
        let Some(coord) = self.coordinator.as_ref() else {
            log::warn!("app-test hook show_overlay skipped: coordinator unavailable");
            return;
        };
        let Some(rect) = value.get("rect").and_then(parse_ax_rect) else {
            log::warn!("app-test hook show_overlay missing valid rect");
            return;
        };
        coord.show_smoke_test_overlay(rect);
    }

    fn write_state(&self) {
        let fix_panel = panel_info_json(self.fix_panel.window_info());
        let overlay = self.coordinator.as_ref().map(|coord| {
            let info = coord.overlay_window_info();
            let frame = info.frame.map(|rect| {
                json!({
                    "x": rect.x,
                    "y": rect.y,
                    "width": rect.width,
                    "height": rect.height,
                })
            });
            json!({
                "window_id": info.window_id,
                "level": info.level,
                "expected_level": info.expected_level,
                "visible": info.visible,
                "ignores_mouse_events": info.ignores_mouse_events,
                "frame": frame,
            })
        });
        let payload = json!({
            "pid": std::process::id(),
            "last_seq": self.last_seq.get(),
            "accessibility_trusted": check_accessibility_trust() == TrustStatus::Trusted,
            "fix_panel": fix_panel,
            "overlay": overlay,
            "dismiss_count": self.dismiss_count.get(),
        });
        write_json_atomic(&self.dir, &payload);
    }
}

fn with_hook(id: u64, f: impl FnOnce(&HookState)) {
    let weak = HOOK_REGISTRY.with_borrow(|registry| registry.get(&id).cloned());
    if let Some(hook) = weak.and_then(|w| w.upgrade()) {
        f(&hook);
    }
}

fn panel_info_json(info: FixPanelWindowInfo) -> JsonValue {
    json!({
        "window_id": info.window_id,
        "level": info.level,
        "expected_level": info.expected_level,
        "visible": info.visible,
        "can_become_key": info.can_become_key,
        "can_become_main": info.can_become_main,
        "frame": {
            "x": info.frame.x,
            "y": info.frame.y,
            "width": info.frame.width,
            "height": info.frame.height,
        }
    })
}

fn parse_rect_fields(value: &JsonValue) -> Option<(f64, f64, f64, f64)> {
    let x = value.get("x")?.as_f64()?;
    let y = value.get("y")?.as_f64()?;
    let width = value.get("width")?.as_f64()?;
    let height = value.get("height")?.as_f64()?;
    if !x.is_finite()
        || !y.is_finite()
        || !width.is_finite()
        || !height.is_finite()
        || width <= 0.0
        || height <= 0.0
    {
        return None;
    }
    Some((x, y, width, height))
}

fn parse_panel_rect(value: &JsonValue) -> Option<PanelRect> {
    let (x, y, width, height) = parse_rect_fields(value)?;
    Some(PanelRect::new(x, y, width, height))
}

fn parse_ax_rect(value: &JsonValue) -> Option<AxRect> {
    let (x, y, width, height) = parse_rect_fields(value)?;
    Some(AxRect {
        x,
        y,
        width,
        height,
    })
}

fn write_json_atomic(dir: &Path, payload: &JsonValue) {
    let bytes = match serde_json::to_vec(payload) {
        Ok(bytes) => bytes,
        Err(err) => {
            log::warn!("app-test hook failed to serialize state JSON: {err}");
            return;
        }
    };
    let tmp_path = dir.join(STATE_TMP_FILE_NAME);
    let final_path = dir.join(STATE_FILE_NAME);
    if let Err(err) = fs::write(&tmp_path, bytes) {
        log::warn!(
            "app-test hook failed to write {}: {err}",
            tmp_path.display()
        );
        return;
    }
    if let Err(err) = fs::rename(&tmp_path, &final_path) {
        log::warn!(
            "app-test hook failed to rename {} to {}: {err}",
            tmp_path.display(),
            final_path.display()
        );
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::{parse_ax_rect, parse_panel_rect};
    use crate::{ax::Rect as AxRect, windows::PanelRect};

    #[test]
    fn parses_finite_rects_and_rejects_invalid_values() {
        let valid = json!({"x": 10.5, "y": 20.0, "width": 300.0, "height": 42.0});
        assert_eq!(
            parse_panel_rect(&valid),
            Some(PanelRect::new(10.5, 20.0, 300.0, 42.0)),
            "expected valid panel rect"
        );
        assert_eq!(
            parse_ax_rect(&valid),
            Some(AxRect {
                x: 10.5,
                y: 20.0,
                width: 300.0,
                height: 42.0,
            }),
            "expected valid AX rect"
        );

        let missing = json!({"x": 10.0, "y": 20.0, "width": 300.0});
        assert_eq!(
            parse_panel_rect(&missing),
            None,
            "missing height should fail"
        );
        assert_eq!(parse_ax_rect(&missing), None, "missing height should fail");

        let zero_size = json!({"x": 10.0, "y": 20.0, "width": 0.0, "height": 42.0});
        assert_eq!(
            parse_panel_rect(&zero_size),
            None,
            "non-positive width should fail"
        );
        assert_eq!(
            parse_ax_rect(&zero_size),
            None,
            "non-positive width should fail"
        );
    }
}
