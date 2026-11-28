use crate::config::{Edge, Mon};

fn mon_box(m: &Mon) -> (f64, f64, f64, f64) {
    (
        m[0] as f64,
        m[1] as f64,
        f64::from(m[0]) + f64::from(m[2]) - 1.0,
        f64::from(m[1]) + f64::from(m[3]) - 1.0,
    )
}

fn inside(mons: &[Mon], x: f64, y: f64) -> Option<usize> {
    mons.iter().position(|m| {
        let (l, t, r, b) = mon_box(m);
        x >= l && x <= r && y >= t && y <= b
    })
}

fn nearest(mons: &[Mon], x: f64, y: f64) -> usize {
    let mut best = (f64::MAX, 0);
    for (i, m) in mons.iter().enumerate() {
        let (l, t, r, b) = mon_box(m);
        let (cx, cy) = (x.clamp(l, r), y.clamp(t, b));
        let d = (cx - x).powi(2) + (cy - y).powi(2);
        if d < best.0 {
            best = (d, i);
        }
    }
    best.1
}

/// The outer edge, overshoot, position along the edge, and edge length.
type EdgeHit = (Edge, f64, f64, f64);

/// Move the pointer across the monitor layout. A move beyond the layout stops at the
/// current monitor's edge and reports the hit.
pub(super) fn step(
    mons: &[Mon],
    x: f64,
    y: f64,
    nx: f64,
    ny: f64,
) -> ((f64, f64), Option<EdgeHit>) {
    if mons.is_empty() || inside(mons, nx, ny).is_some() {
        return ((nx, ny), None);
    }
    let cur = inside(mons, x, y).unwrap_or_else(|| nearest(mons, x, y));
    let m = mons[cur];
    let (l, t, r, b) = mon_box(&m);
    let over = [
        (Edge::Left, l - nx),
        (Edge::Right, nx - r),
        (Edge::Top, t - ny),
        (Edge::Bottom, ny - b),
    ];
    let (edge, amount) =
        over.iter()
            .copied()
            .fold((Edge::Left, f64::MIN), |a, o| if o.1 > a.1 { o } else { a });
    let (cx, cy) = (nx.clamp(l, r), ny.clamp(t, b));
    if amount <= 0.0 {
        return ((cx, cy), None);
    }
    let (along, len) = match edge {
        Edge::Left | Edge::Right => (cy - t, m[3] as f64),
        _ => (cx - l, m[2] as f64),
    };
    ((cx, cy), Some((edge, amount, along, len)))
}

/// Find the entry point at fraction `frac` along the given side of the monitor layout.
pub(super) fn entry(mons: &[Mon], side: Edge, frac: f64, bw: f64, bh: f64) -> (f64, f64) {
    if mons.is_empty() {
        return (bw / 2.0, bh / 2.0);
    }
    let vertical = matches!(side, Edge::Left | Edge::Right);
    let pos = frac.clamp(0.0, 1.0) * if vertical { bh - 1.0 } else { bw - 1.0 };
    let mut best: Option<(f64, Mon)> = None;
    for m in mons {
        let (l, t, r, b) = mon_box(m);
        let (lo, hi) = if vertical { (t, b) } else { (l, r) };
        let gap = if pos < lo {
            lo - pos
        } else if pos > hi {
            pos - hi
        } else {
            0.0
        };
        // Prefer monitors covering this position, then favor the one closest to the entry side.
        let side_score = match side {
            Edge::Left => l,
            Edge::Right => -r,
            Edge::Top => t,
            Edge::Bottom => -b,
        };
        let score = gap * 1e6 + side_score;
        if best.map(|(s, _)| score < s).unwrap_or(true) {
            best = Some((score, *m));
        }
    }
    let m = best.unwrap().1;
    let (l, t, r, b) = mon_box(&m);
    match side {
        Edge::Left => (l, pos.clamp(t, b)),
        Edge::Right => (r, pos.clamp(t, b)),
        Edge::Top => (pos.clamp(l, r), t),
        Edge::Bottom => (pos.clamp(l, r), b),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const TWO: [Mon; 2] = [[0, 0, 1920, 1080], [1920, 0, 1920, 1080]];

    #[test]
    fn crosses_between_monitors_without_pressing() {
        let (p, pressed) = step(&TWO, 1915.0, 500.0, 1930.0, 500.0);
        assert_eq!(p, (1930.0, 500.0));
        assert!(pressed.is_none());
    }

    #[test]
    fn outer_right_edge_is_pressed() {
        let (p, pressed) = step(&TWO, 3830.0, 500.0, 3850.0, 500.0);
        assert_eq!(p.0, 3839.0);
        let (edge, amount, _, _) = pressed.unwrap();
        assert_eq!(edge, Edge::Right);
        assert!((amount - 11.0).abs() < 1e-9);
    }

    #[test]
    fn mixed_heights_have_outer_edge_in_the_gap() {
        // A 1920×1080 laptop on the left and a taller 2560×1440 monitor on the right.
        let mons = [[0, 180, 1920, 1080], [1920, 0, 2560, 1440]];
        let (_, pressed) = step(&mons, 1000.0, 185.0, 1000.0, 150.0);
        assert_eq!(pressed.unwrap().0, Edge::Top);
        let e = entry(&mons, Edge::Left, 0.05, 4480.0, 1440.0);
        assert_eq!(e.0, 1920.0); // Only the right monitor reaches this height.
    }

    #[test]
    fn entry_from_right_lands_on_rightmost_monitor() {
        let e = entry(&TWO, Edge::Right, 0.5, 3840.0, 1080.0);
        assert_eq!(e.0, 3839.0);
    }
}
