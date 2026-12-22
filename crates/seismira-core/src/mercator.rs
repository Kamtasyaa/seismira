//! Web Mercator projection (EPSG:3857, "Popular Visualisation Pseudo
//! Mercator").
//!
//! Coordinates are normalized to the unit square: x ∈ [0, 1] from west to east
//! (−180° → +180°), y ∈ [0, 1] from north to south (+85.05° → −85.05°). This is
//! the form used by tiled maps.
//!
//! Source: IOGP Geomatics Guidance Note 7-2, "Popular Visualisation Pseudo
//! Mercator" (EPSG method code 1024): the spherical Mercator formula applied
//! directly to ellipsoidal coordinates. Normalized form: OpenStreetMap Wiki,
//! "Slippy map tilenames". This projection is for DRAWING only; distances and
//! areas are computed geodesically (CLAUDE.md Section 8).

use std::f64::consts::PI;

/// Latitude limit of Web Mercator: the value that makes the map square,
/// atan(sinh(π)) in degrees.
pub const MAX_LAT: f64 = 85.051_128_779_806_59;

/// Longitude/latitude (degrees) → unit square (x, y). The latitude is clamped
/// to ±[`MAX_LAT`].
pub fn to_unit(lon: f64, lat: f64) -> (f64, f64) {
    let lat = lat.clamp(-MAX_LAT, MAX_LAT).to_radians();
    let x = (lon + 180.0) / 360.0;
    let y = 0.5 - (PI / 4.0 + lat / 2.0).tan().ln() / (2.0 * PI);
    (x, y)
}

/// Unit square (x, y) → longitude/latitude (degrees). If x is outside [0, 1]
/// the longitude wraps to [−180, 180) (horizontal repetition).
pub fn from_unit(x: f64, y: f64) -> (f64, f64) {
    let lon = (x * 360.0 - 180.0 + 180.0).rem_euclid(360.0) - 180.0;
    let lat = (PI * (1.0 - 2.0 * y)).sinh().atan().to_degrees();
    (lon, lat)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64, eps: f64) -> bool {
        (a - b).abs() < eps
    }

    #[test]
    fn limit_latitude_from_definition() {
        // MAX_LAT = atan(sinh(π)) degrees.
        assert!(close(PI.sinh().atan().to_degrees(), MAX_LAT, 1e-12));
    }

    #[test]
    fn known_points() {
        assert_eq!(to_unit(0.0, 0.0), (0.5, 0.5));
        let (x, y) = to_unit(-180.0, MAX_LAT);
        assert!(close(x, 0.0, 1e-12) && close(y, 0.0, 1e-12));
        let (x, y) = to_unit(180.0, -MAX_LAT);
        assert!(close(x, 1.0, 1e-12) && close(y, 1.0, 1e-12));
        // Clamping: the pole maps to the limit latitude.
        assert!(close(to_unit(0.0, 90.0).1, 0.0, 1e-12));
    }

    #[test]
    fn quarter_points() {
        // y = 0.25 ⇔ ln(tan(π/4 + φ/2)) = π/2 ⇔ φ = atan(sinh(π/2)) ≈ 66.513°.
        let lat = (PI / 2.0).sinh().atan().to_degrees();
        let (x, y) = to_unit(90.0, lat);
        assert!(close(x, 0.75, 1e-12) && close(y, 0.25, 1e-12));
        let (_, y) = to_unit(0.0, -lat);
        assert!(close(y, 0.75, 1e-12));
    }

    #[test]
    fn round_trip() {
        for &(lon, lat) in &[
            (28.97, 41.01),
            (-122.4, 37.8),
            (139.7, 35.7),
            (-70.6, -33.4),
        ] {
            let (x, y) = to_unit(lon, lat);
            let (lon2, lat2) = from_unit(x, y);
            assert!(close(lon, lon2, 1e-9) && close(lat, lat2, 1e-9));
        }
        // Horizontal repetition: x + 1 is the same longitude.
        let (x, y) = to_unit(170.0, 10.0);
        assert!(close(from_unit(x + 1.0, y).0, 170.0, 1e-9));
    }
}
