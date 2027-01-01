//! Single-instance standalone editor window hosting [`EditorView`].

use std::{cell::RefCell, rc::Rc};

use nsh_platform_macos::{
    AppOptions, AppView, Root,
    objc2::{MainThreadMarker, MainThreadOnly as _, rc::Retained},
    objc2_app_kit::{
        NSApplication, NSBackingStoreType, NSWindow, NSWindowCollectionBehavior, NSWindowStyleMask,
    },
    objc2_foundation::{NSPoint, NSRect, NSSize, NSString},
};
use slacker_ui::{EDITOR_DEFAULT_HEIGHT, EDITOR_DEFAULT_WIDTH, EditorView};

#[expect(
    dead_code,
    reason = "standalone editor window kept until its launch path is wired"
)]
const EDITOR_TITLE: &str = "Slacker";

#[expect(
    dead_code,
    reason = "standalone editor window kept until its launch path is wired"
)]
struct LiveEditor {
    window: Retained<NSWindow>,
    app_view: Rc<AppView>,
}

/// Lazy single-instance standalone editor window hosting [`EditorView`].
#[expect(
    dead_code,
    reason = "standalone editor window kept until its launch path is wired"
)]
pub(crate) struct EditorWindow {
    mtm: MainThreadMarker,
    live: RefCell<Option<LiveEditor>>,
}

#[expect(
    dead_code,
    reason = "standalone editor window kept until its launch path is wired"
)]
impl EditorWindow {
    /// Creates a lazy single-instance editor window controller on the main thread.
    pub(crate) const fn new(mtm: MainThreadMarker) -> Self {
        Self {
            mtm,
            live: RefCell::new(None),
        }
    }

    fn ensure_window(&self) {
        if self.live.borrow().is_some() {
            return;
        }
        let rect = NSRect::new(
            NSPoint::new(0.0, 0.0),
            NSSize::new(
                f64::from(EDITOR_DEFAULT_WIDTH),
                f64::from(EDITOR_DEFAULT_HEIGHT),
            ),
        );
        let style = NSWindowStyleMask::Titled
            | NSWindowStyleMask::Closable
            | NSWindowStyleMask::Miniaturizable
            | NSWindowStyleMask::Resizable;
        // SAFETY: `self.mtm` proves execution on the AppKit main thread, the style mask
        // and backing store are valid constants, and `defer: false` initializes the
        // window immediately for the lifetime of `LiveEditor`.
        let window = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                NSWindow::alloc(self.mtm),
                rect,
                style,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        // SAFETY: `EditorWindow` retains `window` via `Retained` and reuses it across
        // close/reopen cycles rather than letting AppKit release it on close.
        unsafe {
            window.setReleasedWhenClosed(false);
        }
        window.setTitle(&NSString::from_str(EDITOR_TITLE));
        window.setCollectionBehavior(NSWindowCollectionBehavior::MoveToActiveSpace);
        window.center();

        let app_view = AppView::new(
            self.mtm,
            AppOptions {
                title: String::from(EDITOR_TITLE),
                size: (
                    i32::from(EDITOR_DEFAULT_WIDTH),
                    i32::from(EDITOR_DEFAULT_HEIGHT),
                ),
                ..AppOptions::default()
            },
        );
        app_view.load(Root::of::<EditorView>().into());
        window.setContentView(Some(&app_view.view()));

        *self.live.borrow_mut() = Some(LiveEditor { window, app_view });
    }

    /// Opens the editor window (creating it on first call), activates Slacker,
    /// and brings the window to front with key focus.
    pub(crate) fn open(&self) {
        self.ensure_window();
        let borrow = self.live.borrow();
        let Some(live) = borrow.as_ref() else {
            return;
        };
        if live.window.isMiniaturized() {
            live.window.deminiaturize(None);
        }
        // `NSApplication::activate()` brings an `LSUIElement` (`Accessory`) app
        // forward cleanly on macOS 14+ without the deprecated `ignoringOtherApps`.
        NSApplication::sharedApplication(self.mtm).activate();
        live.window.makeKeyAndOrderFront(None);
        live.window.orderFrontRegardless();
    }
}

impl Drop for EditorWindow {
    fn drop(&mut self) {
        if let Some(live) = self.live.borrow_mut().take() {
            live.window.orderOut(None);
            live.app_view.stop();
        }
    }
}
