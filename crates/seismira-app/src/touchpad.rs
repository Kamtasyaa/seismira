//! Windows precision touchpad: free two-finger panning and pinch zooming over
//! the map.
//!
//! Why (user report 2026-12-01): Windows emulates touchpad motion as mouse
//! wheel messages for older applications. This emulation first locks the motion
//! to one axis (it moves only up-down or only left-right at first), and
//! pinching mostly does not arrive as zooming. winit 0.30 does not deliver
//! touchpad gestures on Windows.
//!
//! Solution: Microsoft DirectManipulation (the approach Chromium and Blender
//! also use on Windows). If the touchpad contact starts over the map, it is
//! handed to DirectManipulation in the `DM_POINTERHITTEST` message; changes in
//! the content transform (scale, translation) are applied to the map. If the
//! contact starts outside the map (panels, cards, menus) nothing is done: the
//! old wheel path scrolls that area. The touch screen (PT_TOUCH) and the mouse
//! never take this path.
//!
//! Source: Microsoft Learn, "Direct Manipulation" (IDirectManipulationManager,
//! IDirectManipulationViewport, DM_POINTERHITTEST). The fixed 1000×1000 virtual
//! viewport and the reset at the end of a gesture follow the design of
//! Chromium's `DirectManipulationHelper` (method only; no code was taken).
//!
//! If any COM call fails, the module switches itself off and logs it; the
//! application keeps working with the old path. It can be switched off by hand
//! with `SEISMIRA_NO_DM=1` (for comparison).
//!
//! Linux / Wayland: pinching is in touchpad_wayland.rs (same interface). On
//! other systems all functions are empty.

use eframe::egui;

/// Touchpad motion accumulated in one frame.
#[derive(Clone, Copy, Debug)]
pub struct Gesture {
    /// Zoom factor (> 1 zooms in).
    pub zoom: f32,
    /// Panning in points (the map moves with the fingers).
    pub pan: egui::Vec2,
}

#[cfg(any(windows, target_os = "linux"))]
pub use imp::{init, poll, set_map_hovered};

#[cfg(target_os = "linux")]
#[path = "touchpad_wayland.rs"]
mod imp;

/// Is a touchpad pinch over the map in progress (Wayland). While it is,
/// two-finger scroll events do not pan the map.
#[cfg(target_os = "linux")]
pub use imp::pinch_active;
#[cfg(not(target_os = "linux"))]
pub fn pinch_active() -> bool {
    false
}

/// Called in `App::on_exit`, before the window is closed.
#[cfg(target_os = "linux")]
pub use imp::shutdown;
#[cfg(not(target_os = "linux"))]
pub fn shutdown() {}

