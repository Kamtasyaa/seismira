//! Downloading the road network file (`roads.sroad`, OSM, ODbL) from within the
//! application.
//!
//! Why separate: GitHub release assets are limited to 2 GiB per file, and with
//! the road network the platform packages reached ~1.85 GB (user decision
//! 2026-11-30: the road network is a separate file, downloaded with one click
//! in the application; the basic data is still in the package and the
//! application works offline).
//!
//! The file goes to the application state folder, which the user can write to
//! (`eframe::storage_dir`: Linux ~/.local/share/seismira, Windows
//! %APPDATA%\seismira\data, macOS ~/Library/Application Support/seismira); the
//! package folder may be read-only (macOS). An interrupted download resumes
//! from the `.part` file with HTTP Range; at the end the SHA256 is verified and
//! only then the file is renamed (a partial file never has the name
//! `roads.sroad`).

use std::io::{Read, Seek, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

/// Release asset (data-v0.3.0 release; OSM snapshot of 2026-11-29).
pub const URL: &str = "https://github.com/Kamtasyaa/seismira/releases/download/data-v0.3.0/seismira-roads-20261129.sroad";
pub const SHA256: &str = "3e40840188a90241605046f771d3fa0f87d12297708e463bba73c845603fd1c7";
pub const SIZE: u64 = 1_085_889_794;

/// Location of the downloaded file.
pub fn download_path() -> Option<PathBuf> {
    eframe::storage_dir("seismira").map(|d| d.join("roads").join("roads.sroad"))
}

/// Where the road network is looked for, in order: `data/roads/roads.sroad` in
/// the package / placed by hand, then the downloaded copy.
pub fn candidates() -> Vec<PathBuf> {
    let mut v = vec![crate::paths::data_dir().join("roads").join("roads.sroad")];
    v.extend(download_path());
    v
}

/// Download stage.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// The hash of the partial file is being computed (before resuming).
    Hashing,
    Downloading,
    Verifying,
}

/// A download in the background.
pub struct Download {
    done: Arc<AtomicU64>,
    phase: Arc<AtomicU8>,
    cancel: Arc<AtomicBool>,
    rx: Receiver<Result<PathBuf, String>>,
}

impl Download {
    pub fn start(ctx: eframe::egui::Context) -> Self {
        let done = Arc::new(AtomicU64::new(0));
        let phase = Arc::new(AtomicU8::new(0));
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = std::sync::mpsc::channel();
        let (d, p, c) = (done.clone(), phase.clone(), cancel.clone());
        std::thread::spawn(move || {
            let r = run(&d, &p, &c, &ctx);
            if let Err(e) = &r {
                log::warn!("yol ağı indirilemedi: {e}");
            }
            let _ = tx.send(r);
            ctx.request_repaint();
        });
        Self {
            done,
            phase,
            cancel,
            rx,
        }
    }

    /// Bytes downloaded (in the hash stage, bytes hashed).
    pub fn done(&self) -> u64 {
        self.done.load(Ordering::Relaxed)
    }

    pub fn phase(&self) -> Phase {
        match self.phase.load(Ordering::Relaxed) {
            0 => Phase::Hashing,
            1 => Phase::Downloading,
            _ => Phase::Verifying,
        }
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    pub fn cancelling(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    /// The result if finished (once).
    pub fn poll(&self) -> Option<Result<PathBuf, String>> {
        match self.rx.try_recv() {
            Ok(r) => Some(r),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err("indirme iş parçacığı durdu".into())),
        }
    }
}

/// Text of the cancellation error (the interface does not show it as an error).
pub const CANCELLED: &str = "cancelled";

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn run(
    done: &AtomicU64,
    phase: &AtomicU8,
    cancel: &AtomicBool,
    ctx: &eframe::egui::Context,
) -> Result<PathBuf, String> {
    let path = download_path().ok_or("uygulama durum klasörü bulunamadı")?;
    let dir = path.parent().ok_or("geçersiz yol")?;
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let part = path.with_extension("sroad.part");
    let io = |e: std::io::Error| format!("{}: {e}", part.display());

    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&part)
        .map_err(io)?;
    let mut have = file.metadata().map_err(io)?.len();
    if have > SIZE {
        file.set_len(0).map_err(io)?;
        have = 0;
    }
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    let mut last_repaint = Instant::now();
    let mut tick = |n: u64| {
        done.store(n, Ordering::Relaxed);
        if last_repaint.elapsed() > Duration::from_millis(150) {
            last_repaint = Instant::now();
            ctx.request_repaint();
        }
    };

