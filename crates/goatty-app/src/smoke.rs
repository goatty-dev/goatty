//! `goatty --smoke-test` (hidden): start the GUI the normal way and exit 0
//! once the first window has drawn and presented a frame. release.yml runs it
//! on every built package (`scripts/gui-smoke.sh`, `scripts/gui-smoke.ps1`), so
//! a release whose app panics or fails on the way to its first frame isn't
//! published (`docs/releasing.md`).
//!
//! It fails with
//! - the panic's own exit status, when anything on the way panics,
//! - 1, when the app ends without having drawn a frame (no window, no GPU),
//! - 2, when no frame came within [`TIMEOUT`],
//! - 3, when it drew but didn't quit within [`TIMEOUT`].

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use gpui::Window;

/// Generous: software rendering on a CI runner, and a cold goattyd.
const TIMEOUT: Duration = Duration::from_secs(90);

static ENABLED: AtomicBool = AtomicBool::new(false);
static DRAWN: AtomicBool = AtomicBool::new(false);

const PREFIX: &str = "goatty --smoke-test";

pub fn enabled() -> bool {
    ENABLED.load(Ordering::SeqCst)
}

/// Turn the smoke test on (before `app::run`) and start its watchdog.
pub fn enable() {
    // Without a display server gpui on Linux quietly runs headless and
    // "draws" nothing: that's no test.
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    if std::env::var_os("DISPLAY").is_none() && std::env::var_os("WAYLAND_DISPLAY").is_none() {
        fail("neither DISPLAY nor WAYLAND_DISPLAY is set, so there's no window to draw (run it under Xvfb)");
    }
    ENABLED.store(true, Ordering::SeqCst);
    let _ = std::thread::Builder::new().name("smoke-watchdog".into()).spawn(|| {
        std::thread::sleep(TIMEOUT);
        if DRAWN.load(Ordering::SeqCst) {
            eprintln!("{PREFIX}: drew a frame, but didn't quit within {}s", TIMEOUT.as_secs());
            std::process::exit(3);
        }
        eprintln!("{PREFIX}: no frame within {}s", TIMEOUT.as_secs());
        std::process::exit(2);
    });
}

/// Called with each new terminal window: once a frame after its first has
/// started, the first one was drawn and presented, so quit.
pub fn watch(window: &Window) {
    if !enabled() {
        return;
    }
    // Next-frame callbacks run at the start of a frame, before it draws: the
    // nested one runs only after the frame of the outer one is on screen.
    window.on_next_frame(|window, _| {
        window.on_next_frame(|_, cx| {
            if !DRAWN.swap(true, Ordering::SeqCst) {
                eprintln!("{PREFIX}: first frame drawn, quitting");
                cx.quit();
            }
        });
    });
}

/// A terminal window couldn't open: during the smoke test, exit 1 right away
/// (macOS would exit 0 on the quit that follows).
pub fn window_failed(e: &anyhow::Error) {
    if enabled() {
        fail(&format!("couldn't open the terminal window: {e:#}"));
    }
}

fn fail(why: &str) -> ! {
    eprintln!("{PREFIX}: {why}");
    std::process::exit(1);
}

/// After `app::run` returned: it must have drawn.
pub fn finish() {
    if enabled() && !DRAWN.load(Ordering::SeqCst) {
        eprintln!("{PREFIX}: the app ended without drawing a frame");
        std::process::exit(1);
    }
    // scripts/gui-smoke.ps1 then checks the shortcut it put in the sandbox.
    #[cfg(windows)]
    if enabled() {
        crate::start_menu::wait();
    }
}
