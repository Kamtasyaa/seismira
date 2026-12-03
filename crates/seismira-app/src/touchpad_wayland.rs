//! Linux / Wayland: dokunmatik yüzeyde sıkıştırarak yakınlaştırma.
//!
//! Neden (2026-12-02 kullanıcı isteği: "her yerde aynı olsun"): winit 0.30
//! dokunmatik yüzey sıkıştırmasını yalnızca macOS ve iOS'ta iletir
//! (`WindowEvent::PinchGesture`, winit 0.30.13 kaynağı). Linux'ta hareket
//! uygulamaya hiç ulaşmıyordu. İki parmak kaydırma zaten çalışıyor (eksen
//! olayları, map/mod.rs).
//!
//! Çözüm: Wayland `zwp_pointer_gestures_v1` protokolü (pointer-gestures-
//! unstable-v1.xml, wayland-protocols). winit'in açtığı Wayland bağlantısı
//! paylaşılır (`Backend::from_foreign_display`); ayrı bir olay kuyruğunda
//! aynı koltuğa (seat) ikinci bir wl_pointer ve onun sıkıştırma nesnesi
//! açılır. Kuyruk kendi iş parçacığında bekler (libwayland çok iş parçacıklı
//! okumayı prepare_read ile destekler), arayüz iş parçacığı bloklanmaz.
//!
//! Sıkıştırma yalnızca imleç haritanın üstündeyken başlarsa haritaya
//! uygulanır. `update` olayındaki ölçek harekete göre birikimlidir
//! (protokol: "scale relative to the initial finger position"); kareler
//! arası oran kullanılır. dx/dy (parmak ortasının kayması) KULLANILMAZ:
//! sıkıştırırken parmaklar hiç simetrik açılmadığı için harita
//! yakınlaşırken bir yandan kayıyordu (2026-12-03 kullanıcı bildirimi).
//! Sıkıştırma yalnızca imleç çevresinde yakınlaştırır; kaydırmak için iki
//! parmak kaydırma ayrı bir hareket. Hareket sürerken (ve bitişten hemen
//! sonra kısa süre) gelen iki parmak kaydırma olayları da haritada yok
//! sayılır (`pinch_active`).
//!
//! X11 desteklenmez (kullanıcı kararı 2026-12-02). Wayland dışında,
//! protokolü sunmayan bileşikçide ya da `SEISMIRA_NO_PINCH=1` ile modül
//! kapanır; uygulama eski yolla (Ctrl + iki parmak, + / − düğmeleri)
//! çalışır. winit sıkıştırmayı Wayland'de kendisi iletmeye başlayınca bu
//! dosya kaldırılabilir.

use super::Gesture;
use eframe::egui;
use raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use wayland_client::backend::Backend;
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_pointer, wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, QueueHandle, WEnum};
use wayland_protocols::wp::pointer_gestures::zv1::client::{
    zwp_pointer_gesture_pinch_v1::{self, ZwpPointerGesturePinchV1},
    zwp_pointer_gestures_v1::ZwpPointerGesturesV1,
};

struct Shared {
    map_hovered: AtomicBool,
    /// Bekleyen yakınlaştırma çarpanı ve kaydırma (nokta).
    pending: Mutex<(f32, egui::Vec2)>,
    /// Haritadaki sıkıştırma sürüyor mu; bittiyse ne zaman bitti.
    pinch: Mutex<(bool, Option<Instant>)>,
    ctx: egui::Context,
}

/// Sıkıştırma bittikten sonra iki parmak kaydırmanın yok sayıldığı süre
/// (parmaklar yüzeyden tam aynı anda kalkmaz; son temas kısa bir kaydırma
/// olarak gelebilir).
const PINCH_GRACE: Duration = Duration::from_millis(150);

static SHARED: OnceLock<Arc<Shared>> = OnceLock::new();