#[cfg(not(any(windows, target_os = "linux")))]
pub fn init(_cc: &eframe::CreationContext<'_>) {}
#[cfg(not(any(windows, target_os = "linux")))]
pub fn set_map_hovered(_on: bool) {}
#[cfg(not(any(windows, target_os = "linux")))]
pub fn poll(_ctx: &egui::Context) -> Option<Gesture> {
    None
}

// Win32 / COM calls are unsafe by nature; confined to this module.
#[cfg(windows)]
#[allow(unsafe_code)]
mod imp {
    use super::Gesture;
    use eframe::egui;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;
    use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows::Win32::Graphics::DirectManipulation::*;
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    };
    use windows::Win32::UI::Input::Pointer::GetPointerType;
    use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::{
        DM_POINTERHITTEST, POINTER_INPUT_TYPE, PT_TOUCHPAD,
    };
    use windows_core::{Ref, implement};

    /// Virtual viewport (pixels). Independent of the window size; only the
    /// transform difference is used.
    const VIEWPORT: f32 = 1000.0;
    /// Content limit: very wide, so that the translation does not get stuck
    /// within a single gesture.
    const CONTENT_HALF: i32 = 1_000_000;
    /// Panning direction. Set to -1 if the screen test shows it reversed.
    const PAN_SIGN: f32 = 1.0;
    /// Subclass id (SetWindowSubclass).
    const SUBCLASS_ID: usize = 0x5E15;

    #[derive(Default)]
    struct Shared {
        last: Cell<[f32; 3]>,
        zoom: Cell<f32>,
        pan: Cell<[f32; 2]>,
        /// A gesture is in progress (RUNNING / INERTIA). Only the transform
        /// difference that arrives during it is applied to the map; the reset
        /// update at the end of the gesture is only recorded.
        active: Cell<bool>,
        /// The first update of a new gesture is only recorded as the baseline:
        /// the map does not jump even if DM's initial transform is not the
        /// identity.
        baseline: Cell<bool>,
    }

    impl Shared {
        fn reset_pending(&self) {
            self.zoom.set(1.0);
            self.pan.set([0.0, 0.0]);
        }
    }

    struct Dm {
        update: IDirectManipulationUpdateManager,
        viewport: IDirectManipulationViewport,
        shared: Rc<Shared>,
        ctx: egui::Context,
        map_hovered: Cell<bool>,
        /// Have the one-off diagnostic lines been written: [first contact,
        /// first contact error, not a touchpad, outside the map].
        logged: Cell<[bool; 4]>,
        // Held for the lifetime.
        _manager: IDirectManipulationManager,
    }

    impl Dm {
        /// Diagnostics: logs each kind of event only the first time.
        fn log_once(&self, i: usize, msg: impl FnOnce() -> String) {
            let mut l = self.logged.get();
            if !l[i] {
                l[i] = true;
                self.logged.set(l);
                log::info!("dokunmatik yüzey: {}", msg());
            }
        }
    }

    thread_local! {
        static DM: RefCell<Option<Rc<Dm>>> = const { RefCell::new(None) };
    }

    fn current() -> Option<Rc<Dm>> {
        DM.with(|d| d.try_borrow().ok().and_then(|d| d.clone()))
    }

    #[implement(IDirectManipulationViewportEventHandler)]
    struct Handler {
        shared: Rc<Shared>,
        ctx: egui::Context,
    }

    impl IDirectManipulationViewportEventHandler_Impl for Handler_Impl {
        fn OnViewportStatusChanged(
            &self,
            viewport: Ref<IDirectManipulationViewport>,
            current: DIRECTMANIPULATION_STATUS,
            _previous: DIRECTMANIPULATION_STATUS,
        ) -> windows_core::Result<()> {
            let s = &self.shared;
            let running =
                current == DIRECTMANIPULATION_RUNNING || current == DIRECTMANIPULATION_INERTIA;
            if running && !s.active.get() {
                s.baseline.set(true);
            }
            s.active.set(running);
            if current == DIRECTMANIPULATION_READY {
                // The gesture ended: return the transform to the identity.
                if let Some(v) = viewport.as_ref() {
                    unsafe { v.ZoomToRect(0.0, 0.0, VIEWPORT, VIEWPORT, false)? };
                }
            }
            self.ctx.request_repaint();
            Ok(())
        }

        fn OnViewportUpdated(
            &self,
            _viewport: Ref<IDirectManipulationViewport>,
        ) -> windows_core::Result<()> {
            Ok(())
        }

        fn OnContentUpdated(
            &self,
            _viewport: Ref<IDirectManipulationViewport>,
            content: Ref<IDirectManipulationContent>,
        ) -> windows_core::Result<()> {
            let Some(content) = content.as_ref() else {
                return Ok(());
            };
            // 2D affine matrix: [m11, m12, m21, m22, dx, dy].
            let mut m = [0f32; 6];
            unsafe { content.GetContentTransform(&mut m)? };
            let now = [m[0], m[4], m[5]];
            let s = &self.shared;
            let last = s.last.replace(now);
            if !s.active.get() || s.baseline.replace(false) {
                return Ok(());
            }
            let positive = |v: f32| v > 0.0;
            if !positive(now[0]) || !positive(last[0]) {
                return Ok(());
            }
            let ds = now[0] / last[0];
            if (ds - 1.0).abs() > 1e-4 {
                // Pinch: scale only (the translation is there to hold the pinch
                // centre; the map zooms around the cursor).
                s.zoom.set(s.zoom.get() * ds);
            } else {
                let p = s.pan.get();
                s.pan
                    .set([p[0] + now[1] - last[1], p[1] + now[2] - last[2]]);
            }
            self.ctx.request_repaint();
            Ok(())
        }
    }

    /// Called once after the window is created.
    pub fn init(cc: &eframe::CreationContext<'_>) {
        if std::env::var("SEISMIRA_NO_DM").is_ok_and(|v| v == "1") {
            log::info!("dokunmatik yüzey: DirectManipulation kapalı (SEISMIRA_NO_DM=1)");
            return;
        }
        let hwnd = match cc.window_handle().map(|h| h.as_raw()) {
            Ok(RawWindowHandle::Win32(h)) => HWND(h.hwnd.get() as *mut _),
            _ => {
                log::warn!("dokunmatik yüzey: pencere tanıtıcısı alınamadı");
                return;
            }
        };
        match unsafe { create(hwnd, &cc.egui_ctx) } {
            Ok(dm) => {
                DM.with(|d| *d.borrow_mut() = Some(Rc::new(dm)));
                log::info!("dokunmatik yüzey: DirectManipulation hazır");
            }
            Err(e) => log::warn!("dokunmatik yüzey: DirectManipulation kurulamadı: {e}"),
        }
    }

    unsafe fn create(hwnd: HWND, ctx: &egui::Context) -> Result<Dm, String> {
        let step = |what: &str, e: windows_core::Error| format!("{what}: {e}");
        unsafe {
            // winit may already have initialized COM (S_FALSE / a
            // different-mode error is harmless).
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let manager: IDirectManipulationManager = CoCreateInstance(
                &DirectManipulationManager,
                None::<&windows_core::IUnknown>,
                CLSCTX_INPROC_SERVER,
            )
            .map_err(|e| step("CoCreateInstance", e))?;
            let update: IDirectManipulationUpdateManager = manager
                .GetUpdateManager()
                .map_err(|e| step("GetUpdateManager", e))?;
            let viewport: IDirectManipulationViewport = manager
                .CreateViewport(None::<&IDirectManipulationFrameInfoProvider>, hwnd)
                .map_err(|e| step("CreateViewport", e))?;
            viewport
                .ActivateConfiguration(
                    DIRECTMANIPULATION_CONFIGURATION_INTERACTION
                        | DIRECTMANIPULATION_CONFIGURATION_TRANSLATION_X
                        | DIRECTMANIPULATION_CONFIGURATION_TRANSLATION_Y
                        | DIRECTMANIPULATION_CONFIGURATION_SCALING,
                )
                .map_err(|e| step("ActivateConfiguration", e))?;
            viewport
                .SetViewportOptions(DIRECTMANIPULATION_VIEWPORT_OPTIONS_MANUALUPDATE)
                .map_err(|e| step("SetViewportOptions", e))?;
            let rect = RECT {
                left: 0,
                top: 0,
                right: VIEWPORT as i32,
                bottom: VIEWPORT as i32,
            };
            viewport
                .SetViewportRect(&rect)
                .map_err(|e| step("SetViewportRect", e))?;
            // Wide content and a wide zoom range so that the translation and
            // scale limits do not get stuck. A failure is not fatal.
            match viewport.GetPrimaryContent::<IDirectManipulationPrimaryContent>() {
                Ok(pc) => {
                    if let Err(e) = pc.SetZoomBoundaries(1e-3, 1e3) {
                        log::info!("dokunmatik yüzey: SetZoomBoundaries: {e}");
                    }
                }
                Err(e) => log::info!("dokunmatik yüzey: GetPrimaryContent: {e}"),
            }
            match viewport.GetPrimaryContent::<IDirectManipulationContent>() {
                Ok(c) => {
                    let big = RECT {
                        left: -CONTENT_HALF,
                        top: -CONTENT_HALF,
                        right: CONTENT_HALF,
                        bottom: CONTENT_HALF,
                    };
                    if let Err(e) = c.SetContentRect(&big) {
                        log::info!("dokunmatik yüzey: SetContentRect: {e}");
                    }
                }
                Err(e) => log::info!("dokunmatik yüzey: içerik alınamadı: {e}"),
            }
            let shared = Rc::new(Shared {
                last: Cell::new([1.0, 0.0, 0.0]),
                zoom: Cell::new(1.0),
                baseline: Cell::new(true),
                ..Default::default()
            });
            let handler: IDirectManipulationViewportEventHandler = Handler {
                shared: shared.clone(),
                ctx: ctx.clone(),
            }
            .into();
            viewport
                .AddEventHandler(Some(hwnd), &handler)
                .map_err(|e| step("AddEventHandler", e))?;
            manager.Activate(hwnd).map_err(|e| step("Activate", e))?;
            viewport.Enable().map_err(|e| step("Enable", e))?;
            // If the content limit changed, bring the view to the identity
            // transform (not mandatory: the differences are computed against
            // the recorded baseline).
            if let Err(e) = viewport.ZoomToRect(0.0, 0.0, VIEWPORT, VIEWPORT, false) {
                log::info!("dokunmatik yüzey: ilk ZoomToRect: {e}");
            }
            if !SetWindowSubclass(hwnd, Some(subclass_proc), SUBCLASS_ID, 0).as_bool() {
                return Err("SetWindowSubclass başarısız".into());
            }
            Ok(Dm {
                update,
                viewport,
                shared,
                ctx: ctx.clone(),
                map_hovered: Cell::new(false),
                logged: Cell::new([false; 4]),
                _manager: manager,
            })
        }
    }

    unsafe extern "system" fn subclass_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _id: usize,
        _data: usize,
    ) -> LRESULT {
        if msg == DM_POINTERHITTEST
            && let Some(dm) = current()
        {
            // GET_POINTERID_WPARAM: the low 16 bits.
            let id = (wparam.0 & 0xFFFF) as u32;
            let mut ty = POINTER_INPUT_TYPE(0);
            let touchpad = unsafe { GetPointerType(id, &mut ty) }.is_ok() && ty == PT_TOUCHPAD;
            if !touchpad {
                dm.log_once(2, || {
                    format!("DM_POINTERHITTEST: dokunmatik yüzey değil ({ty:?}), geçildi")
                });
            } else if !dm.map_hovered.get() {
                dm.log_once(3, || {
                    "DM_POINTERHITTEST: imleç haritada değil, tekerlek yoluna bırakıldı".into()
                });
            } else {
                match unsafe { dm.viewport.SetContact(id) } {
                    Ok(()) => {
                        dm.log_once(0, || {
                            "ilk dokunmatik yüzey teması DirectManipulation'a verildi".into()
                        });
                        dm.ctx.request_repaint();
                    }
                    Err(e) => dm.log_once(1, || format!("SetContact başarısız: {e}")),
                }
            }
        }
        unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
    }

    /// In each frame: is the cursor over the map (with no other layer in front
    /// of it).
    pub fn set_map_hovered(on: bool) {
        if let Some(dm) = current() {
            dm.map_hovered.set(on);
        }
    }

    /// Takes the pending gesture. Requests a redraw while a gesture is in
    /// progress.
    pub fn poll(ctx: &egui::Context) -> Option<Gesture> {
        let dm = current()?;
        if let Err(e) = unsafe {
            dm.update
                .Update(None::<&IDirectManipulationFrameInfoProvider>)
        } {
            log::debug!("dokunmatik yüzey: Update: {e}");
        }
        let s = &dm.shared;
        if s.active.get() {
            ctx.request_repaint();
        }
        let zoom = s.zoom.get();
        let [x, y] = s.pan.get();
        s.reset_pending();
        if zoom == 1.0 && x == 0.0 && y == 0.0 {
            return None;
        }
        let ppp = ctx.pixels_per_point();
        Some(Gesture {
            zoom,
            pan: egui::vec2(x, y) * (PAN_SIGN / ppp),
        })
    }
}
