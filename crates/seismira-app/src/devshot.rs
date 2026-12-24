//! Development tool: screenshot of the actual window (including the GPU
//! drawing).
//!
//! ```text
//! SEISMIRA_SCREENSHOT=/tmp/a.png SEISMIRA_VIEW=lon,lat,scale \
//!     cargo run -p seismira-app --features screenshot
//! ```
//! The image is saved a few frames after the map is ready and the application
//! closes. Compiled only with the `screenshot` feature.
//!
//! `SEISMIRA_RECORD=<folder>,<from s>,<to s>,<step s>` saves a sequence of
//! images (`0000.png`, …) while the simulation clock advances by the step at
//! each image (for the README animation; joined with ffmpeg).

use eframe::egui;
use std::sync::atomic::{AtomicU32, Ordering};

static FRAMES_READY: AtomicU32 = AtomicU32::new(0);

pub fn tick(ctx: &egui::Context, map_ready: bool) {
    let Some(path) = std::env::var_os("SEISMIRA_SCREENSHOT") else {
        return;
    };
    if !map_ready {
        ctx.request_repaint();
        return;
    }
    // Wait a few frames: the fonts and the fine map must load.
    let n = FRAMES_READY.fetch_add(1, Ordering::Relaxed);
    if n < 30 {
        ctx.request_repaint_after(std::time::Duration::from_millis(30));
        return;
    }
    if n == 30 {
        let ctx2 = ctx.clone();
        ctx.request_screenshot(move |img| {
            let [w, h] = img.size;
            let buf = image::RgbaImage::from_raw(w as u32, h as u32, img.as_raw().to_vec())
                .expect("görüntü boyutu");
            match buf.save(&path) {
                Ok(()) => log::info!("ekran görüntüsü: {}", path.to_string_lossy()),
                Err(e) => log::error!("ekran görüntüsü kaydedilemedi: {e}"),
            }
            ctx2.send_viewport_cmd(egui::ViewportCommand::Close);
            ctx2.request_repaint();
        });
    }
}

/// Whether a picture or a sequence is being taken: the real mouse pointer over
/// the window is then ignored (no cards or highlights in the picture).
pub fn active() -> bool {
    ["SEISMIRA_SCREENSHOT", "SEISMIRA_RECORD"]
        .iter()
        .any(|k| std::env::var_os(k).is_some())
}

/// Image of the sequence being waited for; `u32::MAX` while none is requested.
static SAVED: AtomicU32 = AtomicU32::new(0);
static REQUESTED: AtomicU32 = AtomicU32::new(u32::MAX);

/// Time in the finished animation (12.5 images per second) while a sequence is
/// recorded: the blinking follows it instead of the wall clock.
pub fn video_time() -> Option<f64> {
    std::env::var_os("SEISMIRA_RECORD")?;
    Some(f64::from(SAVED.load(Ordering::Acquire)) / 12.5)
}

/// Sequence recording: the clock value for the next frame, if one is running.
pub fn record(ctx: &egui::Context, ready: bool) -> Option<f64> {
    let v = std::env::var("SEISMIRA_RECORD").ok()?;
    let mut it = v.split(',');
    let dir = std::path::PathBuf::from(it.next()?);
    let mut num = || it.next()?.trim().parse::<f64>().ok();
    let (from, to, step) = (num()?, num()?, num()?);
    ctx.request_repaint();
    if !ready || FRAMES_READY.fetch_add(1, Ordering::Relaxed) < 60 {
        return Some(from);
    }
    let k = SAVED.load(Ordering::Acquire);
    let t = from + f64::from(k) * step;
    if t > to {
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        return None;
    }
    // The clock was set to `t` in the previous frame, so this frame shows it.
    if REQUESTED.swap(k, Ordering::Relaxed) != k {
        return Some(t);
    }
    if PENDING.swap(k, Ordering::Relaxed) != k {
        ctx.request_screenshot(move |img| {
            let [w, h] = img.size;
            let buf = image::RgbaImage::from_raw(w as u32, h as u32, img.as_raw().to_vec())
                .expect("görüntü boyutu");
            if let Err(e) = buf.save(dir.join(format!("{k:04}.png"))) {
                log::error!("kare kaydedilemedi: {e}");
            }
            SAVED.store(k + 1, Ordering::Release);
        });
    }
    Some(t)
}

/// Image whose screenshot has been requested but not yet saved.
static PENDING: AtomicU32 = AtomicU32::new(u32::MAX);
