//! Encoding of recorded map images (app/record_ui.rs) in a background thread:
//! GIF in pure Rust, MP4 with the `ffmpeg` program if the user has it.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Gif,
    Mp4,
}

impl Format {
    /// Images per second. GIF: 8/100 s per image (its time unit is 1/100 s).
    pub fn fps(self) -> f64 {
        match self {
            Self::Gif => 12.5,
            Self::Mp4 => 30.0,
        }
    }

    fn extension(self) -> &'static str {
        match self {
            Self::Gif => "gif",
            Self::Mp4 => "mp4",
        }
    }

    /// Largest width (pixels): a GIF grows quickly.
    fn max_width(self) -> u32 {
        match self {
            Self::Gif => 960,
            Self::Mp4 => 1920,
        }
    }
}

/// Is the `ffmpeg` program on the PATH?
pub fn has_ffmpeg() -> bool {
    use std::process::{Command, Stdio};
    static FOUND: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *FOUND.get_or_init(|| {
        Command::new("ffmpeg")
            .arg("-version")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    })
}

/// An RGBA image.
pub type Image = image::RgbaImage;

/// The encoder thread; the file is complete after [`Encoder::finish`].
pub struct Encoder {
    tx: Option<SyncSender<Image>>,
    thread: Option<std::thread::JoinHandle<Result<PathBuf, String>>>,
    cancel: Arc<AtomicBool>,
}

impl Encoder {
    /// `stem`: path without the extension.
    pub fn start(format: Format, stem: &Path) -> Self {
        let path = stem.with_extension(format.extension());
        let (tx, rx) = sync_channel(3);
        let cancel = Arc::new(AtomicBool::new(false));
        let flag = cancel.clone();
        let thread = std::thread::Builder::new()
            .name("kayıt".into())
            .spawn(move || {
                let r = path
                    .parent()
                    .map_or(Ok(()), std::fs::create_dir_all)
                    .map_err(|e| e.to_string())
                    .and_then(|()| match format {
                        Format::Gif => gif(&path, &rx, &flag),
                        Format::Mp4 => mp4(&path, &rx, &flag),
                    });
                if r.is_err() || flag.load(Ordering::Relaxed) {
                    let _ = std::fs::remove_file(&path);
                }
                r.map(|()| path)
            })
            .ok();
        Self {
            tx: Some(tx),
            thread,
            cancel,
        }
    }

    /// Hands over an image; gives it back while the encoder is busy. `Err`:
    /// the encoder has stopped (its error comes from [`Self::result`]).
    pub fn push(&self, img: Image) -> Result<Option<Image>, ()> {
        match self.tx.as_ref().ok_or(())?.try_send(img) {
            Ok(()) => Ok(None),
            Err(TrySendError::Full(img)) => Ok(Some(img)),
            Err(TrySendError::Disconnected(_)) => Err(()),
        }
    }

    /// No more images.
    pub fn finish(&mut self) {
        self.tx = None;
    }

    /// Stops and removes the file.
    pub fn cancel(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
        self.tx = None;
    }

    /// Result once the thread has ended.
    pub fn result(&mut self) -> Option<Result<PathBuf, String>> {
        if self.thread.as_ref().is_some_and(|t| !t.is_finished()) {
            return None;
        }
        Some(match self.thread.take().map(|t| t.join()) {
            Some(Ok(r)) => r,
            _ => Err("kayıt iş parçacığı durdu".into()),
        })
    }
}

/// Every image in the size of the first one (limited in width).
struct Sizer {
    size: Option<(u32, u32)>,
    max_width: u32,
}

impl Sizer {
    fn fit(&mut self, img: Image) -> Image {
        let (w, h) = img.dimensions();
        let size = *self.size.get_or_insert_with(|| {
            let k = (f64::from(self.max_width) / f64::from(w.max(1))).min(1.0);
            // Even sides (required by H.264 4:2:0).
            let even = |v: u32| ((f64::from(v) * k) as u32 / 2 * 2).max(2);
            (even(w), even(h))
        });
        if size == (w, h) {
            return img;
        }
        image::imageops::resize(&img, size.0, size.1, image::imageops::FilterType::Triangle)
    }
}

