//! The chrome's fill while it's see-through (`terminal.translucent_chrome`
//! with `terminal.opacity` below 1, #415), like a compositor's window
//! opacity rule.
//!
//! Opaque, the tab bar and the sidebar paint their color under everything,
//! and the active tab and the panes card paint over it. See-through, a fill
//! over another shows darker (and blurs less), so every spot gets exactly
//! one fill:
//!
//! - **Tab bar**: the bar's color is one even-odd path with a hole in the
//!   active tab's shape (its rounded top and, for modern tabs, the flared
//!   bottom corners). The tab paints its own background; the flares'
//!   terminal-colored wedges and the seam beside the tab are painted here.
//!   The active tab tells where it is during prepaint (`tab_motion`'s
//!   `Motion::record`, which also moves it while the highlight glides
//!   between tabs), and GPUI prepaints the whole window before anything
//!   paints.
//! - **Sidebar**: the bar's color around the panes card, with a hole in the
//!   card's rounded shape; the tiled panes round the card's corners
//!   themselves (`PaneSurface::corners`).
//!
//! Lines (the seam, outlines, group lines) stay opaque: they meet and
//! cross, where translucent ones would show darker overlaps.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{Bounds, ContentMask, Corners, Hsla, IntoElement, PathBuilder, Pixels, Point, Styled, Window, canvas, fill, point, px, size};

/// Bézier handle length for a quarter circle of radius 1.
const KAPPA: f32 = 0.552_284_7;

/// Where the active tab was laid out this frame: its bounds and the part of
/// the window the tab strip shows (the strip scrolls).
pub(super) type TabSlot = Rc<Cell<Option<(Bounds<Pixels>, Bounds<Pixels>)>>>;

/// The active tab's shape.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct TabShape {
    /// Its top corners.
    pub radius: Pixels,
    /// Its bottom corners curve out into the bar this far (0: square).
    pub flare: Pixels,
}

/// The tab bar's fill (first in the bar): the bar's `bar` color around the
/// active tab, the flares' `terminal` wedges, and the `seam` along the
/// bottom beside the tab. `top` rounds the bar's top corners.
pub(super) fn tab_bar(slot: TabSlot, shape: TabShape, top: (Pixels, Pixels), bar: Hsla, terminal: Hsla, seam: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let corners = Corners { top_left: top.0, top_right: top.1, ..Corners::default() };
            let tab = slot.get().filter(|(tab, strip)| tab.intersects(&bounds) && strip.intersects(tab));
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                let mut b = PathBuilder::fill();
                rounded_rect(&mut b, bounds, corners);
                if let Some((tab, _)) = tab {
                    tab_outline(&mut b, tab, shape);
                }
                paint(b, bar, window);
                let Some((tab, strip)) = tab else {
                    window.paint_quad(fill(seam_line(bounds, bounds.left(), bounds.right()), seam));
                    return;
                };
                // The strip clips the tab: the part of its shape outside the
                // strip shows the bar.
                for outside in [
                    Bounds::from_corners(bounds.origin, point(strip.left(), bounds.bottom())),
                    Bounds::from_corners(point(strip.right(), bounds.top()), bounds.bottom_right()),
                ] {
                    if outside.size.width > px(0.) {
                        window.with_content_mask(Some(ContentMask { bounds: outside }), |window| {
                            let mut b = PathBuilder::fill();
                            tab_outline(&mut b, tab, shape);
                            paint(b, bar, window);
                        });
                    }
                }
                window.with_content_mask(Some(ContentMask { bounds: strip }), |window| {
                    for left in [true, false] {
                        if let Some(b) = flare_wedge(tab, shape.flare, left) {
                            paint(b, terminal, window);
                        }
                    }
                });
                let (from, to) = open_span(tab, strip, shape.flare);
                window.paint_quad(fill(seam_line(bounds, bounds.left(), from), seam));
                window.paint_quad(fill(seam_line(bounds, to, bounds.right()), seam));
            });
        },
    )
    .absolute()
    .inset_0()
}

