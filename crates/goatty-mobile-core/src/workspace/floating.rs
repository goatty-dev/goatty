//! Where floating panes go: over a tab's splits, as a share of its area. From
//! goatty's desktop client (`goatty-app/src/workspace/floating.rs`).

use goatty_config::PaneSettings;

use super::layout::{Direction, PaneId, Rect};

/// How far a new floating pane sits from one that's there already.
const CASCADE_STEP: f32 = 0.035;
/// A floating pane that fills the tab.
pub const MAXIMIZED: Rect = Rect { x: 0.015, y: 0.015, w: 0.97, h: 0.97 };

fn sanitize_size(v: f32, default: f32) -> f32 {
    if v.is_finite() { v.clamp(PaneSettings::MIN_FLOATING_SIZE, PaneSettings::MAX_FLOATING_SIZE) } else { default }
}

/// Center a rectangle of normalized size `(w, h)` inside `0..1`.
pub fn centered_rect(w: f32, h: f32) -> Rect {
    let w = sanitize_size(w, PaneSettings::DEFAULT_FLOATING_WIDTH);
    let h = sanitize_size(h, PaneSettings::DEFAULT_FLOATING_HEIGHT);
    Rect { x: (1.0 - w) * 0.5, y: (1.0 - h) * 0.5, w, h }
}

/// Place a new floating pane of size `(w, h)`, cascading slightly if another
/// floating pane already sits at the same origin.
pub fn cascaded_rect(w: f32, h: f32, existing: &[Rect]) -> Rect {
    let base = centered_rect(w, h);
    let mut rect = base;
    let max_x = (1.0 - rect.w).max(0.0);
    let max_y = (1.0 - rect.h).max(0.0);
    for step in 0..12 {
        let collides = existing.iter().any(|r| (r.x - rect.x).abs() < 0.02 && (r.y - rect.y).abs() < 0.02);
        if !collides {
            break;
        }
        let offset = (step + 1) as f32 * CASCADE_STEP;
        let nx = base.x + offset;
        let ny = base.y + offset;
        if nx <= max_x + 1e-4 && ny <= max_y + 1e-4 {
            rect.x = nx.min(max_x);
            rect.y = ny.min(max_y);
        } else {
            // Wrap toward top-left so cascading stays visible.
            let wrap = ((step + 1) as f32 * CASCADE_STEP) % (max_x.max(CASCADE_STEP) + CASCADE_STEP);
            rect.x = wrap.min(max_x);
            rect.y = (((step + 1) as f32 * CASCADE_STEP) % (max_y.max(CASCADE_STEP) + CASCADE_STEP)).min(max_y);
        }
    }
    rect
}

/// Repair a serialized or hand-edited floating rect so it is finite and inside `0..1`.
pub fn sanitize_rect(r: Rect) -> Rect {
    let w = sanitize_size(r.w, PaneSettings::DEFAULT_FLOATING_WIDTH);
    let h = sanitize_size(r.h, PaneSettings::DEFAULT_FLOATING_HEIGHT);
    let max_x = (1.0 - w).max(0.0);
    let max_y = (1.0 - h).max(0.0);
    let x = if r.x.is_finite() { r.x.clamp(0.0, max_x) } else { max_x * 0.5 };
    let y = if r.y.is_finite() { r.y.clamp(0.0, max_y) } else { max_y * 0.5 };
    Rect { x, y, w, h }
}

