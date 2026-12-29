//! Works out where a dragged terminal would land, from the pointer's position.

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left,
    Right,
    Top,
    Bottom,
}

impl Side {
    /// Whether the split is stacked rather than side by side.
    pub fn vertical(self) -> bool {
        matches!(self, Side::Top | Side::Bottom)
    }

    /// Whether the new terminal comes first (left or top).
    pub fn before(self) -> bool {
        matches!(self, Side::Left | Side::Top)
    }

    pub fn new(vertical: bool, before: bool) -> Side {
        match (vertical, before) {
            (false, true) => Side::Left,
            (false, false) => Side::Right,
            (true, true) => Side::Top,
            (true, false) => Side::Bottom,
        }
    }
}

impl Rect {
    pub fn contains(&self, x: f64, y: f64) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h
    }

    pub fn wide(&self) -> bool {
        self.w >= self.h
    }

    /// Pointer position within the rectangle, 0 to 1 each way.
    fn fraction(&self, x: f64, y: f64) -> (f64, f64) {
        ((x - self.x) / self.w.max(1.0), (y - self.y) / self.h.max(1.0))
    }

    pub fn half(&self, side: Side) -> Rect {
        let (w, h) = if side.vertical() { (self.w, self.h / 2.0) } else { (self.w / 2.0, self.h) };
        let (x, y) = match side {
            Side::Right => (self.x + w, self.y),
            Side::Bottom => (self.x, self.y + h),
            _ => (self.x, self.y),
        };
        Rect { x, y, w, h }
    }

    /// Where this rectangle ends up once `from`, which contains it, grows to `to`.
    /// That happens when the dragged terminal leaves its place and its neighbour fills it.
    pub fn stretch(&self, from: &Rect, to: &Rect) -> Rect {
        let (sx, sy) = (to.w / from.w.max(1.0), to.h / from.h.max(1.0));
        Rect {
            x: to.x + (self.x - from.x) * sx,
            y: to.y + (self.y - from.y) * sy,
            w: self.w * sx,
            h: self.h * sy,
        }
    }

    /// Whether the pointer is in the middle box, `size` of the width and height.
    pub fn middle(&self, x: f64, y: f64, size: f64) -> bool {
        let (fx, fy) = self.fraction(x, y);
        (fx - 0.5).abs() < size / 2.0 && (fy - 0.5).abs() < size / 2.0
    }

    /// The side the pointer is nearest. In a corner two sides are equally good:
    /// cut across the longer way (`wide`), which gives quarters rather than strips.
    pub fn nearest_side(&self, x: f64, y: f64, wide: bool) -> Side {
        let (fx, fy) = self.fraction(x, y);
        let horizontal = if fx < 0.5 { Side::Left } else { Side::Right };
        let vertical = if fy < 0.5 { Side::Top } else { Side::Bottom };
        let (dx, dy) = (fx.min(1.0 - fx), fy.min(1.0 - fy));
        let sideways = if dx < 0.3 && dy < 0.3 { wide } else { dx <= dy };
        if sideways { horizontal } else { vertical }
    }

    /// The outer edge the pointer is on, for docking along the whole tab.
    /// Corners don't count: there, the terminal beneath is the likelier target.
    pub fn outer_edge(&self, x: f64, y: f64) -> Option<Side> {
        const BAND: f64 = 36.0;
        let (fx, fy) = self.fraction(x, y);
        let middle = 0.25..0.75;
        if middle.contains(&fy) {
            if x - self.x < BAND {
                return Some(Side::Left);
            }
            if self.x + self.w - x < BAND {
                return Some(Side::Right);
            }
        }
        if middle.contains(&fx) {
            if y - self.y < BAND {
                return Some(Side::Top);
            }
            if self.y + self.h - y < BAND {
                return Some(Side::Bottom);
            }
        }
        None
    }

    /// Names this rectangle by the part of `area` it covers.
    pub fn describe(&self, area: &Rect, side: Side) -> &'static str {
        let (fw, fh) = (self.w / area.w.max(1.0), self.h / area.h.max(1.0));
        let (cx, cy) = area.fraction(self.x + self.w / 2.0, self.y + self.h / 2.0);
        let half = |f: f64| (0.4..=0.6).contains(&f);
        let whole = |f: f64| f > 0.95;
        match (cx < 0.5, cy < 0.5) {
            (left, _) if whole(fh) && half(fw) => if left { "Left half" } else { "Right half" },
            (_, top) if whole(fw) && half(fh) => if top { "Top half" } else { "Bottom half" },
            (true, true) if half(fw) && half(fh) => "Top left quarter",
            (false, true) if half(fw) && half(fh) => "Top right quarter",
            (true, false) if half(fw) && half(fh) => "Bottom left quarter",
            (false, false) if half(fw) && half(fh) => "Bottom right quarter",
            _ => match side {
                Side::Left => "Split left",
                Side::Right => "Split right",
                Side::Top => "Split above",
                Side::Bottom => "Split below",
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: Rect = Rect { x: 0.0, y: 40.0, w: 1000.0, h: 600.0 };

    #[test]
    fn halves_and_quarters() {
        let right = AREA.half(Side::Right);
        assert_eq!(right, Rect { x: 500.0, y: 40.0, w: 500.0, h: 600.0 });
        assert_eq!(right.describe(&AREA, Side::Right), "Right half");
        assert_eq!(AREA.half(Side::Top).describe(&AREA, Side::Top), "Top half");
        assert_eq!(right.half(Side::Bottom).describe(&AREA, Side::Bottom), "Bottom right quarter");
        assert_eq!(right.half(Side::Left).describe(&AREA, Side::Left), "Split left");
    }

    #[test]
    fn sides() {
        assert_eq!(AREA.nearest_side(200.0, 340.0, true), Side::Left);
        assert_eq!(AREA.nearest_side(500.0, 600.0, true), Side::Bottom);
        // Corner of a tall terminal: top or bottom half, which makes a quarter.
        let right = AREA.half(Side::Right);
        assert_eq!(right.nearest_side(980.0, 80.0, right.wide()), Side::Top);
        assert_eq!(AREA.nearest_side(980.0, 80.0, AREA.wide()), Side::Right);
    }

    #[test]
    fn edges() {
        assert_eq!(AREA.outer_edge(500.0, 630.0), Some(Side::Bottom));
        assert_eq!(AREA.outer_edge(5.0, 340.0), Some(Side::Left));
        assert_eq!(AREA.outer_edge(5.0, 45.0), None);
        assert_eq!(AREA.outer_edge(500.0, 340.0), None);
    }

    #[test]
    fn neighbour_fills_the_gap() {
        let (left, right) = (AREA.half(Side::Left), AREA.half(Side::Right));
        assert_eq!(right.stretch(&right, &AREA), AREA);
        let got = right.half(Side::Top).stretch(&right, &AREA);
        assert_eq!(got, AREA.half(Side::Top));
        assert_eq!(left.stretch(&AREA, &AREA), left);
    }

    #[test]
    fn side_round_trip() {
        for s in [Side::Left, Side::Right, Side::Top, Side::Bottom] {
            assert_eq!(Side::new(s.vertical(), s.before()), s);
        }
    }
}
