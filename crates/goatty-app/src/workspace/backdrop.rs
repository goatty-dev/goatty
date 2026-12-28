//! What's painted behind the tabs: the bar's fill with the active tab in
//! it and the lines along its bottom ([`tab_bar`]), and the sidebar layout's
//! fill around the panes card ([`around_card`]).
//!
//! **The tab bar is one drawing**, from where things are this frame. The
//! active tab's highlight, its line (outline and flared corners), the seam
//! to the panes and the host groups' lines meet and move against each other
//! while the highlight glides (`tab_motion`), so the lines have to open and
//! close around it on every frame. No tab draws a part of them itself.
//!
//! **Fills meet under a line.** The bar can be see-through
//! (`terminal.translucent_chrome` with `terminal.opacity` below 1, #415).
//! Then a fill over another shows darker (and blurs less), so every spot
//! gets exactly one: the bar's is a path with a hole in the tab's shape.
//! Along a curve both only partly cover the pixels they share, and what they
//! leave open together shows the desktop: a light, dotted line. So they
//! don't meet at the line's edge but along its middle, where the opaque line
//! covers those pixels. For the same reason the lines are opaque and nothing
//! is drawn at the tab's edge by a second element.
//!
//! **Pixels.** GPUI rounds quads to device pixels, but not paths. What
//! stands still is rounded here ([`snap_edges`], [`stroke`]), so straight
//! edges are sharp and paths and quads agree at any scale. The gliding
//! highlight isn't: it would stutter.

use std::cell::Cell;
use std::rc::Rc;

use gpui::{Bounds, ContentMask, Corners, Hsla, IntoElement, PathBuilder, Pixels, Point, Styled, Window, canvas, fill, point, px};

/// Bézier handle length for a quarter circle of radius 1.
const KAPPA: f32 = 0.552_284_7;

/// The active tab's shape.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct TabShape {
    /// Its top corners.
    pub radius: Pixels,
    /// Its bottom corners curve out into the bar this far (0: square).
    pub flare: Pixels,
}

/// The active tab's highlight this frame.
#[derive(Clone, Copy, Debug)]
pub(super) struct Highlight {
    pub tab: Bounds<Pixels>,
    /// The part of the window the tab strip shows (the strip scrolls).
    pub strip: Bounds<Pixels>,
}

/// A host group's line along the bottom of the bar.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct GroupLine {
    pub from: Pixels,
    pub to: Pixels,
    pub color: Hsla,
}

/// How the tab bar looks, wherever its tabs are.
#[derive(Clone, Copy, Debug)]
pub(super) struct TabBarLook {
    pub shape: TabShape,
    /// The radii of the bar's top corners.
    pub top: (Pixels, Pixels),
    pub bar: Hsla,
    /// The active tab's fill: the terminal's background, which it opens to.
    pub terminal: Hsla,
    /// `bar` and `terminal` are see-through.
    pub translucent: bool,
    /// The seam between the bar and the panes (1 px, opaque).
    pub seam: Hsla,
    /// The active tab's line (width, opaque color).
    pub line: (f32, Hsla),
    /// How wide the group lines are.
    pub group_line: f32,
}

/// The tab bar's fill and lines (first in the bar). `place` says where the
/// strip, the highlight and the groups' lines are; it's called while
/// painting, once everything was prepainted.
pub(super) fn tab_bar(
    look: TabBarLook,
    place: impl FnOnce() -> (Bounds<Pixels>, Option<Highlight>, Vec<GroupLine>) + 'static,
) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let (strip, highlight, groups) = place();
            paint_bar(window, bounds, look, strip, highlight, &groups);
        },
    )
    .absolute()
    .inset_0()
}