/// Nearest floating pane in direction `dir` from `from` (for `Alt+Arrow`
/// navigation among multiple floating panes).
pub fn neighbor(panes: &[(PaneId, Rect)], from: PaneId, dir: Direction) -> Option<PaneId> {
    let (_, src) = *panes.iter().find(|(id, _)| *id == from)?;
    let (sx, sy) = (src.x + src.w * 0.5, src.y + src.h * 0.5);
    panes
        .iter()
        .filter(|(id, _)| *id != from)
        .filter_map(|(id, r)| {
            let (cx, cy) = (r.x + r.w * 0.5, r.y + r.h * 0.5);
            let (dx, dy) = (cx - sx, cy - sy);
            let primary = match dir {
                Direction::Left => -dx,
                Direction::Right => dx,
                Direction::Up => -dy,
                Direction::Down => dy,
            };
            if primary <= 1e-4 {
                return None;
            }
            let secondary = match dir {
                Direction::Left | Direction::Right => dy.abs(),
                Direction::Up | Direction::Down => dx.abs(),
            };
            // Favor panes aligned along the chosen direction.
            Some((*id, primary + secondary * 2.0))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(id, _)| id)
}

/// The tiled pane just past floating pane `from`'s edge on the `dir` side
/// (probed at the middle of that edge), for `Alt+Arrow` from a floating pane
/// with no floating neighbour that way. `None` when that edge touches the
/// window's edge.
pub fn tiled_beside(from: Rect, dir: Direction, leaves: &[(PaneId, Rect)]) -> Option<PaneId> {
    const PROBE: f32 = 0.002;
    let (cx, cy) = (from.x + from.w * 0.5, from.y + from.h * 0.5);
    let (px, py) = match dir {
        Direction::Left => (from.x - PROBE, cy),
        Direction::Right => (from.x + from.w + PROBE, cy),
        Direction::Up => (cx, from.y - PROBE),
        Direction::Down => (cx, from.y + from.h + PROBE),
    };
    if !(0.0..1.0).contains(&px) || !(0.0..1.0).contains(&py) {
        return None;
    }
    leaves.iter().find(|(_, r)| px >= r.x && px < r.x + r.w && py >= r.y && py < r.y + r.h).map(|(id, _)| *id)
}

/// Grow or shrink around the middle, towards `dir`.
pub fn resize(rect: Rect, dir: Direction, step: f32) -> Rect {
    let (mut w, mut h) = (rect.w, rect.h);
    let clamp = |v: f32| v.clamp(PaneSettings::MIN_FLOATING_SIZE, 1.0);
    match dir {
        Direction::Right => w = clamp(w + step),
        Direction::Left => w = clamp(w - step),
        Direction::Down => h = clamp(h + step),
        Direction::Up => h = clamp(h - step),
    }
    sanitize_rect(Rect { x: rect.x + (rect.w - w) / 2.0, y: rect.y + (rect.h - h) / 2.0, w, h })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    #[test]
    fn centered_and_cascaded_placement() {
        let c = centered_rect(0.7, 0.6);
        assert!(close(c.x, 0.15) && close(c.y, 0.2) && close(c.w, 0.7) && close(c.h, 0.6));

        let c2 = cascaded_rect(0.7, 0.6, &[c]);
        assert!(close(c2.x, c.x + CASCADE_STEP));
        assert!(close(c2.y, c.y + CASCADE_STEP));
        assert!(c2.x + c2.w <= 1.0 + 1e-4 && c2.y + c2.h <= 1.0 + 1e-4);

        // Large pane that barely fits stays clamped inside 0..1 when cascading.
        let big = centered_rect(0.95, 0.95);
        let big2 = cascaded_rect(0.95, 0.95, &[big]);
        assert!(big2.x >= 0.0 && big2.y >= 0.0 && big2.x + big2.w <= 1.0 + 1e-4 && big2.y + big2.h <= 1.0 + 1e-4);
    }

    #[test]
    fn neighbor_picks_closest_in_direction() {
        let panes = vec![
            (1, Rect { x: 0.05, y: 0.1, w: 0.3, h: 0.3 }),
            (2, Rect { x: 0.55, y: 0.1, w: 0.3, h: 0.3 }),
            (3, Rect { x: 0.55, y: 0.55, w: 0.3, h: 0.3 }),
        ];
        assert_eq!(neighbor(&panes, 1, Direction::Right), Some(2));
        assert_eq!(neighbor(&panes, 2, Direction::Left), Some(1));
        assert_eq!(neighbor(&panes, 2, Direction::Down), Some(3));
        assert_eq!(neighbor(&panes, 3, Direction::Up), Some(2));
        assert_eq!(neighbor(&panes, 1, Direction::Left), None);
    }

    #[test]
    fn tiled_beside_finds_the_split_pane_past_an_edge() {
        let leaves = vec![(10, Rect { x: 0.0, y: 0.0, w: 0.5, h: 1.0 }), (11, Rect { x: 0.5, y: 0.0, w: 0.5, h: 1.0 })];
        let float = Rect { x: 0.2, y: 0.2, w: 0.5, h: 0.5 };
        assert_eq!(tiled_beside(float, Direction::Left, &leaves), Some(10));
        assert_eq!(tiled_beside(float, Direction::Right, &leaves), Some(11));
        // Up probes above the middle of the top edge (x = 0.45).
        assert_eq!(tiled_beside(float, Direction::Up, &leaves), Some(10));
        // A pane flush against the window edge has nothing beyond it.
        assert_eq!(tiled_beside(Rect { x: 0.0, y: 0.2, w: 0.5, h: 0.5 }, Direction::Left, &leaves), None);
        // A maximized pane still reaches the split behind its thin margin.
        assert_eq!(tiled_beside(MAXIMIZED, Direction::Right, &leaves), Some(11));
    }

    #[test]
    fn sanitize_repairs_bad_values() {
        let bad = Rect { x: f32::NAN, y: -5.0, w: 0.01, h: 5.0 };
        let s = sanitize_rect(bad);
        assert!(close(s.w, PaneSettings::MIN_FLOATING_SIZE));
        assert!(close(s.h, PaneSettings::MAX_FLOATING_SIZE));
        assert!(s.x >= 0.0 && s.x + s.w <= 1.0 + 1e-4);
        assert!(s.y >= 0.0 && s.y + s.h <= 1.0 + 1e-4);
    }
}
