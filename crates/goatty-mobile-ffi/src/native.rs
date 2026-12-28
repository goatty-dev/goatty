//! Frames, images and line shapes for the iOS view, as plain C functions
//! (`include/goatty_frames.h`). Panics never cross into Swift.

use std::panic::{AssertUnwindSafe, catch_unwind};

use goatty_mobile_core::{pane, render};

/// `f`'s answer, or nothing at all when it panicked.
fn guarded<T: Default>(f: impl FnOnce() -> T) -> T {
    catch_unwind(AssertUnwindSafe(f)).unwrap_or_else(|_| {
        log::error!("a panic while drawing");
        T::default()
    })
}

/// The layout both sides must agree on, checked when the app starts.
#[unsafe(no_mangle)]
pub extern "C" fn goatty_layout_version() -> i32 {
    render::LAYOUT_VERSION
}

/// Write pane `pane`'s frame into `buffer`. Returns its size; `-n` when it
/// needs `n` bytes; 0 when the pane is gone.
///
/// # Safety
/// `buffer` must point to `len` bytes that nobody else uses meanwhile.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn goatty_frame(pane: u64, buffer: *mut u8, len: usize, forget: bool) -> i32 {
    guarded(|| {
        let Some(pane) = pane::by_id(pane) else { return 0 };
        // SAFETY: the caller vouches for it.
        let out = unsafe { std::slice::from_raw_parts_mut(buffer, len) };
        match pane.frame(out, forget) {
            Ok(n) => n as i32,
            Err(n) => -(n as i32),
        }
    })
}

/// Copy an image of the last frame into `buffer` as RGBA with premultiplied
/// alpha. False when it's gone or the buffer has another size.
///
/// # Safety
/// `buffer` must point to `len` bytes that nobody else uses meanwhile.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn goatty_image(pane: u64, id: u64, buffer: *mut u8, len: usize) -> bool {
    guarded(|| {
        let Some(image) = pane::by_id(pane).and_then(|p| p.image(id)) else { return false };
        if len != image.rgba.len() {
            return false;
        }
        // SAFETY: the caller vouches for it.
        let out = unsafe { std::slice::from_raw_parts_mut(buffer, len) };
        crate::premultiply(&image.rgba, out);
        true
    })
}

/// The lines and blocks of a character that joins its neighbours, for a cell
/// of `width` × `height` pixels: see `goatty_mobile_core::shapes`. Returns how
/// many numbers there are, and writes them if `capacity` is enough.
///
/// # Safety
/// `out` must point to `capacity` numbers that nobody else uses meanwhile.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn goatty_shape(character: u32, width: f32, height: f32, font_size: f32, out: *mut f32, capacity: usize) -> usize {
    guarded(|| {
        let data = char::from_u32(character).map(|c| goatty_mobile_core::shapes::encode(c, width, height, font_size)).unwrap_or_default();
        if data.len() <= capacity && !data.is_empty() {
            // SAFETY: the caller vouches for `capacity` numbers, and there are no more than that.
            unsafe { std::slice::from_raw_parts_mut(out, data.len()) }.copy_from_slice(&data);
        }
        data.len()
    })
}

/// Lines on standard error, which Xcode and the system's console show.
struct Lines;

impl log::Log for Lines {
    fn enabled(&self, about: &log::Metadata<'_>) -> bool {
        let target = about.target();
        // The SSH library logs every packet, and that this phone doesn't let it lock memory.
        let most = if target.starts_with("russh_cryptovec") {
            log::LevelFilter::Error
        } else if target.starts_with("russh") {
            log::LevelFilter::Warn
        } else {
            log::max_level()
        };
        about.level() <= most
    }

    fn log(&self, record: &log::Record<'_>) {
        if self.enabled(record.metadata()) {
            eprintln!("goatty {} {}: {}", record.level(), record.target(), record.args());
        }
    }

    fn flush(&self) {}
}

/// Send the core's log to standard error.
#[unsafe(no_mangle)]
pub extern "C" fn goatty_start_log(verbose: bool) {
    log::set_max_level(if verbose { log::LevelFilter::Debug } else { log::LevelFilter::Warn });
    let _ = log::set_logger(&Lines);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_shape_says_how_much_room_it_needs() {
        // SAFETY: no room is given, and later exactly as much as was asked for.
        unsafe {
            let n = goatty_shape('─' as u32, 10.0, 20.0, 16.0, std::ptr::null_mut(), 0);
            assert!(n > 5);
            let mut out = vec![-1.0; n];
            assert_eq!(goatty_shape('─' as u32, 10.0, 20.0, 16.0, out.as_mut_ptr(), n), n);
            assert_eq!((out[1], out[3]), (0.0, 10.0));
            assert_eq!(goatty_shape('a' as u32, 10.0, 20.0, 16.0, out.as_mut_ptr(), n), 0);
            assert_eq!(goatty_frame(u64::MAX, std::ptr::dangling_mut(), 0, false), 0);
        }
        assert_eq!(goatty_layout_version(), render::LAYOUT_VERSION);
    }
}