/// The sidebar layout's fill (first in its row): the bar's color around the
/// panes card, whose interior is `card` (the panes' bounds this frame),
/// rounded by `radius`.
pub(super) fn around_card(card: Rc<Cell<Bounds<Pixels>>>, radius: Pixels, bar: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let card = card.get();
            let mut b = PathBuilder::fill();
            rounded_rect(&mut b, bounds, Corners::default());
            if card.size.width > px(0.) && card.size.height > px(0.) && bounds.intersects(&card) {
                rounded_rect(&mut b, card, Corners::all(radius));
            }
            window.with_content_mask(Some(ContentMask { bounds }), |window| paint(b, bar, window));
        },
    )
    .absolute()
    .inset_0()
}

fn paint(b: PathBuilder, color: Hsla, window: &mut Window) {
    match b.build() {
        Ok(path) => window.paint_path(path, color),
        Err(e) => log::debug!("backdrop path: {e:?}"),
    }
}

/// The 1 px seam along `bar`'s bottom, from `from` to `to`.
fn seam_line(bar: Bounds<Pixels>, from: Pixels, to: Pixels) -> Bounds<Pixels> {
    let to = to.max(from);
    Bounds::new(point(from, bar.bottom() - px(1.)), size(to - from, px(1.)))
}

/// Where the seam opens for the active tab: its width plus its flares, as
/// far as the strip shows it.
fn open_span(tab: Bounds<Pixels>, strip: Bounds<Pixels>, flare: Pixels) -> (Pixels, Pixels) {
    let from = (tab.left() - flare).max(strip.left());
    let to = (tab.right() + flare).min(strip.right());
    (from, to.max(from))
}

/// A quarter circle from `from` to `to` around `center`: the corner of
/// the square they span.
fn quarter(b: &mut PathBuilder, from: Point<Pixels>, to: Point<Pixels>, center: Point<Pixels>) {
    // Each handle leaves its end along the tangent, towards the square's
    // corner opposite `center`.
    let corner = point(from.x + to.x - center.x, from.y + to.y - center.y);
    let handle = |end: Point<Pixels>| point(end.x + (corner.x - end.x) * KAPPA, end.y + (corner.y - end.y) * KAPPA);
    b.cubic_bezier_to(to, handle(from), handle(to));
}

/// A rectangle with rounded corners, as one closed sub-path.
fn rounded_rect(b: &mut PathBuilder, r: Bounds<Pixels>, c: Corners<Pixels>) {
    let (l, t, rt, bt) = (r.left(), r.top(), r.right(), r.bottom());
    b.move_to(point(l, t + c.top_left));
    if c.top_left > px(0.) {
        quarter(b, point(l, t + c.top_left), point(l + c.top_left, t), point(l + c.top_left, t + c.top_left));
    }
    b.line_to(point(rt - c.top_right, t));
    if c.top_right > px(0.) {
        quarter(b, point(rt - c.top_right, t), point(rt, t + c.top_right), point(rt - c.top_right, t + c.top_right));
    }
    b.line_to(point(rt, bt - c.bottom_right));
    if c.bottom_right > px(0.) {
        quarter(b, point(rt, bt - c.bottom_right), point(rt - c.bottom_right, bt), point(rt - c.bottom_right, bt - c.bottom_right));
    }
    b.line_to(point(l + c.bottom_left, bt));
    if c.bottom_left > px(0.) {
        quarter(b, point(l + c.bottom_left, bt), point(l, bt - c.bottom_left), point(l + c.bottom_left, bt - c.bottom_left));
    }
    b.close();
}

/// The active tab's highlight drawn on its own, while it glides to
/// another tab (`tab_motion`): its `shape` filled with `fill`, outlined
/// `line` (width, color) along its top and sides. `flares`: with its flared
/// corners, else just the tab (the see-through bar's fill draws the flares
/// around the slot, see [`tab_bar`]).
pub(super) fn paint_tab(window: &mut Window, tab: Bounds<Pixels>, shape: TabShape, fill: Hsla, flares: bool, line: (Pixels, Hsla)) {
    let shape = if flares { shape } else { TabShape { flare: px(0.), ..shape } };
    let mut b = PathBuilder::fill();
    tab_outline(&mut b, tab, shape);
    paint(b, fill, window);
    let (width, color) = line;
    if width > px(0.) {
        // Inside the tab, as its border is.
        let half = width / 2.;
        let inner = Bounds::from_corners(point(tab.left() + half, tab.top() + half), point(tab.right() - half, tab.bottom()));
        let mut b = PathBuilder::stroke(width);
        tab_edge(&mut b, inner, TabShape { radius: (shape.radius - half).max(px(0.)), flare: shape.flare + half });
        paint(b, color, window);
    }
}

