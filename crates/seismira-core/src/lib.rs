//! Earthquake simulation core.
//!
//! This crate is fully independent of the user interface: NO dependency on
//! egui, eframe, wgpu or any other windowing / drawing library may be added.

pub mod batch;
pub mod cities;
pub mod coast;
pub mod component;
pub mod damage;
pub mod directivity;
pub mod duration;
pub mod exposure;
pub mod geo;
pub mod gmpe;
pub mod grid;
pub mod groundfailure;
pub mod hazard;
pub mod infra;
pub mod intensity;
pub mod lines;
pub mod mapfile;
pub mod mercator;
pub mod mmi;
pub mod observed;
pub mod quake;
pub mod raster;
pub mod region;
pub mod roads;
pub mod rupture;
pub mod sdof;
pub mod shaking;
pub mod sim;
pub mod site;
pub mod slab;
pub mod source;
pub mod swe;
pub mod synthetic;
pub mod tbdy;
pub mod tectonic;
pub mod traveltime;
pub mod tsunami;
pub mod vulnerability;
pub mod warning;

/// Core version (from Cargo.toml).
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_is_not_empty() {
        assert!(!VERSION.is_empty());
    }
}