fn gif(path: &Path, rx: &Receiver<Image>, cancel: &AtomicBool) -> Result<(), String> {
    let file = std::fs::File::create(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut sizer = Sizer {
        size: None,
        max_width: Format::Gif.max_width(),
    };
    let mut out = Some(std::io::BufWriter::new(file));
    let mut enc = None;
    let mut last: Option<Image> = None;
    while let Ok(img) = rx.recv() {
        if cancel.load(Ordering::Relaxed) {
            return Ok(());
        }
        let img = sizer.fit(img);
        let (w, h) = (img.width() as u16, img.height() as u16);
        if let Some(o) = out.take() {
            let mut e = gif::Encoder::new(o, w, h, &[]).map_err(|e| e.to_string())?;
            e.set_repeat(gif::Repeat::Infinite)
                .map_err(|e| e.to_string())?;
            enc = Some(e);
        }
        let mut f = delta_frame(last.as_ref(), &img);
        f.delay = (100.0 / Format::Gif.fps()).round() as u16;
        if let Some(e) = &mut enc {
            e.write_frame(&f).map_err(|e| e.to_string())?;
        }
        last = Some(img);
    }
    match enc {
        Some(e) => e
            .into_inner()
            .and_then(|mut w| Ok(w.flush()?))
            .map_err(|e| e.to_string()),
        None => Err("görüntü yok".into()),
    }
}

/// GIF frame with only the pixels that changed since `last`: their bounding
/// box, the unchanged ones transparent (the file stays small).
fn delta_frame(last: Option<&Image>, img: &Image) -> gif::Frame<'static> {
    let (w, h) = img.dimensions();
    let changed = |x: u32, y: u32| last.is_none_or(|l| l.get_pixel(x, y) != img.get_pixel(x, y));
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
    let mut counts: HashMap<[u8; 3], u32> = HashMap::new();
    for y in 0..h {
        for x in 0..w {
            if changed(x, y) {
                (x0, x1) = (x0.min(x), x1.max(x + 1));
                (y0, y1) = (y0.min(y), y1.max(y + 1));
                let [r, g, b, _] = img.get_pixel(x, y).0;
                *counts.entry([r, g, b]).or_default() += 1;
            }
        }
    }
    if counts.is_empty() {
        // Nothing changed: one transparent pixel keeps the timing.
        return gif::Frame::from_palette_pixels(1, 1, vec![0], vec![0, 0, 0], Some(0));
    }
    let (palette, index) = quantize(&counts);
    const CLEAR: u8 = 255;
    let mut px = Vec::with_capacity(((x1 - x0) * (y1 - y0)) as usize);
    for y in y0..y1 {
        for x in x0..x1 {
            let [r, g, b, _] = img.get_pixel(x, y).0;
            px.push(if changed(x, y) {
                index[&[r, g, b]]
            } else {
                CLEAR
            });
        }
    }
    let mut f = gif::Frame::from_palette_pixels(
        (x1 - x0) as u16,
        (y1 - y0) as u16,
        px,
        palette,
        Some(CLEAR),
    );
    (f.left, f.top) = (x0 as u16, y0 as u16);
    f.dispose = gif::DisposalMethod::Keep;
    f
}

/// Palette of 256 entries (the last one is kept for "transparent") and the
/// entry of every colour. Up to 255 colours: exact. Otherwise the group of
/// colours with the largest squared error is split at its mean until there are
/// 255 groups; each colour is weighted by the square root of its pixel count.
/// This way thin lines (tsunami coast, Shindo 7) keep their hue next to the
/// large sea and land areas; NeuQuant (crate `color_quant`) lost them.
fn quantize(counts: &HashMap<[u8; 3], u32>) -> (Vec<u8>, HashMap<[u8; 3], u8>) {
    struct Group {
        colors: Vec<([u8; 3], f64)>,
        mean: [f64; 3],
        /// Axis with the largest squared error, and the error.
        axis: usize,
        error: f64,
    }
    impl Group {
        fn new(colors: Vec<([u8; 3], f64)>) -> Self {
            let (mut w, mut s1, mut s2) = (0.0, [0.0; 3], [0.0; 3]);
            for (c, n) in &colors {
                w += n;
                for i in 0..3 {
                    let v = f64::from(c[i]);
                    s1[i] += n * v;
                    s2[i] += n * v * v;
                }
            }
            let mean = s1.map(|v| v / w);
            let err: [f64; 3] = std::array::from_fn(|i| s2[i] - s1[i] * mean[i]);
            let axis = (0..3).fold(0, |m, i| if err[i] > err[m] { i } else { m });
            // A single colour cannot be split (its error is only rounding).
            let error = if colors.len() > 1 { err[axis] } else { 0.0 };
            Self {
                colors,
                mean,
                axis,
                error,
            }
        }
    }
    let mut groups = if counts.len() <= 255 {
        counts.keys().map(|c| Group::new(vec![(*c, 1.0)])).collect()
    } else {
        let all = counts.iter().map(|(c, n)| (*c, f64::from(*n).sqrt()));
        vec![Group::new(all.collect())]
    };
    while groups.len() < 255 {
        let worst = (0..groups.len()).max_by(|&a, &b| groups[a].error.total_cmp(&groups[b].error));
        let Some(i) = worst.filter(|&i| groups[i].error > 0.0) else {
            break;
        };
        let g = groups.swap_remove(i);
        let (lo, hi): (Vec<_>, Vec<_>) = g
            .colors
            .into_iter()
            .partition(|(c, _)| f64::from(c[g.axis]) <= g.mean[g.axis]);
        groups.extend(
            [lo, hi]
                .into_iter()
                .filter(|v| !v.is_empty())
                .map(Group::new),
        );
    }
    let mut palette = Vec::with_capacity(768);
    let mut index = HashMap::with_capacity(counts.len());
    for (k, g) in (0..=u8::MAX).zip(&groups) {
        palette.extend(g.mean.map(|v| v.round() as u8));
        index.extend(g.colors.iter().map(|(c, _)| (*c, k)));
    }
    palette.resize(768, 0);
    (palette, index)
}