/// The active tab's shape, as one closed sub-path: rounded at the top,
/// its bottom corners curving out into the bar.
fn tab_outline(b: &mut PathBuilder, tab: Bounds<Pixels>, shape: TabShape) {
    tab_edge(b, tab, shape);
    b.close();
}

/// [`tab_outline`] without its bottom edge: up from the left flare, over
/// the top and down to the right one.
fn tab_edge(b: &mut PathBuilder, tab: Bounds<Pixels>, shape: TabShape) {
    let (l, t, r, bt) = (tab.left(), tab.top(), tab.right(), tab.bottom());
    let (rad, f) = (shape.radius.min(tab.size.width / 2.), shape.flare);
    b.move_to(point(l - f, bt));
    if f > px(0.) {
        // Concave: around the center outside the tab, above the bar's bottom.
        quarter(b, point(l - f, bt), point(l, bt - f), point(l - f, bt - f));
    }
    b.line_to(point(l, t + rad));
    if rad > px(0.) {
        quarter(b, point(l, t + rad), point(l + rad, t), point(l + rad, t + rad));
    }
    b.line_to(point(r - rad, t));
    if rad > px(0.) {
        quarter(b, point(r - rad, t), point(r, t + rad), point(r - rad, t + rad));
    }
    b.line_to(point(r, bt - f));
    if f > px(0.) {
        quarter(b, point(r, bt - f), point(r + f, bt), point(r + f, bt - f));
    }
}

/// A flare's terminal-colored wedge beside the tab's bottom corner: the
/// square between the tab and the curve.
fn flare_wedge(tab: Bounds<Pixels>, f: Pixels, left: bool) -> Option<PathBuilder> {
    if f <= px(0.) {
        return None;
    }
    let bt = tab.bottom();
    let mut b = PathBuilder::fill();
    if left {
        let x = tab.left();
        b.move_to(point(x, bt - f));
        b.line_to(point(x, bt));
        b.line_to(point(x - f, bt));
        quarter(&mut b, point(x - f, bt), point(x, bt - f), point(x - f, bt - f));
    } else {
        let x = tab.right();
        b.move_to(point(x, bt - f));
        quarter(&mut b, point(x, bt - f), point(x + f, bt), point(x + f, bt - f));
        b.line_to(point(x, bt));
    }
    b.close();
    Some(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bounds(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    #[test]
    fn seam_opens_for_the_tab_and_its_flares_as_far_as_the_strip_shows() {
        let strip = bounds(100., 0., 500., 40.);
        assert_eq!(open_span(bounds(200., 6., 150., 34.), strip, px(8.)), (px(192.), px(358.)));
        // Scrolled partly out of the strip on the left.
        assert_eq!(open_span(bounds(95., 6., 150., 34.), strip, px(8.)), (px(100.), px(253.)));
        // Compact tabs don't flare.
        assert_eq!(open_span(bounds(200., 2., 100., 24.), strip, px(0.)), (px(200.), px(300.)));
    }

    #[test]
    fn seam_line_is_never_negative() {
        let bar = bounds(0., 0., 800., 40.);
        assert_eq!(seam_line(bar, px(10.), px(50.)), bounds(10., 39., 40., 1.));
        assert_eq!(seam_line(bar, px(50.), px(10.)).size.width, px(0.));
    }

    #[test]
    fn shapes_build() {
        let mut b = PathBuilder::fill();
        rounded_rect(&mut b, bounds(0., 0., 800., 40.), Corners { top_left: px(9.), top_right: px(9.), ..Corners::default() });
        tab_outline(&mut b, bounds(200., 6., 150., 34.), TabShape { radius: px(10.), flare: px(8.) });
        assert!(b.build().is_ok());
        assert!(flare_wedge(bounds(200., 6., 150., 34.), px(8.), true).unwrap().build().is_ok());
        assert!(flare_wedge(bounds(200., 6., 150., 34.), px(0.), true).is_none());
    }
}