/// See [`tab_bar`]. `strip`: what shows the groups' lines.
pub(super) fn paint_bar(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    look: TabBarLook,
    strip: Bounds<Pixels>,
    highlight: Option<Highlight>,
    groups: &[GroupLine],
) {
    let scale = window.scale_factor();
    let bounds = snap_edges(bounds, window);
    let strip = snap_edges(strip, window);
    let highlight = highlight
        .map(|h| Highlight { strip: snap_edges(h.strip, window), ..h })
        .filter(|h| h.tab.intersects(&bounds) && h.strip.intersects(&h.tab));
    let seam = stroke(1.0, scale);
    let group_line = stroke(look.group_line, scale);
    // At rest the line is whole pixels wide; it isn't on its way from one
    // width to another.
    let line = if look.line.0.fract() == 0.0 { stroke(look.line.0, scale) } else { px(look.line.0) };
    let bottom = bounds.bottom();
    let along = |from: Pixels, to: Pixels, w: Pixels| Bounds::from_corners(point(from, bottom - w), point(to.max(from), bottom));
    let shape = highlight.map(|h| {
        // Each foot of the line is as thick as what it runs into.
        let foot = |x: Pixels| {
            let in_group = groups.iter().any(|g| g.from < x && x < g.to);
            if in_group { group_line } else { seam }
        };
        let flare = look.shape.flare;
        TabLine {
            tab: Bounds::from_corners(h.tab.origin, point(h.tab.right(), bottom)),
            shape: look.shape,
            width: line,
            feet: (foot(h.tab.left() - flare).min(line), foot(h.tab.right() + flare).min(line)),
        }
    });
    let masked = |window: &mut Window, mask: Bounds<Pixels>, f: &mut dyn FnMut(&mut Window)| {
        if mask.size.width > px(0.) && mask.size.height > px(0.) {
            window.with_content_mask(Some(ContentMask { bounds: mask }), |window| f(window));
        }
    };

    masked(window, bounds, &mut |window| {
        let corners = Corners { top_left: look.top.0, top_right: look.top.1, ..Corners::default() };
        match (highlight, shape) {
            (Some(h), Some(shape)) if look.translucent => {
                // The strip clips the tab: beside it the bar has no hole.
                let inside = Bounds::from_corners(point(h.strip.left(), bounds.top()), point(h.strip.right(), bottom));
                masked(window, inside, &mut |window| {
                    let mut b = PathBuilder::fill();
                    rounded_rect(&mut b, bounds, corners);
                    shape.fill(&mut b);
                    paint(b, look.bar, window);
                });
                for outside in [
                    Bounds::from_corners(bounds.origin, inside.bottom_left()),
                    Bounds::from_corners(inside.top_right(), bounds.bottom_right()),
                ] {
                    masked(window, outside, &mut |window| window.paint_quad(fill(bounds, look.bar).corner_radii(corners)));
                }
            }
            _ => window.paint_quad(fill(bounds, look.bar).corner_radii(corners)),
        }

        // Beside the active tab, reaching a pixel under its line's feet: a
        // gliding tab is between pixels.
        let gap = highlight.map(|h| {
            let (from, to) = open_span(h.tab, h.strip, look.shape.flare);
            let under = px(1.0 / scale);
            (from + under, (to - under).max(from + under))
        });
        for (from, to) in beside(bounds.left(), bounds.right(), gap) {
            window.paint_quad(fill(along(from, to, seam), look.seam));
        }
        masked(window, strip, &mut |window| {
            for g in groups {
                let round = (group_line / 2.).min(look.shape.radius);
                for (from, to) in beside(g.from, g.to, gap) {
                    // Round where the group starts and ends, not where it
                    // runs into the active tab.
                    let left = if from == g.from { round } else { px(0.) };
                    let right = if to == g.to { round } else { px(0.) };
                    let corners = Corners { top_left: left, bottom_left: left, top_right: right, bottom_right: right };
                    window.paint_quad(fill(along(from, to, group_line), g.color).corner_radii(corners));
                }
            }
        });

        if let (Some(h), Some(shape)) = (highlight, shape) {
            masked(window, h.strip, &mut |window| {
                let mut b = PathBuilder::fill();
                shape.fill(&mut b);
                paint(b, look.terminal, window);
                let mut b = PathBuilder::fill();
                shape.line(&mut b);
                paint(b, look.line.1, window);
            });
        }
    });
}