/// Pencere oluştuktan sonra bir kez çağrılır.
pub fn init(cc: &eframe::CreationContext<'_>) {
    if std::env::var("SEISMIRA_NO_PINCH").is_ok_and(|v| v == "1") {
        log::info!("sıkıştırma: Wayland hareketleri kapalı (SEISMIRA_NO_PINCH=1)");
        return;
    }
    let display = match cc.display_handle().map(|h| h.as_raw()) {
        Ok(RawDisplayHandle::Wayland(h)) => h.display.as_ptr() as usize,
        _ => {
            log::info!("sıkıştırma: Wayland değil, dokunmatik yüzey sıkıştırması yok");
            return;
        }
    };
    let shared = Arc::new(Shared {
        map_hovered: AtomicBool::new(false),
        pending: Mutex::new((1.0, egui::Vec2::ZERO)),
        pinch: Mutex::new((false, None)),
        ctx: cc.egui_ctx.clone(),
    });
    if SHARED.set(shared.clone()).is_err() {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("wayland-pinch".into())
        .spawn(move || {
            if let Err(e) = run(display, shared) {
                log::warn!("sıkıştırma: {e}");
            }
        });
    if let Err(e) = spawned {
        log::warn!("sıkıştırma: iş parçacığı açılamadı: {e}");
    }
}

/// Her karede: imleç haritanın üstünde mi (ve önünde başka katman yok mu).
pub fn set_map_hovered(on: bool) {
    if let Some(s) = SHARED.get() {
        s.map_hovered.store(on, Ordering::Relaxed);
    }
}

/// Haritada sıkıştırma sürüyor ya da az önce bitti: iki parmak kaydırma
/// bu sırada haritayı kaydırmasın.
pub fn pinch_active() -> bool {
    let Some(s) = SHARED.get() else {
        return false;
    };
    s.pinch
        .lock()
        .is_ok_and(|p| p.0 || p.1.is_some_and(|t| t.elapsed() < PINCH_GRACE))
}

/// Bekleyen hareketi alır.
pub fn poll(_ctx: &egui::Context) -> Option<Gesture> {
    let s = SHARED.get()?;
    let mut p = s.pending.lock().ok()?;
    let (zoom, pan) = std::mem::replace(&mut *p, (1.0, egui::Vec2::ZERO));
    (zoom != 1.0 || pan != egui::Vec2::ZERO).then_some(Gesture { zoom, pan })
}

struct State {
    shared: Arc<Shared>,
    gestures: ZwpPointerGesturesV1,
    pointer: Option<wl_pointer::WlPointer>,
    pinch: Option<ZwpPointerGesturePinchV1>,
    /// Bu harekette haritaya uygulanacak mı (başlangıçta imleç haritada).
    accept: bool,
    last_scale: f64,
    logged: bool,
}

impl State {
    fn set_pinch(&self, on: bool) {
        if let Ok(mut p) = self.shared.pinch.lock() {
            *p = (on, (!on).then(Instant::now));
        }
    }
}

fn run(display: usize, shared: Arc<Shared>) -> Result<(), String> {
    // SAFETY: wl_display winit'e aittir ve pencere (uygulama) yaşadıkça
    // geçerlidir; bu iş parçacığı uygulamayla birlikte sona erer.
    #[allow(unsafe_code)]
    let backend = unsafe { Backend::from_foreign_display(display as *mut _) };
    let conn = Connection::from_backend(backend);
    let (globals, mut queue) =
        registry_queue_init::<State>(&conn).map_err(|e| format!("kayıt: {e}"))?;
    let qh = queue.handle();
    let gestures: ZwpPointerGesturesV1 = globals
        .bind(&qh, 1..=1, ())
        .map_err(|e| format!("bileşikçi zwp_pointer_gestures_v1 sunmuyor: {e}"))?;
    let _seat: wl_seat::WlSeat = globals
        .bind(&qh, 1..=5, ())
        .map_err(|e| format!("wl_seat: {e}"))?;
    let mut state = State {
        shared,
        gestures,
        pointer: None,
        pinch: None,
        accept: false,
        last_scale: 1.0,
        logged: false,
    };
    log::info!("sıkıştırma: Wayland dokunmatik yüzey hareketleri hazır");
    loop {
        queue
            .blocking_dispatch(&mut state)
            .map_err(|e| format!("olay kuyruğu: {e}"))?;
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(
        state: &mut Self,
        seat: &wl_seat::WlSeat,
        event: wl_seat::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(caps),
        } = event
        else {
            return;
        };
        if caps.contains(wl_seat::Capability::Pointer) && state.pointer.is_none() {
            let pointer = seat.get_pointer(qh, ());
            state.pinch = Some(state.gestures.get_pinch_gesture(&pointer, qh, ()));
            state.pointer = Some(pointer);
        }
    }
}

// İkinci wl_pointer'ın olayları (enter, motion...) kullanılmaz; winit'in
// kendi işaretçisi bunları zaten iletir.
impl Dispatch<wl_pointer::WlPointer, ()> for State {
    fn event(
        _: &mut Self,
        _: &wl_pointer::WlPointer,
        _: wl_pointer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwpPointerGesturesV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &ZwpPointerGesturesV1,
        _: <ZwpPointerGesturesV1 as wayland_client::Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ZwpPointerGesturePinchV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &ZwpPointerGesturePinchV1,
        event: zwp_pointer_gesture_pinch_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        use zwp_pointer_gesture_pinch_v1::Event;
        match event {
            Event::Begin { .. } => {
                state.last_scale = 1.0;
                state.accept = state.shared.map_hovered.load(Ordering::Relaxed);
                if state.accept {
                    state.set_pinch(true);
                }
                if !state.logged {
                    state.logged = true;
                    log::info!(
                        "sıkıştırma: ilk hareket ({})",
                        if state.accept {
                            "haritada"
                        } else {
                            "harita dışında, geçildi"
                        }
                    );
                }
            }
            Event::Update { scale, .. } => {
                if !state.accept || scale <= 0.0 || state.last_scale <= 0.0 {
                    return;
                }
                let ds = (scale / state.last_scale) as f32;
                state.last_scale = scale;
                if let Ok(mut p) = state.shared.pending.lock() {
                    p.0 *= ds;
                }
                state.shared.ctx.request_repaint();
            }
            Event::End { .. } => {
                if state.accept {
                    state.set_pinch(false);
                }
                state.accept = false;
            }
            _ => {}
        }
    }
}
