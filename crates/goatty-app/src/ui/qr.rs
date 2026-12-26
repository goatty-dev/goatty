//! A QR code to scan with a phone (Settings → Network → Pair a phone).
//!
//! Always black on white with the standard's quiet zone, whatever the theme:
//! many scanners refuse an inverted or low-contrast code. `goattyd net pair
//! --qr` draws the same codes in the terminal (`goatty-daemon/src/qr.rs`).

use std::rc::Rc;

use gpui::{Bounds, IntoElement, ParentElement, Pixels, Role, SharedString, Styled, canvas, div, fill, point, prelude::*, px, size};
use qrcodegen::{QrCode, QrCodeEcc};

use super::style::radius;

/// Light modules around the code; scanners need them (the standard says 4).
const QUIET: usize = 4;

/// A QR code ready to paint.
#[derive(Clone)]
pub struct Qr {
    /// Modules per side, with the quiet zone.
    side: usize,
    /// Neighboring dark modules of a row: (x, y, how many).
    runs: Rc<[(usize, usize, usize)]>,
}

impl Qr {
    /// `None` when `text` is too long for a QR code.
    pub fn new(text: &str) -> Option<Self> {
        // The lowest level: on a screen nothing is dirty or torn, and bigger
        // modules scan better. qrcodegen raises it where that costs no size.
        let code = QrCode::encode_text(text, QrCodeEcc::Low).ok()?;
        let mut runs: Vec<(usize, usize, usize)> = Vec::new();
        for y in 0..code.size() {
            for x in (0..code.size()).filter(|&x| code.get_module(x, y)) {
                let (x, y) = (x as usize + QUIET, y as usize + QUIET);
                match runs.last_mut() {
                    Some((start, row, len)) if *row == y && *start + *len == x => *len += 1,
                    _ => runs.push((x, y, 1)),
                }
            }
        }
        Some(Self { side: code.size() as usize + 2 * QUIET, runs: runs.into() })
    }

    /// The code on a white square about `width` wide: as wide as whole
    /// pixels per module make it. `label` is what screen readers say.
    pub fn show(&self, id: &'static str, label: impl Into<SharedString>, width: f32) -> impl IntoElement {
        let qr = self.clone();
        let width = (width / self.side as f32).round().max(3.) * self.side as f32;
        div()
            .id(id)
            .role(Role::Image)
            .aria_label(label.into())
            .flex_none()
            .size(px(width))
            .rounded(px(radius::of(radius::CONTROL)))
            .bg(gpui::white())
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        for b in qr.quads(bounds, window.scale_factor()) {
                            window.paint_quad(fill(b, gpui::black()));
                        }
                    },
                )
                .size_full(),
            )
    }

    /// Where the dark modules go in `bounds`. Modules are whole device pixels
    /// (as large as fit, centered), or anti-aliasing would draw light seams
    /// through the code.
    fn quads(&self, bounds: Bounds<Pixels>, scale: f32) -> impl Iterator<Item = Bounds<Pixels>> {
        let device = |p: Pixels| f32::from(p) * scale;
        let room = device(bounds.size.width.min(bounds.size.height));
        let module = (room / self.side as f32).floor().max(1.);
        let margin = (room - module * self.side as f32) / 2.;
        let left = (device(bounds.origin.x) + margin).round();
        let top = (device(bounds.origin.y) + margin).round();
        self.runs.iter().map(move |&(x, y, len)| {
            Bounds::new(
                point(px((left + x as f32 * module) / scale), px((top + y as f32 * module) / scale)),
                size(px(len as f32 * module / scale), px(module / scale)),
            )
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As long as pairing codes get: long names and both addresses.
    fn text() -> String {
        format!("goatty-pair:{}", "Ab3_".repeat(60))
    }

    #[test]
    fn paints_every_dark_module_and_nothing_else() {
        let code = QrCode::encode_text(&text(), QrCodeEcc::Low).unwrap();
        let qr = Qr::new(&text()).unwrap();
        assert_eq!(qr.side, code.size() as usize + 8);
        let mut dark = vec![vec![false; qr.side]; qr.side];
        for &(x, y, len) in qr.runs.iter() {
            for cell in &mut dark[y][x..x + len] {
                assert!(!*cell, "painted twice");
                *cell = true;
            }
        }
        for (y, row) in dark.iter().enumerate() {
            for (x, &on) in row.iter().enumerate() {
                assert_eq!(on, code.get_module(x as i32 - 4, y as i32 - 4), "{x},{y}");
            }
        }
    }

    #[test]
    fn modules_are_whole_device_pixels_inside_the_square() {
        let qr = Qr::new(&text()).unwrap();
        for scale in [1., 1.25, 1.5, 2.] {
            let side = 5. * qr.side as f32;
            let bounds = Bounds::new(point(px(13.4), px(27.7)), size(px(side), px(side)));
            for b in qr.quads(bounds, scale) {
                for v in [b.origin.x, b.origin.y, b.size.width, b.size.height] {
                    let v = f32::from(v) * scale;
                    assert!((v - v.round()).abs() < 0.01, "{v} at {scale}");
                }
                assert!(b.origin.x > bounds.origin.x && b.right() < bounds.right(), "{b:?} at {scale}");
                assert!(b.origin.y > bounds.origin.y && b.bottom() < bounds.bottom(), "{b:?} at {scale}");
            }
        }
    }

    #[test]
    fn too_long_is_no_code() {
        assert!(Qr::new(&"x".repeat(5000)).is_none());
    }
}