/// The stretches of `from..to` beside `gap`.
fn beside(from: Pixels, to: Pixels, gap: Option<(Pixels, Pixels)>) -> impl Iterator<Item = (Pixels, Pixels)> {
    let (a, b) = match gap {
        Some((l, r)) => ((from, to.min(l)), (from.max(r), to)),
        None => ((from, to), (to, to)),
    };
    [a, b].into_iter().filter(|(from, to)| from < to)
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

/// `b` with its edges on device pixels, where GPUI rounds a quad's to.
pub(super) fn snap_edges(b: Bounds<Pixels>, window: &Window) -> Bounds<Pixels> {
    Bounds::from_corners(window.pixel_snap_point(b.origin), window.pixel_snap_point(b.bottom_right()))
}

/// A line `width` wide in whole device pixels, at least one.
fn stroke(width: f32, scale: f32) -> Pixels {
    px((width * scale).round().max(1.0) / scale)
}

/// Where the lines open for the active tab: its width plus its flares, as
/// far as the strip shows it.
fn open_span(tab: Bounds<Pixels>, strip: Bounds<Pixels>, flare: Pixels) -> (Pixels, Pixels) {
    let from = (tab.left() - flare).max(strip.left());
    let to = (tab.right() + flare).min(strip.right());
    (from, to.max(from))
}

/// A rectangle with rounded corners, as one closed sub-path.
fn rounded_rect(b: &mut PathBuilder, r: Bounds<Pixels>, c: Corners<Pixels>) {
    let (l, t, rt, bt) = (r.left(), r.top(), r.right(), r.bottom());
    b.move_to(point(l, t + c.top_left));
    if c.top_left > px(0.) {
        round_off(b, point(l, t + c.top_left), point(l + c.top_left, t), point(l, t));
    }
    b.line_to(point(rt - c.top_right, t));
    if c.top_right > px(0.) {
        round_off(b, point(rt - c.top_right, t), point(rt, t + c.top_right), point(rt, t));
    }
    b.line_to(point(rt, bt - c.bottom_right));
    if c.bottom_right > px(0.) {
        round_off(b, point(rt, bt - c.bottom_right), point(rt - c.bottom_right, bt), point(rt, bt));
    }
    b.line_to(point(l + c.bottom_left, bt));
    if c.bottom_left > px(0.) {
        round_off(b, point(l + c.bottom_left, bt), point(l, bt - c.bottom_left), point(l, bt));
    }
    b.close();
}

/// A quarter of an ellipse from `from` to `to`, rounding off `corner`.
fn round_off(b: &mut PathBuilder, from: Point<Pixels>, to: Point<Pixels>, corner: Point<Pixels>) {
    // Each handle leaves its end along the tangent, towards the corner.
    let handle = |end: Point<Pixels>| point(end.x + (corner.x - end.x) * KAPPA, end.y + (corner.y - end.y) * KAPPA);
    b.cubic_bezier_to(to, handle(from), handle(to));
}

/// The active tab's line: up from the left foot, over the tab and down to
/// the right foot, inside the tab's bounds.
#[derive(Clone, Copy, Debug)]
struct TabLine {
    tab: Bounds<Pixels>,
    shape: TabShape,
    width: Pixels,
    /// How thick the line is at its feet (left, right), where the seam or a
    /// group's line goes on.
    feet: (Pixels, Pixels),
}

/// A piece of a contour, to `to`: straight, or rounding off a corner.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Piece {
    to: Point<Pixels>,
    corner: Option<Point<Pixels>>,
}

