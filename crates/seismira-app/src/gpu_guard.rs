//! Açılış bekçisi: varsayılan çizim arka ucu (Windows'ta DirectX 12 /
//! Vulkan) açılışta çökerse, takılırsa ya da hata verirse uygulama
//! kendiliğinden wgpu'nun OpenGL arka ucuyla yeniden açılır.
//!
//! Neden (2026-12-01): bir Windows dizüstünde (Intel UHD 620, 2020
//! sürücüsü) çift tıklayınca uygulama açılmadı, `WGPU_BACKEND=gl` ile
//! açıldı. Kullanıcı PowerShell istemiyor; çift tıklama çalışmalı.
//!
//! Düzen:
//! - Bekçi (üst süreç): kendini alt süreç olarak başlatır, pencere
//!   göstermez. Alt süreç birkaç kare çizince bir "tamam" dosyası yazar;
//!   bekçi bunu görünce çıkar (alt süreç bağımsız sürer).
//! - Alt süreç "tamam" demeden başarısız çıkarsa (çökme, `run_native`
//!   hatası) ya da [`TIMEOUT`] içinde kare çizemezse (takılma), bekçi
//!   GL'yi bu sürüm için hatırlar ([`FORCE_GL`]) ve uygulamayı GL ile
//!   yeniden başlatır.
//! - GL hatırlandıysa ya da `WGPU_BACKEND` elle verildiyse bekçi devreye
//!   girmez. Yeni sürümde varsayılan arka uç yeniden denenir (dosyada
//!   sürüm yazar).
//!
//! Varsayılan olarak yalnızca Windows'ta açık; başka sistemde denemek
//! için `SEISMIRA_GPU_GUARD=1`. Kapatmak için `SEISMIRA_GPU_GUARD=0`.
//! Sınama: `SEISMIRA_GPU_GUARD_TEST=crash|hang` GL dışı arka uçta ilk
//! kareden önce çöker / takılır.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

/// Alt süreç olduğunu bildiren ortam değişkeni ("tamam" dosyasının yolu).
const ENV_OK_FILE: &str = "SEISMIRA_GPU_OK_FILE";
/// GL'nin hatırlandığı dosya (içinde uygulama sürümü).
const FORCE_GL: &str = "gpu-gl.txt";
/// Bu kadar kare çizilince arka uç sağlam sayılır.
const OK_FRAMES: u32 = 5;
/// Bu süre içinde kare çizilmezse alt süreç takılmış sayılır.
const TIMEOUT: Duration = Duration::from_secs(60);

static FRAMES: AtomicU32 = AtomicU32::new(0);

fn state_dir() -> Option<PathBuf> {
    eframe::storage_dir("seismira")
}

fn enabled() -> bool {
    match std::env::var("SEISMIRA_GPU_GUARD").as_deref() {
        Ok("0") => false,
        Ok("1") => true,
        _ => cfg!(windows),
    }
}

/// GL bu sürüm için hatırlandı mı?
fn gl_remembered(dir: &Path) -> bool {
    std::fs::read_to_string(dir.join(FORCE_GL)).is_ok_and(|v| v.trim() == env!("CARGO_PKG_VERSION"))
}

fn remember_gl(dir: &Path) {
    let _ = std::fs::create_dir_all(dir);
    let _ = std::fs::write(dir.join(FORCE_GL), env!("CARGO_PKG_VERSION"));
}

/// Açılış kararı. `main`, log başlamadan ÖNCE çağırır (bekçi log dosyasına
/// dokunmasın; alt sürecin log'u olağan `seismira.log` olur).
pub enum Start {
    /// Bu süreç uygulamayı açar; `force_gl` ise yalnızca GL arka ucu.
    Run {
        force_gl: bool,
        note: Option<String>,
    },
    /// Bu süreç bekçiydi; işi bitti, verilen kodla çıkmalı.
    Exit(i32),
}

pub fn start() -> Start {
    let user_backend = std::env::var_os("WGPU_BACKEND").is_some();
    let is_child = std::env::var_os(ENV_OK_FILE).is_some();
    let dir = state_dir();
    let remembered = dir.as_deref().is_some_and(gl_remembered);
    if user_backend || !enabled() {
        return Start::Run {
            force_gl: false,
            note: None,
        };
    }
    if remembered {
        return Start::Run {
            force_gl: true,
            note: Some(format!(
                "çizim: önceki bir açılışta varsayılan arka uç başarısız oldu, \
                 GL kullanılıyor (sıfırlamak için {} dosyasını silin)",
                dir.as_deref()
                    .unwrap_or(Path::new(""))
                    .join(FORCE_GL)
                    .display()
            )),
        };
    }
    if is_child {
        return Start::Run {
            force_gl: false,
            note: Some("çizim: açılış bekçisi altında varsayılan arka uç".into()),
        };
    }
    let Some(dir) = dir else {
        return Start::Run {
            force_gl: false,
            note: None,
        };
    };
    match watch(&dir) {
        Ok(code) => Start::Exit(code),
        // Bekçi kendisi çalışamadıysa (ör. alt süreç başlatılamadı)
        // uygulamayı bu süreçte olağan biçimde aç.
        Err(e) => Start::Run {
            force_gl: false,
            note: Some(format!("açılış bekçisi çalışmadı: {e}")),
        },
    }
}

