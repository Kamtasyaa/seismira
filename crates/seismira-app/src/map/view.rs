//! Map view: centre, scale, panning, zooming, horizontal repetition.
//!
//! World coordinates are the Web Mercator unit square
//! (`seismira_core::mercator`): x ∈ [0, 1) is one turn, y ∈ [0, 1] from north
//! to south. The screen unit is the egui "point". `scale` is the width of one
//! world in points.

use eframe::egui::{Pos2, Rect, Vec2, pos2};

/// Closest view: tile zoom ~2^13. Natural Earth 1:10m has no more detail beyond
/// this; the f32 vertex precision is also about 0.1 points here.
pub const MAX_SCALE: f64 = 256.0 * 8192.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MapView {
    /// View centre (world units). x is always wrapped to [0, 1).
    pub center: [f64; 2],
    /// World width (points).
    pub scale: f64,
}

impl MapView {
    pub fn new(center: [f64; 2], scale: f64) -> Self {
        Self { center, scale }
    }

    /// World coordinate → screen (no copy of the world is chosen; x as is).
    pub fn world_to_screen(&self, rect: Rect, w: [f64; 2]) -> Pos2 {
        let c = rect.center();
        pos2(
            c.x + ((w[0] - self.center[0]) * self.scale) as f32,
            c.y + ((w[1] - self.center[1]) * self.scale) as f32,
        )
    }

    /// Screen → world coordinate. x is not wrapped (it keeps which copy of the
    /// horizontal repetition it is in); `mercator::from_unit` wraps for the
    /// longitude.
    pub fn screen_to_world(&self, rect: Rect, p: Pos2) -> [f64; 2] {
        let c = rect.center();
        [
            self.center[0] + f64::from(p.x - c.x) / self.scale,
            self.center[1] + f64::from(p.y - c.y) / self.scale,
        ]
    }

    pub fn pan(&mut self, rect: Rect, delta: Vec2) {
        self.center[0] -= f64::from(delta.x) / self.scale;
        self.center[1] -= f64::from(delta.y) / self.scale;
        self.normalize(rect);
    }

    /// Zooms so that the screen point `p` stays in place.
    pub fn zoom_at(&mut self, rect: Rect, p: Pos2, factor: f64) {
        let anchor = self.screen_to_world(rect, p);
        self.scale *= factor;
        self.normalize(rect);
        let c = rect.center();
        self.center[0] = anchor[0] - f64::from(p.x - c.x) / self.scale;
        self.center[1] = anchor[1] - f64::from(p.y - c.y) / self.scale;
        self.normalize(rect);
    }

    /// Brings scale and centre into the valid range: the world fills at least
    /// the view height, nothing beyond the poles is shown, x wraps.
    pub fn normalize(&mut self, rect: Rect) {
        let min_scale = f64::from(rect.height().max(1.0));
        self.scale = self.scale.clamp(min_scale, MAX_SCALE.max(min_scale));
        self.center[0] = self.center[0].rem_euclid(1.0);
        let half_h = f64::from(rect.height()) / 2.0 / self.scale;
        self.center[1] = if half_h >= 0.5 {
            0.5
        } else {
            self.center[1].clamp(half_h, 1.0 - half_h)
        };
    }

    /// Visible copies of the world: (first copy, number of copies). Copy k is
    /// the range x ∈ [k, k+1).
    pub fn copies(&self, rect: Rect) -> (i32, u32) {
        let half_w = f64::from(rect.width()) / 2.0 / self.scale;
        let first = (self.center[0] - half_w).floor() as i32;
        let last = (self.center[0] + half_w).floor() as i32;
        (first, (last - first + 1) as u32)
    }
}

/// Smooth movement from one view to another (buttons, keys, "go to"): starts
/// and ends softly; a distant target is reached by zooming out on the way, so
/// that the direction can be followed.
#[derive(Clone, Copy, Debug)]
pub struct Flight {
    from: MapView,
    /// Target; its x is not wrapped (the short way around the world).
    pub to: MapView,
    /// Distance in view widths.
    screens: f64,
    /// Elapsed and total time (s).
    t: f64,
    duration: f64,
}

/// Distance (view widths) from which a flight zooms out.
const FAR_SCREENS: f64 = 1.5;

impl Flight {
    pub fn new(from: MapView, mut to: MapView, width: f32) -> Self {
        let d = to.center[0] - from.center[0];
        to.center[0] = from.center[0] + d - d.round();
        let dist = (to.center[0] - from.center[0]).hypot(to.center[1] - from.center[1]);
        let screens = dist * from.scale.min(to.scale) / f64::from(width.max(1.0));
        Self {
            from,
            to,
            screens,
            t: 0.0,
            duration: 0.25 + 0.2 * (1.0 + 4.0 * screens).ln().min(3.5),
        }
    }

    /// Advances by `dt` (s) and gives the view; `None`: arrived.
    pub fn advance(&mut self, dt: f64) -> Option<MapView> {
        self.t += dt;
        (self.t < self.duration).then(|| self.at(self.t / self.duration))
    }