impl TabLine {
    /// The contour `depth` of the way through the line (0: its outer edge,
    /// 1: its inner one), left to right: where it starts, and its pieces.
    fn contour(&self, depth: f32) -> (Point<Pixels>, Vec<Piece>) {
        let Self { tab, shape, width, feet } = *self;
        let (l, t) = (tab.left() + width * depth, tab.top() + width * depth);
        let r = (tab.right() - width * depth).max(l);
        let bottom = tab.bottom();
        let flare = shape.flare.max(px(0.)).min(tab.size.height / 2.);
        let radius = (shape.radius.min(tab.size.width / 2.).min(tab.size.height / 2. - width) - width * depth).max(px(0.));
        let straight = |x, y| Piece { to: point(x, y), corner: None };
        let round = |x, y, cx, cy| Piece { to: point(x, y), corner: Some(point(cx, cy)) };
        let mut pieces = Vec::with_capacity(7);
        // The flares' curves share a center, so the line keeps its width
        // along them (thinning to its feet).
        let foot = |w: Pixels| bottom - w * (1.0 - depth);
        let start = if flare > px(0.) {
            pieces.push(round(l, bottom - feet.0 - flare, l, foot(feet.0)));
            point(tab.left() - flare, foot(feet.0))
        } else {
            point(l, bottom)
        };
        pieces.push(straight(l, t + radius));
        pieces.push(round(l + radius, t, l, t));
        pieces.push(straight(r - radius, t));
        pieces.push(round(r, t + radius, r, t));
        if flare > px(0.) {
            pieces.push(straight(r, bottom - feet.1 - flare));
            pieces.push(round(tab.right() + flare, foot(feet.1), r, foot(feet.1)));
        } else {
            pieces.push(straight(r, bottom));
        }
        (start, pieces)
    }

    /// The tab's inside, up to the middle of the line, as one closed
    /// sub-path.
    fn fill(&self, b: &mut PathBuilder) {
        let (start, pieces) = self.contour(0.5);
        let end = pieces.last().map_or(start, |p| p.to);
        b.move_to(point(start.x, self.tab.bottom()));
        b.line_to(start);
        draw(b, start, &pieces);
        b.line_to(point(end.x, self.tab.bottom()));
        b.close();
    }

    /// The line itself, as one closed sub-path.
    fn line(&self, b: &mut PathBuilder) {
        let (start, outer) = self.contour(0.0);
        b.move_to(start);
        draw(b, start, &outer);
        let (start, inner) = self.contour(1.0);
        let (start, inner) = reversed(start, &inner);
        b.line_to(start);
        draw(b, start, &inner);
        b.close();
    }
}

fn draw(b: &mut PathBuilder, start: Point<Pixels>, pieces: &[Piece]) {
    let mut from = start;
    for p in pieces {
        match p.corner {
            Some(corner) if from != p.to => round_off(b, from, p.to, corner),
            _ => b.line_to(p.to),
        }
        from = p.to;
    }
}

/// The same contour from its other end.
fn reversed(start: Point<Pixels>, pieces: &[Piece]) -> (Point<Pixels>, Vec<Piece>) {
    let froms = std::iter::once(start).chain(pieces.iter().map(|p| p.to));
    let mut back: Vec<Piece> = froms.zip(pieces).map(|(from, p)| Piece { to: from, corner: p.corner }).collect();
    back.reverse();
    (pieces.last().map_or(start, |p| p.to), back)
}

#[cfg(test)]
mod tests {
    use gpui::size;

    use super::*;

