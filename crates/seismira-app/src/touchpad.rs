//! Windows hassas dokunmatik yüzey (precision touchpad): harita üzerinde
//! iki parmakla serbest kaydırma ve sıkıştırarak yakınlaştırma.
//!
//! Neden (2026-12-01 kullanıcı bildirimi): Windows dokunmatik yüzey
//! hareketlerini eski uygulamalara fare tekerleği iletisi olarak öykünür.
//! Bu öykünme hareketi başta tek eksene kilitler (önce yalnızca yukarı-aşağı
//! ya da sağa-sola gider) ve sıkıştırma çoğu zaman yakınlaştırma olarak
//! ulaşmaz. winit 0.30 Windows'ta dokunmatik yüzey hareketi iletmez.
//!
//! Çözüm: Microsoft DirectManipulation (Chromium ve Blender'ın da
//! Windows'ta kullandığı yol). Dokunmatik yüzey teması harita üstünde
//! başlarsa `DM_POINTERHITTEST` iletisinde temas DirectManipulation'a
//! verilir; içerik dönüşümündeki (ölçek, öteleme) değişim haritaya
//! uygulanır. Temas harita dışında (paneller, kartlar, menüler) başlarsa
//! hiçbir şey yapılmaz: eski tekerlek yolu o alanı kaydırır. Dokunmatik
//! ekran (PT_TOUCH) ve fare bu yoldan hiç geçmez.
//!
//! Kaynak: Microsoft Learn, "Direct Manipulation" (IDirectManipulationManager,
//! IDirectManipulationViewport, DM_POINTERHITTEST). Sabit 1000×1000
//! sanal görüş alanı ve hareket sonunda sıfırlama Chromium'un
//! `DirectManipulationHelper` düzenindendir (yalnızca yöntem; kod alınmadı).
//!
//! Herhangi bir COM çağrısı başarısız olursa modül kendini kapatır ve log'a
//! yazar; uygulama eski yolla çalışmayı sürdürür. `SEISMIRA_NO_DM=1` ile
//! elle kapatılır (karşılaştırma için).
//!
//! Linux / Wayland: sıkıştırma touchpad_wayland.rs'de (aynı arayüz).
//! Diğer sistemlerde tüm işlevler boştur.

use eframe::egui;

/// Bir karede biriken dokunmatik yüzey hareketi.
#[derive(Clone, Copy, Debug)]
pub struct Gesture {
    /// Yakınlaştırma çarpanı (> 1 yakınlaş).
    pub zoom: f32,
    /// Kaydırma, nokta biriminde (harita parmaklarla birlikte gider).
    pub pan: egui::Vec2,
}

#[cfg(any(windows, target_os = "linux"))]
pub use imp::{init, poll, set_map_hovered};

#[cfg(target_os = "linux")]
#[path = "touchpad_wayland.rs"]
mod imp;

/// Haritada dokunmatik yüzey sıkıştırması sürüyor mu (Wayland). Sürerken
/// iki parmak kaydırma olayları haritayı kaydırmaz.
#[cfg(target_os = "linux")]
pub use imp::pinch_active;
#[cfg(not(target_os = "linux"))]
pub fn pinch_active() -> bool {
    false
}

#[cfg(not(any(windows, target_os = "linux")))]
pub fn init(_cc: &eframe::CreationContext<'_>) {}
#[cfg(not(any(windows, target_os = "linux")))]
pub fn set_map_hovered(_on: bool) {}
#[cfg(not(any(windows, target_os = "linux")))]
pub fn poll(_ctx: &egui::Context) -> Option<Gesture> {
    None
}

// Win32 / COM çağrıları doğası gereği unsafe; bu modülle sınırlı.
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

    /// Sanal görüş alanı (piksel). Pencere boyutundan bağımsızdır; yalnızca
    /// dönüşüm farkı kullanılır.
    const VIEWPORT: f32 = 1000.0;
    /// İçerik sınırı: tek harekette ötelemenin takılmaması için çok geniş.
    const CONTENT_HALF: i32 = 1_000_000;
    /// Kaydırma yönü. Ekran testinde ters çıkarsa -1 yapılır.
    const PAN_SIGN: f32 = 1.0;
    /// Alt sınıf kimliği (SetWindowSubclass).
    const SUBCLASS_ID: usize = 0x5E15;

    #[derive(Default)]
    struct Shared {
        last: Cell<[f32; 3]>,
        zoom: Cell<f32>,
        pan: Cell<[f32; 2]>,
        /// Hareket sürüyor (RUNNING / INERTIA). Yalnızca o sırada gelen
        /// dönüşüm farkı haritaya uygulanır; hareket sonundaki sıfırlama
        /// güncellemesi yalnızca kaydedilir.
        active: Cell<bool>,
        /// Yeni hareketin ilk güncellemesi yalnızca taban olarak kaydedilir:
        /// DM'nin başlangıç dönüşümü birim olmasa da harita sıçramaz.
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
        /// Tek seferlik teşhis satırları yazıldı mı: [ilk temas, ilk temas
        /// hatası, dokunmatik yüzey değil, harita dışında].
        logged: Cell<[bool; 4]>,
        // Yaşam süresi boyunca tutulur.
        _manager: IDirectManipulationManager,
    }

    impl Dm {
        /// Teşhis: her olay türü için yalnızca ilk kez log'a yazar.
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
                // Hareket bitti: dönüşümü birim dönüşüme döndür.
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
            // 2B afin matris: [m11, m12, m21, m22, dx, dy].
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
                // Sıkıştırma: yalnızca ölçek (öteleme sıkıştırma merkezini
                // tutmak içindir; harita imleç çevresinde yakınlaşır).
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

    /// Pencere oluştuktan sonra bir kez çağrılır.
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
            // winit COM'u zaten başlatmış olabilir (S_FALSE / farklı kip
            // hatası zararsız).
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
            // Öteleme ve ölçek sınırı takılmasın diye geniş içerik ve
            // geniş yakınlaştırma aralığı. Başarısızlık ölümcül değil.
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
            // İçerik sınırı değiştiyse görüşü birim dönüşüme getir (zorunlu
            // değil: farklar taban kaydıyla hesaplanır).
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
            // GET_POINTERID_WPARAM: alt 16 bit.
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

    /// Her karede: imleç haritanın üstünde mi (ve önünde başka katman yok mu).
    pub fn set_map_hovered(on: bool) {
        if let Some(dm) = current() {
            dm.map_hovered.set(on);
        }
    }

    /// Bekleyen hareketi alır. Hareket sürerken yeniden çizim ister.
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