    fn at(&self, k: f64) -> MapView {
        let e = k * k * (3.0 - 2.0 * k);
        let (a, b) = (&self.from, &self.to);
        let ratio = b.scale / a.scale;
        // Zooming about a fixed point: the centre moves with 1/scale.
        let c = if (ratio - 1.0).abs() < 1e-9 {
            e
        } else {
            (1.0 - ratio.powf(-e)) / (1.0 - 1.0 / ratio)
        };
        let out = (self.screens / FAR_SCREENS).max(1.0).ln();
        MapView {
            center: std::array::from_fn(|i| a.center[i] + (b.center[i] - a.center[i]) * c),
            scale: a.scale * ratio.powf(e) * (-out * (std::f64::consts::PI * e).sin()).exp(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flight_ends_and_takes_the_short_way() {
        let a = MapView::new([0.95, 0.4], 2000.0);
        let b = MapView::new([0.05, 0.45], 8000.0);
        let mut f = Flight::new(a, b, 800.0);
        assert!((f.to.center[0] - 1.05).abs() < 1e-12);
        let (s, e) = (f.at(0.0), f.at(1.0));
        assert!((s.scale - a.scale).abs() < 1e-6 && (e.scale - b.scale).abs() < 1e-6);
        assert!((e.center[0] - 1.05).abs() < 1e-12 && (e.center[1] - 0.45).abs() < 1e-12);
        assert!(f.duration < 1.0);
        let mut n = 0;
        while f.advance(1.0 / 60.0).is_some() {
            n += 1;
        }
        assert!(n < 60);
    }

    /// While zooming with the buttons the map does not drift: the point under
    /// a fixed position stays there at every moment.
    #[test]
    fn flight_keeps_the_zoom_anchor() {
        let (r, p) = (rect(), pos2(700.0, 200.0));
        let a = MapView::new([0.6, 0.35], 3000.0);
        let mut b = a;
        b.zoom_at(r, p, 2.0);
        let f = Flight::new(a, b, r.width());
        let w = a.screen_to_world(r, p);
        for k in [0.2, 0.5, 0.8] {
            assert!((f.at(k).world_to_screen(r, w) - p).length() < 0.05);
        }
    }

    #[test]
    fn distant_flight_zooms_out() {
        let f = Flight::new(
            MapView::new([0.1, 0.4], 20_000.0),
            MapView::new([0.4, 0.4], 20_000.0),
            800.0,
        );
        assert!(f.at(0.5).scale < 5000.0);
        let near = Flight::new(
            MapView::new([0.1, 0.4], 20_000.0),
            MapView::new([0.11, 0.4], 20_000.0),
            800.0,
        );
        assert!((near.at(0.5).scale - 20_000.0).abs() < 1e-6);
    }

    fn rect() -> Rect {
        Rect::from_min_size(pos2(100.0, 50.0), Vec2::new(800.0, 600.0))
    }

    #[test]
    fn screen_world_round_trip() {
        let v = MapView::new([0.3, 0.4], 5000.0);
        let r = rect();
        assert_eq!(v.world_to_screen(r, [0.3, 0.4]), r.center());
        let w = v.screen_to_world(r, pos2(123.0, 456.0));
        let p = v.world_to_screen(r, w);
        assert!((p - pos2(123.0, 456.0)).length() < 1e-3);
    }

    #[test]
    fn point_under_cursor_stays_fixed() {
        let r = rect();
        let mut v = MapView::new([0.6, 0.35], 3000.0);
        let p = pos2(700.0, 200.0);
        let before = v.screen_to_world(r, p);
        v.zoom_at(r, p, 2.5);
        let after = v.screen_to_world(r, p);
        assert!((before[0] - after[0]).abs() < 1e-9);
        assert!((before[1] - after[1]).abs() < 1e-9);
        assert_eq!(v.scale, 7500.0);
    }

    #[test]
    fn limits_check() {
        let r = rect();
        let mut v = MapView::new([1.25, -3.0], 10.0);
        v.normalize(r);
        assert_eq!(v.scale, 600.0); // the world is at least as large as the view height
        assert_eq!(v.center, [0.25, 0.5]);
        v.scale = 1e12;
        v.normalize(r);
        assert_eq!(v.scale, MAX_SCALE);
        // Cannot pan beyond the pole.
        v.scale = 1200.0;
        v.center[1] = 0.0;
        v.normalize(r);
        assert_eq!(v.center[1], 0.25); // half height = 300/1200
    }

    #[test]
    fn horizontal_repetition_copies() {
        let r = rect(); // width 800
        // World 400 points: centre 0.5 → visible x ∈ [-0.5, 1.5] → copies -1,
        // 0, 1.
        let v = MapView::new([0.5, 0.5], 400.0);
        assert_eq!(v.copies(r), (-1, 3));
        // A single copy in a close view; two copies near the 180° meridian.
        assert_eq!(MapView::new([0.5, 0.5], 1e5).copies(r), (0, 1));
        assert_eq!(MapView::new([0.999, 0.5], 1e5).copies(r), (0, 2));
        assert_eq!(MapView::new([0.001, 0.5], 1e5).copies(r), (-1, 2));
    }
}