    fn bounds(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    fn tab_line(width: f32, feet: (f32, f32), flare: f32) -> TabLine {
        TabLine {
            tab: bounds(200., 6., 150., 34.),
            shape: TabShape { radius: px(10.), flare: px(flare) },
            width: px(width),
            feet: (px(feet.0), px(feet.1)),
        }
    }

    #[test]
    fn lines_open_for_the_tab_and_its_flares_as_far_as_the_strip_shows() {
        let strip = bounds(100., 0., 500., 40.);
        assert_eq!(open_span(bounds(200., 6., 150., 34.), strip, px(8.)), (px(192.), px(358.)));
        // Scrolled partly out of the strip on the left.
        assert_eq!(open_span(bounds(95., 6., 150., 34.), strip, px(8.)), (px(100.), px(253.)));
        // Compact tabs don't flare.
        assert_eq!(open_span(bounds(200., 2., 100., 24.), strip, px(0.)), (px(200.), px(300.)));
    }

    #[test]
    fn a_line_goes_on_beside_the_gap() {
        let pieces = |from: f32, to: f32, gap: Option<(f32, f32)>| {
            beside(px(from), px(to), gap.map(|(l, r)| (px(l), px(r)))).map(|(a, b)| (f32::from(a), f32::from(b))).collect::<Vec<_>>()
        };
        assert_eq!(pieces(0., 100., None), [(0., 100.)]);
        assert_eq!(pieces(0., 100., Some((40., 60.))), [(0., 40.), (60., 100.)]);
        assert_eq!(pieces(0., 100., Some((90., 160.))), [(0., 90.)], "the tab reaches past its end");
        assert_eq!(pieces(50., 100., Some((0., 40.))), [(50., 100.)], "the tab is before it");
        assert_eq!(pieces(50., 100., Some((40., 160.))), []);
    }

    #[test]
    fn the_line_runs_from_foot_to_foot() {
        // In a host group on the left, at the seam on the right.
        let line = tab_line(2., (2., 1.), 8.);
        let ends = |depth| {
            let (start, pieces) = line.contour(depth);
            (start, pieces.last().unwrap().to)
        };
        assert_eq!(ends(0.), (point(px(192.), px(38.)), point(px(358.), px(39.))), "as thick as what goes on there");
        assert_eq!(ends(1.), (point(px(192.), px(40.)), point(px(358.), px(40.))), "both on the bar's bottom edge");
        // Its sides are inside the tab, and the inner edge a line's width in.
        assert_eq!(line.contour(0.).1[0].to, point(px(200.), px(30.)));
        assert_eq!(line.contour(1.).1[0].to, point(px(202.), px(30.)));
        // Without flares it goes straight down.
        assert_eq!(tab_line(1., (1., 1.), 0.).contour(1.).0, point(px(201.), px(40.)));
    }

    #[test]
    fn a_contour_reads_the_same_backwards() {
        let (start, pieces) = tab_line(2., (2., 1.), 8.).contour(1.);
        let (end, back) = reversed(start, &pieces);
        assert_eq!(end, pieces.last().unwrap().to);
        assert_eq!(back[0].corner, pieces.last().unwrap().corner);
        assert_eq!(reversed(end, &back), (start, pieces));
    }

    #[test]
    fn strokes_are_whole_device_pixels() {
        assert_eq!(stroke(1.0, 1.0), px(1.0));
        assert_eq!(stroke(1.0, 1.25), px(0.8), "1 device pixel");
        assert_eq!(stroke(2.0, 1.5), px(2.0), "3 device pixels");
        assert_eq!(stroke(1.0, 0.4), px(2.5), "never none");
    }

    #[test]
    fn shapes_build() {
        let mut b = PathBuilder::fill();
        rounded_rect(&mut b, bounds(0., 0., 800., 40.), Corners { top_left: px(9.), top_right: px(9.), ..Corners::default() });
        tab_line(1., (1., 1.), 8.).fill(&mut b);
        assert!(b.build().is_ok());
        for (flare, width) in [(0., 1.), (8., 2.), (8., 1.4)] {
            let mut b = PathBuilder::fill();
            tab_line(width, (1., 1.), flare).line(&mut b);
            assert!(b.build().is_ok());
        }
    }
}

/// Renders the bar headless and looks at its pixels:
/// `cargo test -p goatty-app --features ui-snapshots tab_bar_pixels -- --ignored`
/// (also written to `target/ui-gallery/tab-bar.png`).
#[cfg(all(test, feature = "ui-snapshots", target_os = "linux"))]
mod snapshots {
    use std::path::PathBuf;
    use std::sync::Arc;

