//! Startup guard: if the default graphics backend (DirectX 12 / Vulkan on
//! Windows) crashes, hangs or returns an error at startup, the application
//! restarts itself with wgpu's OpenGL backend.
//!
//! Why (2026-12-01): on a Windows laptop (Intel UHD 620, 2020 driver) the
//! application did not open on a double-click but did with `WGPU_BACKEND=gl`.
//! The user does not want PowerShell; a double-click must work.
//!
//! Design:
//! - Guard (parent process): starts itself as a child process and shows no
//!   window. Once the child has drawn a few frames it writes an "ok" file; when
//!   the guard sees it, it exits (the child continues independently).
//! - If the child exits with a failure before saying "ok" (crash, `run_native`
//!   error) or cannot draw a frame within [`TIMEOUT`] (hang), the guard
//!   remembers GL for this version ([`FORCE_GL`]) and restarts the application
//!   with GL.
//! - If GL is remembered or `WGPU_BACKEND` is set by hand, the guard does not
//!   step in. In a new version the default backend is tried again (the file
//!   contains the version).
//!
//! Enabled by default only on Windows; to try it on another system
//! `SEISMIRA_GPU_GUARD=1`. To disable it `SEISMIRA_GPU_GUARD=0`. Testing:
//! `SEISMIRA_GPU_GUARD_TEST=crash|hang` crashes / hangs before the first frame
//! on a non-GL backend.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{Duration, Instant};

/// Environment variable that marks the child process (path of the "ok" file).
const ENV_OK_FILE: &str = "SEISMIRA_GPU_OK_FILE";
/// File in which GL is remembered (contains the application version).
const FORCE_GL: &str = "gpu-gl.txt";
/// After this many frames the backend is considered sound.
const OK_FRAMES: u32 = 5;
/// If no frame is drawn within this time the child is considered hung.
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

/// Is GL remembered for this version?
fn gl_remembered(dir: &Path) -> bool {
    std::fs::read_to_string(dir.join(FORCE_GL)).is_ok_and(|v| v.trim() == env!("CARGO_PKG_VERSION"))
}

fn remember_gl(dir: &Path) {
    let _ = std::fs::create_dir_all(dir);
    let _ = std::fs::write(dir.join(FORCE_GL), env!("CARGO_PKG_VERSION"));
}

/// Startup decision. `main` calls it BEFORE logging starts (the guard must not
/// touch the log file; the child's log is the usual `seismira.log`).
pub enum Start {
    /// This process opens the application; with `force_gl` only the GL backend.
    Run {
        force_gl: bool,
        note: Option<String>,
    },
    /// This process was the guard; its work is done and it must exit with the
    /// given code.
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
        // If the guard itself could not run (e.g. the child process could not
        // be started), open the application normally in this process.
        Err(e) => Start::Run {
            force_gl: false,
            note: Some(format!("açılış bekçisi çalışmadı: {e}")),
        },
    }
}

/// Guard loop. The return value is the guard's exit code.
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
            return Ok(0); // sound; the child continues independently
        }
        match child.try_wait()? {
            Some(status) if status.success() => return Ok(0), // closed
            Some(status) => break format!("alt süreç başarısız çıktı: {status}"),
            None if t0.elapsed() > TIMEOUT => {
                let _ = child.kill();
                let _ = child.wait();
                break format!("{} s içinde kare çizilmedi (takılma)", TIMEOUT.as_secs());
            }
            None => std::thread::sleep(Duration::from_millis(100)),
        }
    };
    // The child may have written the "ok" file just now.
    if ok_file.exists() {
        let _ = std::fs::remove_file(&ok_file);
        return Ok(1);
    }
    remember_gl(dir);
    // The guard's decision should reach the child's log: the GL start first
    // renames the old log to `seismira-onceki.log`; the note stays in a
    // separate file.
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

/// Windows: the guard has no window; the permission to come to the foreground
/// is passed on so that the child's window does not open behind Explorer or
/// only flashing in the taskbar (foreground lock rules, Microsoft Learn
/// "AllowSetForegroundWindow").
fn allow_foreground() {
    #[cfg(windows)]
    #[allow(unsafe_code)]
    // SAFETY: only a permission flag; no memory access.
    unsafe {
        use windows::Win32::UI::WindowsAndMessaging::{ASFW_ANY, AllowSetForegroundWindow};
        let _ = AllowSetForegroundWindow(ASFW_ANY);
    }
}

/// The handover note left by the guard (if any) is written to the log and
/// deleted.
pub fn log_switch_note() {
    if let Some(p) = state_dir().map(|d| d.join("gpu-gecis.txt"))
        && let Ok(s) = std::fs::read_to_string(&p)
    {
        log::warn!("açılış bekçisi: {}", s.trim());
        let _ = std::fs::remove_file(&p);
    }
}

/// Called at the start of each frame. Once enough frames are drawn it says "ok"
/// to the guard. Until then it requests redraws (an idle interface produces no
/// frames).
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

/// `SEISMIRA_GPU_GUARD_TEST`: artificial failure for testing the guard on Linux
/// (only on a non-GL backend; the restart with GL stays sound).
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