/// Bekçi döngüsü. Dönen değer bekçinin çıkış kodu.
fn watch(dir: &Path) -> std::io::Result<i32> {
    std::fs::create_dir_all(dir)?;
    let ok_file = dir.join(format!("gpu-ok-{}.txt", std::process::id()));
    let _ = std::fs::remove_file(&ok_file);
    let exe = std::env::current_exe()?;
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    allow_foreground();
    let mut child = Command::new(&exe)
        .args(&args)
        .env(ENV_OK_FILE, &ok_file)
        .spawn()?;
    let t0 = Instant::now();
    let failure = loop {
        if ok_file.exists() {
            let _ = std::fs::remove_file(&ok_file);
            return Ok(0); // sağlam; alt süreç bağımsız sürer
        }
        match child.try_wait()? {
            Some(status) if status.success() => return Ok(0), // kapatıldı
            Some(status) => break format!("alt süreç başarısız çıktı: {status}"),
            None if t0.elapsed() > TIMEOUT => {
                let _ = child.kill();
                let _ = child.wait();
                break format!("{} s içinde kare çizilmedi (takılma)", TIMEOUT.as_secs());
            }
            None => std::thread::sleep(Duration::from_millis(100)),
        }
    };
    // Alt süreç "tamam" dosyasını tam bu arada yazmış olabilir.
    if ok_file.exists() {
        let _ = std::fs::remove_file(&ok_file);
        return Ok(1);
    }
    remember_gl(dir);
    // Bekçinin kararı alt sürecin log'una düşsün: GL açılışı önce eski
    // log'u `seismira-onceki.log` yapar; not ayrı dosyada kalır.
    let _ = std::fs::write(
        dir.join("gpu-gecis.txt"),
        format!("varsayılan arka uç başarısız ({failure}); GL ile yeniden açıldı\n"),
    );
    allow_foreground();
    Command::new(&exe)
        .args(&args)
        .env("WGPU_BACKEND", "gl")
        .spawn()?;
    Ok(0)
}

/// Windows: bekçinin penceresi yok; alt sürecin penceresi Explorer'ın
/// arkasında ya da yalnızca görev çubuğunda yanıp sönerek açılmasın diye
/// öne geçme izni devredilir (ön plan kilidi kuralları, Microsoft Learn
/// "AllowSetForegroundWindow").
fn allow_foreground() {
    #[cfg(windows)]
    #[allow(unsafe_code)]
    // SAFETY: yalnızca bir izin bayrağı; bellek erişimi yok.
    unsafe {
        use windows::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
}

/// Bekçinin bıraktığı geçiş notu (varsa) log'a yazılır ve silinir.
pub fn log_switch_note() {
    if let Some(p) = state_dir().map(|d| d.join("gpu-gecis.txt"))
        && let Ok(s) = std::fs::read_to_string(&p)
    {
        log::warn!("açılış bekçisi: {}", s.trim());
        let _ = std::fs::remove_file(&p);
    }
}

/// Her karenin başında çağrılır. Yeterli kare çizilince bekçiye "tamam"
/// der. O ana dek yeniden çizim ister (boşta kalan arayüz kare üretmez).
pub fn frame(ctx: &eframe::egui::Context) {
    let n = FRAMES.load(Ordering::Relaxed);
    if n > OK_FRAMES {
        return;
    }
    FRAMES.store(n + 1, Ordering::Relaxed);
    if n == 1 {
        test_failure();
    }
    if n < OK_FRAMES {
        ctx.request_repaint();
    } else if let Some(p) = std::env::var_os(ENV_OK_FILE) {
        let _ = std::fs::write(PathBuf::from(p), b"ok");
    }
}

/// `SEISMIRA_GPU_GUARD_TEST`: bekçiyi Linux'ta sınamak için yapay hata
/// (yalnızca GL dışı arka uçta; GL ile yeniden açılış sağlam kalır).
fn test_failure() {
    let gl = std::env::var("WGPU_BACKEND").is_ok_and(|v| v.contains("gl"))
        || state_dir().as_deref().is_some_and(gl_remembered);
    if gl {
        return;
    }
    match std::env::var("SEISMIRA_GPU_GUARD_TEST").as_deref() {
        Ok("crash") => std::process::abort(),
        Ok("hang") => loop {
            std::thread::sleep(Duration::from_secs(1));
        },
        _ => {}
    }
}