    // Resuming: hash of the existing bytes.
    if have > 0 {
        let mut read = 0u64;
        while read < have {
            if cancel.load(Ordering::Relaxed) {
                return Err(CANCELLED.into());
            }
            let n = file.read(&mut buf).map_err(io)?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            read += n as u64;
            tick(read);
        }
        have = read;
    }

    phase.store(1, Ordering::Relaxed);
    if have < SIZE {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(30)))
            .timeout_recv_response(Some(Duration::from_secs(60)))
            .build()
            .into();
        let mut req = agent.get(URL).header("User-Agent", "seismira");
        if have > 0 {
            req = req.header("Range", format!("bytes={have}-"));
        }
        let resp = req.call().map_err(|e| e.to_string())?;
        if have > 0 && resp.status().as_u16() != 206 {
            // The server ignored Range: from the start.
            log::info!("yol ağı: sunucu sürdürmeyi desteklemedi, baştan");
            file.set_len(0).map_err(io)?;
            file.rewind().map_err(io)?;
            hasher = Sha256::new();
            have = 0;
        }
        file.seek(std::io::SeekFrom::Start(have)).map_err(io)?;
        let mut body = resp.into_body().into_reader();
        loop {
            if cancel.load(Ordering::Relaxed) {
                file.flush().map_err(io)?;
                return Err(CANCELLED.into());
            }
            let n = body.read(&mut buf).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            if have + n as u64 > SIZE {
                return Err("sunucudan beklenenden büyük dosya geldi".into());
            }
            file.write_all(&buf[..n]).map_err(io)?;
            hasher.update(&buf[..n]);
            have += n as u64;
            tick(have);
        }
        file.flush().map_err(io)?;
    }
    if have != SIZE {
        return Err(format!(
            "eksik indirme: {have} / {SIZE} bayt (yeniden deneyin, kaldığı yerden sürer)"
        ));
    }
    phase.store(2, Ordering::Relaxed);
    ctx.request_repaint();
    let got = hex(&hasher.finalize());
    drop(file);
    if got != SHA256 {
        let _ = std::fs::remove_file(&part);
        return Err(format!(
            "SHA256 uyuşmadı ({got}); bozuk dosya silindi, yeniden deneyin"
        ));
    }
    std::fs::rename(&part, &path).map_err(|e| format!("{}: {e}", path.display()))?;
    log::info!("yol ağı indirildi: {}", path.display());
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// FIPS 180-2 example: SHA256("abc").
    #[test]
    fn sha256_ozeti() {
        let mut h = Sha256::new();
        h.update(b"abc");
        assert_eq!(
            hex(&h.finalize()),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}

/// Actual download (needs the network, ~1.09 GB): cancelled halfway, then
/// resumed where it stopped, and the SHA256. By hand: `cargo test -p
/// seismira-app --release roads_dl::live -- --ignored --nocapture`.
#[cfg(test)]
mod canli {
    use super::*;

    fn wait(d: &Download) -> Result<PathBuf, String> {
        loop {
            if let Some(r) = d.poll() {
                return r;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    #[test]
    #[ignore]
    fn canli() {
        let path = download_path().unwrap();
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(path.with_extension("sroad.part"));
        let ctx = eframe::egui::Context::default();
        let d = Download::start(ctx.clone());
        while d.done() < 150_000_000 {
            assert!(d.poll().is_none(), "erken bitti");
            std::thread::sleep(Duration::from_millis(100));
        }
        d.cancel();
        assert_eq!(wait(&d).unwrap_err(), CANCELLED);
        let part = std::fs::metadata(path.with_extension("sroad.part"))
            .unwrap()
            .len();
        eprintln!("iptal: .part {part} bayt");
        let t = Instant::now();
        let d = Download::start(ctx);
        let p = wait(&d).unwrap();
        eprintln!("bitti {:.0} s: {}", t.elapsed().as_secs_f64(), p.display());
        assert_eq!(std::fs::metadata(&p).unwrap().len(), SIZE);
        assert!(crate::compute::load_roads(&p).is_ok());
    }
}
