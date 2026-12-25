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
//! from the `.part` file with HTTP Range (a dropped or stalled connection is
//! reopened by itself); at the end the SHA256 is verified and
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

/// A read that brings nothing for this long counts as a dropped connection
/// (also the longest wait before a cancellation takes effect).
const READ_TIMEOUT: Duration = Duration::from_secs(15);
/// Pause before reconnecting.
const RETRY_PAUSE: Duration = Duration::from_secs(2);
/// Give up after this many attempts in a row that brought no data.
const MAX_IDLE_ATTEMPTS: u32 = 4;

/// Text of the cancellation error (the interface does not show it as an error).
pub const CANCELLED: &str = "cancelled";

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// What is downloaded, and the waits (shorter in the test).
struct Source<'a> {
    url: &'a str,
    size: u64,
    read_timeout: Duration,
    retry_pause: Duration,
}

/// The partial file, the hash of its content and its length.
struct Partial {
    file: std::fs::File,
    hasher: Sha256,
    have: u64,
}

enum Fail {
    /// Cancelled, disk error, wrong file: trying again does not help.
    Fatal(String),
    /// Connection error: can be resumed.
    Network(String),
}

/// Downloads the rest of the file; reconnects and resumes while data keeps
/// coming.
fn receive(
    src: &Source,
    part: &mut Partial,
    cancel: &AtomicBool,
    tick: &mut dyn FnMut(u64),
) -> Result<(), String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(30)))
        .timeout_recv_response(Some(Duration::from_secs(60)))
        .timeout_per_read(Some(src.read_timeout))
        .build()
        .into();
    let mut idle = 0;
    while part.have < src.size {
        let before = part.have;
        let error = match receive_once(&agent, src, part, cancel, tick) {
            Ok(()) => break,
            Err(Fail::Fatal(e)) => return Err(e),
            Err(Fail::Network(e)) => e,
        };
        idle = if part.have > before { 0 } else { idle + 1 };
        if idle >= MAX_IDLE_ATTEMPTS {
            return Err(format!(
                "{error}; {} / {} bayt (yeniden deneyin, kaldığı yerden sürer)",
                part.have, src.size
            ));
        }
        log::info!(
            "yol ağı: bağlantı koptu ({error}), {} bayttan sürüyor",
            part.have
        );
        let t = Instant::now();
        while t.elapsed() < src.retry_pause {
            if cancel.load(Ordering::Relaxed) {
                return Err(CANCELLED.into());
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    Ok(())
}

/// One connection: from `part.have` to the end of the file.
fn receive_once(
    agent: &ureq::Agent,
    src: &Source,
    part: &mut Partial,
    cancel: &AtomicBool,
    tick: &mut dyn FnMut(u64),
) -> Result<(), Fail> {
    let io = |e: std::io::Error| Fail::Fatal(e.to_string());
    let mut req = agent.get(src.url).header("User-Agent", "seismira");
    if part.have > 0 {
        req = req.header("Range", format!("bytes={}-", part.have));
    }
    let resp = req.call().map_err(|e| match e {
        ureq::Error::StatusCode(c) if c < 500 => Fail::Fatal(e.to_string()),
        e => Fail::Network(e.to_string()),
    })?;
    if part.have > 0 && resp.status().as_u16() != 206 {
        // The server ignored Range: from the start.
        log::info!("yol ağı: sunucu sürdürmeyi desteklemedi, baştan");
        part.file.set_len(0).map_err(io)?;
        part.hasher = Sha256::new();
        part.have = 0;
    }
    part.file
        .seek(std::io::SeekFrom::Start(part.have))
        .map_err(io)?;
    let mut body = resp.into_body().into_reader();
    let mut buf = vec![0u8; 1 << 20];
    while part.have < src.size {
        if cancel.load(Ordering::Relaxed) {
            return Err(Fail::Fatal(CANCELLED.into()));
        }
        let n = body
            .read(&mut buf)
            .map_err(|e| Fail::Network(e.to_string()))?;
        if n == 0 {
            return Err(Fail::Network("bağlantı erken kapandı".into()));
        }
        if part.have + n as u64 > src.size {
            return Err(Fail::Fatal(
                "sunucudan beklenenden büyük dosya geldi".into(),
            ));
        }
        part.file.write_all(&buf[..n]).map_err(io)?;
        part.hasher.update(&buf[..n]);
        part.have += n as u64;
        tick(part.have);
    }
    Ok(())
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
    let mut partial = Partial { file, hasher, have };
    receive(
        &Source {
            url: URL,
            size: SIZE,
            read_timeout: READ_TIMEOUT,
            retry_pause: RETRY_PAUSE,
        },
        &mut partial,
        cancel,
        &mut tick,
    )?;
    let Partial { file, hasher, .. } = partial;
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
    fn sha256_digest() {
        let mut h = Sha256::new();
        h.update(b"abc");
        assert_eq!(
            hex(&h.finalize()),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    /// A local server that sends 600 of the 1000 bytes and then stalls; the
    /// second connection must ask for the rest with Range. A stall without any
    /// data ends with an error instead of waiting for ever.
    #[test]
    fn stalled_download_resumes() {
        use std::io::{BufRead, BufReader};
        let data: Vec<u8> = (0..1000u32).map(|i| (i % 251) as u8).collect();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/x", listener.local_addr().unwrap());
        let served = data.clone();
        std::thread::spawn(move || {
            let mut open = Vec::new();
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let from = BufReader::new(stream.try_clone().unwrap())
                    .lines()
                    .map_while(Result::ok)
                    .take_while(|l| !l.is_empty())
                    .filter_map(|l| {
                        let l = l.to_ascii_lowercase();
                        l.strip_prefix("range: bytes=")?
                            .strip_suffix('-')?
                            .parse::<usize>()
                            .ok()
                    })
                    .last();
                let (status, body) = match from {
                    None => ("200 OK", &served[..600]),
                    Some(k) => ("206 Partial Content", &served[k..]),
                };
                let len = served.len() - from.unwrap_or(0);
                write!(stream, "HTTP/1.1 {status}\r\nContent-Length: {len}\r\n\r\n").unwrap();
                stream.write_all(body).unwrap();
                open.push(stream); // stays open: the first reply stalls
            }
        });
        let path = std::env::temp_dir().join(format!("seismira-dl-{}", std::process::id()));
        let file = std::fs::File::create(&path).unwrap();
        let mut part = Partial {
            file,
            hasher: Sha256::new(),
            have: 0,
        };
        let src = Source {
            url: &url,
            size: 1000,
            read_timeout: Duration::from_millis(300),
            retry_pause: Duration::from_millis(1),
        };
        let cancel = AtomicBool::new(false);
        receive(&src, &mut part, &cancel, &mut |_| ()).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), data);
        assert_eq!(hex(&part.hasher.finalize()), hex(&Sha256::digest(&data)));
        let _ = std::fs::remove_file(&path);

        // A server that accepts and never answers.
        let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/x", silent.local_addr().unwrap());
        let mut part = Partial {
            file: std::fs::File::create(&path).unwrap(),
            hasher: Sha256::new(),
            have: 0,
        };
        let src = Source {
            url: &url,
            read_timeout: Duration::from_millis(100),
            ..src
        };
        assert!(receive(&src, &mut part, &cancel, &mut |_| ()).is_err());
        let _ = std::fs::remove_file(&path);
    }
}

/// Actual download (needs the network, ~1.09 GB): cancelled halfway, then
/// resumed where it stopped, and the SHA256. By hand: `cargo test -p
/// seismira-app --release roads_dl::live -- --ignored --nocapture`.
#[cfg(test)]
mod live {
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
    fn live() {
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