    use gpui::{AppContext, Context, HeadlessAppContext, ParentElement, Render, div, hsla, size};

    use super::*;

    const BAR: (f32, f32) = (400., 40.);
    /// Left edges of the highlight: at rest, and between pixels on its way.
    const AT: [f32; 5] = [120., 120.25, 120.5, 97.7, 210.4];
    /// The line's width and flares: a plain tab, one in a host group, on its
    /// way between the two, square corners.
    const LINES: [(f32, f32); 4] = [(1., 8.), (2., 8.), (1.4, 8.), (1., 0.)];

    /// See-through bars over a white desktop, one per case. The lines are
    /// the color the fills show there, so a bar drawn right is one color:
    /// a gap between the fills is lighter, a spot filled twice darker.
    struct Bars;

    impl Render for Bars {
        fn render(&mut self, _: &mut Window, _: &mut Context<'_, Self>) -> impl IntoElement {
            let fill = hsla(0., 0., 0.1, 0.8);
            let line = hsla(0., 0., 0.8 * 0.1 + 0.2, 1.);
            let cases = LINES.into_iter().flat_map(|l| AT.into_iter().map(move |x| (l, x)));
            div().size_full().bg(gpui::white()).flex().flex_col().children(cases.map(|((width, flare), x)| {
                let look = TabBarLook {
                    shape: TabShape { radius: px(if flare > 0. { 10. } else { 0. }), flare: px(flare) },
                    top: (px(0.), px(0.)),
                    bar: fill,
                    terminal: fill,
                    translucent: true,
                    seam: line,
                    line: (width, line),
                    group_line: 2.,
                };
                let bar = canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        let tab = Bounds::new(bounds.origin + point(px(x), px(6.)), size(px(150.), px(34.)));
                        let group = GroupLine { from: px(20.), to: px(180.), color: line };
                        let groups = if width > 1. { vec![group] } else { vec![] };
                        paint_bar(window, bounds, look, bounds, Some(Highlight { tab, strip: bounds }), &groups);
                    },
                );
                bar.w(px(BAR.0)).h(px(BAR.1))
            }))
        }
    }

    /// Every spot is covered once: where the bar's fill, the tab's and the
    /// line meet, nothing of the desktop shows between them.
    #[test]
    #[ignore = "renders a PNG; run with --features ui-snapshots -- --ignored"]
    fn tab_bar_pixels() {
        let text = Arc::new(gpui_wgpu::CosmicTextSystem::new("Inter"));
        let mut cx = HeadlessAppContext::with_platform(text, Arc::new(crate::ui::icons::Assets), gpui_platform::current_headless_renderer);
        let cases = LINES.len() * AT.len();
        let w = cx.open_window(size(px(BAR.0), px(BAR.1 * cases as f32)), |_, cx| cx.new(|_| Bars)).unwrap();
        cx.run_until_parked();
        cx.update_window(w.into(), |_, window, cx| window.draw(cx).clear(cx)).unwrap();
        let img = cx.capture_screenshot(w.into()).unwrap();
        let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/ui-gallery");
        std::fs::create_dir_all(&out).unwrap();
        img.save(out.join("tab-bar.png")).unwrap();

        let plain = img.get_pixel(5, 5).0[0];
        assert!(plain > 40 && plain < 100, "the bars are see-through ({plain})");
        // A curve's edge may be off by a trace.
        let off = |v: u8| v.abs_diff(plain);
        let (x, y, worst) = img.enumerate_pixels().max_by_key(|(_, _, p)| off(p.0[0])).unwrap();
        assert!(off(worst.0[0]) <= 12, "{worst:?} at {x}, {y}, beside {plain}");
        eprintln!("furthest off: {worst:?} beside {plain}");
    }
}