fn mp4(path: &Path, rx: &Receiver<Image>, cancel: &AtomicBool) -> Result<(), String> {
    use std::process::{Command, Stdio};
    let mut sizer = Sizer {
        size: None,
        max_width: Format::Mp4.max_width(),
    };
    let first = sizer.fit(rx.recv().map_err(|_| "görüntü yok")?);
    let size = format!("{}x{}", first.width(), first.height());
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-hide_banner", "-loglevel", "error", "-y"])
        .args(["-f", "rawvideo", "-pixel_format", "rgba"])
        .args(["-video_size", &size, "-framerate", "30", "-i", "-"])
        .args(["-c:v", "libx264", "-crf", "20", "-pix_fmt", "yuv420p"])
        .args(["-movflags", "+faststart"])
        .arg(path)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        // Without a console window.
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = cmd.spawn().map_err(|e| format!("ffmpeg: {e}"))?;
    let mut pipe = child.stdin.take().ok_or("ffmpeg: girdi yok")?;
    let mut next = Some(first);
    while let Some(img) = next.take().or_else(|| rx.recv().ok().map(|i| sizer.fit(i))) {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(());
        }
        if pipe.write_all(&img).is_err() {
            break; // ffmpeg ended; its message is below
        }
    }
    drop(pipe);
    let out = child
        .wait_with_output()
        .map_err(|e| format!("ffmpeg: {e}"))?;
    if out.status.success() {
        return Ok(());
    }
    let msg = String::from_utf8_lossy(&out.stderr);
    Err(format!("ffmpeg: {}", msg.lines().last().unwrap_or("hata")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    /// Sea gradient with a moving box and a thin purple line.
    fn picture(k: u32) -> Image {
        Image::from_fn(300, 200, |x, y| {
            if y == 100 && x < 150 {
                Rgba([200, 0, 255, 255])
            } else if (20 + k * 10..60 + k * 10).contains(&x) && (20..50).contains(&y) {
                Rgba([255, 40, 0, 255])
            } else {
                Rgba([(x / 8) as u8, (y / 4) as u8 + 20, 60 + (x % 100) as u8, 255])
            }
        })
    }

    #[test]
    fn gif_round_trip() {
        let dir = std::env::temp_dir().join(format!("seismira-kayit-{}", std::process::id()));
        let mut e = Encoder::start(Format::Gif, &dir.join("deneme"));
        for k in [0, 1, 1, 2] {
            let mut img = Some(picture(k));
            while let Some(i) = img.take() {
                img = e.push(i).unwrap();
                std::thread::yield_now();
            }
        }
        e.finish();
        let path = loop {
            if let Some(r) = e.result() {
                break r.unwrap();
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        };
        let mut o = gif::DecodeOptions::new();
        o.set_color_output(gif::ColorOutput::RGBA);
        let mut d = o.read_info(std::fs::File::open(&path).unwrap()).unwrap();
        assert_eq!((d.width(), d.height()), (300, 200));
        let mut canvas = vec![0u8; 300 * 200 * 4];
        let mut n = 0;
        while let Some(f) = d.read_next_frame().unwrap() {
            assert_eq!(f.delay, 8);
            if n == 1 {
                // Only the strip that changed.
                assert!(f.width <= 60 && f.height == 30, "{} {}", f.width, f.height);
            }
            for y in 0..usize::from(f.height) {
                for x in 0..usize::from(f.width) {
                    let s = 4 * (y * usize::from(f.width) + x);
                    if f.buffer[s + 3] > 0 {
                        let t = 4 * ((y + usize::from(f.top)) * 300 + x + usize::from(f.left));
                        canvas[t..t + 4].copy_from_slice(&f.buffer[s..s + 4]);
                    }
                }
            }
            n += 1;
        }
        assert_eq!(n, 4);
        let want = picture(2);
        let far = |a: &[u8], b: &[u8]| (0..3).map(|i| a[i].abs_diff(b[i])).max().unwrap();
        let mean = canvas
            .chunks(4)
            .zip(want.pixels())
            .map(|(a, b)| f64::from(far(a, &b.0)))
            .sum::<f64>()
            / 60_000.0;
        assert!(mean < 6.0, "ortalama sapma {mean}");
        // The thin line keeps its hue.
        let at = 4 * (100 * 300 + 70);
        assert!(
            far(&canvas[at..], &[200, 0, 255]) < 25,
            "{:?}",
            &canvas[at..at + 4]
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn cancelled_recording_leaves_no_file() {
        let dir = std::env::temp_dir().join(format!("seismira-iptal-{}", std::process::id()));
        let mut e = Encoder::start(Format::Gif, &dir.join("deneme"));
        assert_eq!(e.push(picture(0)), Ok(None));
        e.cancel();
        while e.result().is_none() {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(!dir.join("deneme.gif").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn image_sides_are_even() {
        let mut s = Sizer {
            size: None,
            max_width: 960,
        };
        assert_eq!(s.fit(Image::new(1201, 881)).dimensions(), (960, 704));
        // The window was resized meanwhile: still the first size.
        assert_eq!(s.fit(Image::new(800, 600)).dimensions(), (960, 704));
    }
}
