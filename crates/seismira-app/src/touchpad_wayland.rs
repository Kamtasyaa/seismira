//! Linux / Wayland: pinch zooming on a touchpad.
//!
//! Why (user request 2026-12-02: "her yerde aynı olsun", it should be the same
//! everywhere): winit 0.30 delivers touchpad pinching only on macOS and iOS
//! (`WindowEvent::PinchGesture`, winit 0.30.13 source). On Linux the gesture
//! never reached the application. Two-finger scrolling already works (axis
//! events, map/mod.rs).
//!
//! Solution: the Wayland protocol `zwp_pointer_gestures_v1`
//! (pointer-gestures-unstable-v1.xml, wayland-protocols). The Wayland
//! connection opened by winit is shared (`Backend::from_foreign_display`); on a
//! separate event queue a second wl_pointer and its pinch object are created
//! for the same seat. The queue waits in its own thread (libwayland supports
//! multi-threaded reading with prepare_read), so the interface thread is not
//! blocked. The thread is stopped in `App::on_exit` ([`shutdown`]), before winit
//! closes the connection: otherwise it touched a display that no longer existed
//! and the application crashed while closing (2027-01-02, about one exit in
//! three).
//!
//! A pinch is applied to the map only if it starts while the cursor is over the
//! map. The scale in the `update` event is cumulative over the gesture
//! (protocol: "scale relative to the initial finger position"); the ratio
//! between frames is used. dx/dy (shift of the midpoint of the fingers) is NOT
//! used: since fingers never open symmetrically while pinching, the map drifted
//! while zooming (user report 2026-12-03). A pinch only zooms around the
//! cursor; panning is a separate gesture, two-finger scrolling. Two-finger
//! scroll events that arrive during the gesture (and shortly after it ends) are
//! also ignored on the map (`pinch_active`).
//!
//! X11 is not supported (user decision 2026-12-02). Outside Wayland, on a
//! compositor without the protocol or with `SEISMIRA_NO_PINCH=1` the module
//! switches itself off; the application works with the old path (Ctrl + two
//! fingers, + / − buttons). Once winit delivers pinching on Wayland itself this
//! file can be removed.

use super::Gesture;
use eframe::egui;
use raw_window_handle::{HasDisplayHandle, RawDisplayHandle};
use std::io::Write as _;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use wayland_client::backend::{Backend, WaylandError};
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_pointer, wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle, WEnum};
use wayland_protocols::wp::pointer_gestures::zv1::client::{
    zwp_pointer_gesture_pinch_v1::{self, ZwpPointerGesturePinchV1},
    zwp_pointer_gestures_v1::ZwpPointerGesturesV1,
};

struct Shared {
    map_hovered: AtomicBool,
    /// Pending zoom factor and panning (points).
    pending: Mutex<(f32, egui::Vec2)>,
    /// Is a pinch over the map in progress; if it ended, when.
    pinch: Mutex<(bool, Option<Instant>)>,
    ctx: egui::Context,
}

/// How long two-finger scrolling is ignored after a pinch ends (the fingers do
/// not leave the surface at exactly the same moment; the last contact may
/// arrive as a short scroll).
const PINCH_GRACE: Duration = Duration::from_millis(150);

static SHARED: OnceLock<Arc<Shared>> = OnceLock::new();

/// To stop the thread: wakes it up, and says when it has finished.
static STOP: Mutex<Option<(UnixStream, Receiver<()>)>> = Mutex::new(None);

/// Called once after the window is created.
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
    let (wake, stop) = match UnixStream::pair() {
        Ok(p) => p,
        Err(e) => {
            log::warn!("sıkıştırma: {e}");
            return;
        }
    };
    let (done, finished) = channel();
    let spawned = std::thread::Builder::new()
        .name("wayland-pinch".into())
        .spawn(move || {
            if let Err(e) = run(display, shared, &stop) {
                log::warn!("sıkıştırma: {e}");
            }
            // Everything that uses the display has been dropped by now.
            let _ = done.send(());
        });
    match spawned {
        Ok(_) => {
            if let Ok(mut s) = STOP.lock() {
                *s = Some((wake, finished));
            }
        }
        Err(e) => log::warn!("sıkıştırma: iş parçacığı açılamadı: {e}"),
    }
}

/// Stops the thread and waits for it; called while the window still exists.
pub fn shutdown() {
    let Some((mut wake, finished)) = STOP.lock().ok().and_then(|mut s| s.take()) else {
        return;
    };
    let _ = wake.write_all(&[1]);
    // Disconnected = the thread is gone too. The limit is only there so that
    // closing can never hang.
    if finished.recv_timeout(Duration::from_secs(1))
        == Err(std::sync::mpsc::RecvTimeoutError::Timeout)
    {
        log::warn!("sıkıştırma: iş parçacığı kapanmadı");
    }
}

/// In each frame: is the cursor over the map (with no other layer in front of
/// it).
pub fn set_map_hovered(on: bool) {
    if let Some(s) = SHARED.get() {
        s.map_hovered.store(on, Ordering::Relaxed);
    }
}

/// A pinch over the map is in progress or has just ended: two-finger scrolling
/// must not pan the map during this time.
pub fn pinch_active() -> bool {
    let Some(s) = SHARED.get() else {
        return false;
    };
    s.pinch
        .lock()
        .is_ok_and(|p| p.0 || p.1.is_some_and(|t| t.elapsed() < PINCH_GRACE))
}

/// Takes the pending gesture.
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
    /// Will this gesture be applied to the map (cursor over the map at the
    /// start).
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

fn run(display: usize, shared: Arc<Shared>, stop: &UnixStream) -> Result<(), String> {
    // SAFETY: the wl_display belongs to winit and is valid until the event loop
    // is dropped; `shutdown` ends this thread before that (App::on_exit).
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
    let result = dispatch_until_stopped(&mut queue, &mut state, stop);
    if result.is_err() {
        // The connection is broken (e.g. the compositor is gone) and winit may
        // be closing it at this moment: our objects on it are left alone, since
        // destroying them would touch the display.
        std::mem::forget(conn);
    }
    result
}

/// Delivers the events until something arrives on `stop`.
fn dispatch_until_stopped(
    queue: &mut EventQueue<State>,
    state: &mut State,
    stop: &UnixStream,
) -> Result<(), String> {
    use rustix::event::{PollFd, PollFlags, poll};
    let err = |e: &dyn std::fmt::Display| format!("olay kuyruğu: {e}");
    loop {
        queue.dispatch_pending(state).map_err(|e| err(&e))?;
        queue.flush().map_err(|e| err(&e))?;
        // None: there are events to deliver already.
        let Some(guard) = queue.prepare_read() else {
            continue;
        };
        let (readable, stopped) = {
            let fd = guard.connection_fd();
            let mut fds = [
                PollFd::new(&fd, PollFlags::IN),
                PollFd::new(stop, PollFlags::IN),
            ];
            match poll(&mut fds, None) {
                Ok(_) => (!fds[0].revents().is_empty(), !fds[1].revents().is_empty()),
                Err(rustix::io::Errno::INTR) => (false, false),
                Err(e) => return Err(err(&e)),
            }
        };
        if stopped {
            return Ok(());
        }
        if readable {
            match guard.read() {
                Ok(_) => {}
                // Another thread (winit) read the socket first.
                Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(err(&e)),
            }
        }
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

// The events of the second wl_pointer (enter, motion...) are not used; winit's
// own pointer already delivers them.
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
