//! Seismira desktop application (egui + eframe).

// No console window should open next to the application in a Windows release
// build. The log is still written to the file (see `init_logging`).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod city_layer;
mod clip;
mod compute;
#[cfg(feature = "screenshot")]
mod devshot;
mod export;
mod fonts;
mod gpu_guard;
mod ground_style;
mod i18n;
mod map;
mod mmi_style;
mod panel;
mod paths;
mod realquakes;
mod record;
mod roads_dl;
mod scenarios;
mod shindo_style;
mod sources;
#[cfg(target_os = "linux")]
mod system_theme;
mod text_test;
mod theme;
mod timeline;
mod touchpad;
mod tsunami;
mod userdata;
mod waves;

/// Multisampling (MSAA): anti-aliasing for map lines and coasts. The map
/// pipeline has to use the same sample count.
pub const MSAA: u32 = 4;

use eframe::egui;

fn main() -> eframe::Result {
    // The startup guard comes before the log: the guard process does not touch
    // the log file.
    let (force_gl, note) = match gpu_guard::start() {
        gpu_guard::Start::Exit(code) => std::process::exit(code),
        gpu_guard::Start::Run { force_gl, note } => (force_gl, note),
    };
    init_logging();
    gpu_guard::log_switch_note();
    if let Some(n) = note {
        log::info!("{n}");
    }

    // Drawing: wgpu (Vulkan / DirectX 12 / Metal). Without these wgpu falls
    // back to its own OpenGL backend; it can be forced with
    // WGPU_BACKEND=opengl. If the default backend failed at startup the guard
    // chooses GL (see gpu_guard.rs).
    let mut wgpu_options = eframe::egui_wgpu::WgpuConfiguration::default();
    if force_gl {
        let mut setup = eframe::egui_wgpu::WgpuSetupCreateNew::without_display_handle();
        setup.instance_descriptor.backends = eframe::wgpu::Backends::GL;
        wgpu_options.wgpu_setup = eframe::egui_wgpu::WgpuSetup::CreateNew(setup);
    }
    let options = eframe::NativeOptions {
        wgpu_options,
        viewport: egui::ViewportBuilder::default()
            .with_title(i18n::Lang::from_system().t("app-title"))
            .with_app_id("seismira")
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([900.0, 600.0])
            // On Wayland winit knows only the whole-number monitor scale (2 for
            // 125%), so eframe took a 1920 × 1080 monitor for 960 × 540 points
            // and shrank the window to that. The compositor limits it anyway.
            .with_clamp_size_to_monitor_size(std::env::var_os("WAYLAND_DISPLAY").is_none()),
        multisampling: MSAA as u16,
        // Only the fonts shipped with the application (see fonts.rs).
        system_font_fallback: false,
        ..Default::default()
    };
    let r = eframe::run_native(
        "seismira",
        options,
        Box::new(|cc| Ok(Box::new(app::SeismiraApp::new(cc)))),
    );
    // There is no console on Windows: if the window cannot open, the log file
    // is the only trace.
    if let Err(e) = &r {
        log::error!("pencere açılamadı: {e}");
    }
    r
}

/// The log is written both to stderr and to the file `seismira.log` in the
/// application state folder (from scratch at every launch). A log can thus be
/// sent without opening a terminal; in the Windows release this is the only
/// way, as there is no console. Folder: Linux `~/.local/share/seismira`, macOS
/// `~/Library/Application Support/seismira`, Windows `%APPDATA%\seismira\data`
/// (the same as eframe's storage folder). Panic messages go to the log too. The
/// log of the previous launch remains as `seismira-onceki.log`.
fn init_logging() {
    use std::io::Write;

    struct Tee(Option<std::fs::File>);
    impl Write for Tee {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            // Errors are ignored if there is no stderr (Windows without a
            // console).
            let _ = std::io::stderr().write_all(buf);
            if let Some(f) = &mut self.0 {
                let _ = f.write_all(buf);
            }
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            let _ = std::io::stderr().flush();
            if let Some(f) = &mut self.0 {
                let _ = f.flush();
            }
            Ok(())
        }
    }

    let path = eframe::storage_dir("seismira").map(|d| d.join("seismira.log"));
    let file = path.as_ref().and_then(|p| {
        std::fs::create_dir_all(p.parent()?).ok()?;
        // The log of the previous launch is kept (so that the trace is not lost
        // when retrying after a crashed launch).
        let _ = std::fs::rename(p, p.with_file_name("seismira-onceki.log"));
        std::fs::File::create(p).ok()
    });
    let has_file = file.is_some();
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
        .target(env_logger::Target::Pipe(Box::new(Tee(file))))
        .init();
    match (&path, has_file) {
        (Some(p), true) => log::info!("log dosyası: {}", p.display()),
        _ => log::warn!("log dosyası açılamadı; log yalnızca stderr'de"),
    }

    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        log::error!("panik: {info}");
        default_hook(info);
    }));
}
