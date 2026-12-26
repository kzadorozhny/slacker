//! `AppKit` host window embedding Slacker's Rust-only NSH [`AppView`].

use nsh_platform_macos::{
    AppOptions, AppView, Root,
    objc2::{MainThreadMarker, MainThreadOnly as _},
    objc2_app_kit::{
        NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSWindow,
        NSWindowStyleMask,
    },
    objc2_foundation::{NSPoint, NSRect, NSSize, NSString},
    set_ui_sets,
};

const WINDOW_WIDTH: i32 = 420;
const WINDOW_HEIGHT: i32 = 220;

/// Launches the `AppKit` event loop with an `NSWindow` hosting Slacker's NSH [`AppView`].
pub(crate) fn run() {
    log::info!("Launching Slacker AppKit host window");
    let mtm = MainThreadMarker::new().expect("Slacker must run on the main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);

    set_ui_sets(vec![nsh_base::registry()]);

    let rect = NSRect::new(
        NSPoint::new(0.0, 0.0),
        NSSize::new(f64::from(WINDOW_WIDTH), f64::from(WINDOW_HEIGHT)),
    );
    let style = NSWindowStyleMask::Titled
        | NSWindowStyleMask::Closable
        | NSWindowStyleMask::Miniaturizable
        | NSWindowStyleMask::Resizable;
    // SAFETY: `mtm` proves execution on the AppKit main thread, the style mask
    // and backing store are valid constants, and `defer: false` initializes the
    // window immediately for the lifetime of this function.
    let window = unsafe {
        NSWindow::initWithContentRect_styleMask_backing_defer(
            NSWindow::alloc(mtm),
            rect,
            style,
            NSBackingStoreType::Buffered,
            false,
        )
    };
    window.setTitle(&NSString::from_str("Slacker"));
    window.center();

    let app_view = AppView::new(
        mtm,
        AppOptions {
            title: String::from("Slacker"),
            size: (WINDOW_WIDTH, WINDOW_HEIGHT),
            ..AppOptions::default()
        },
    );
    app_view.load(Root::of::<crate::ui::App>().into());
    window.setContentView(Some(&app_view.view()));

    window.makeKeyAndOrderFront(None);
    window.orderFrontRegardless();
    app.activate();
    app.run();

    app_view.stop();
}
