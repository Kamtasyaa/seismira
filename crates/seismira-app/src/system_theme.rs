//! The desktop's light / dark setting on Linux (View → Theme → Follow system).
//!
//! winit reports the system theme (and its changes) on Windows and macOS but
//! not on Linux. There it is read from the XDG desktop portal over D-Bus:
//! `org.freedesktop.portal.Settings`, namespace `org.freedesktop.appearance`,
//! key `color-scheme` (0 no preference, 1 dark, 2 light;
//! <https://flatpak.github.io/xdg-desktop-portal/docs/doc-org.freedesktop.portal.Settings.html>).
//! It runs in its own thread, started only when the option is first used; the
//! interface thread never waits for D-Bus.

use eframe::egui::{self, Theme};
use std::sync::Once;
use std::sync::atomic::{AtomicU8, Ordering};

const NAMESPACE: &str = "org.freedesktop.appearance";
const KEY: &str = "color-scheme";

/// 0 not known (yet, or no portal), 1 dark, 2 light.
static CURRENT: AtomicU8 = AtomicU8::new(0);
static START: Once = Once::new();

/// Theme of the desktop; `None` while it is not known. The first call starts
/// the listener, which requests a repaint at every change.
pub fn get(ctx: &egui::Context) -> Option<Theme> {
    START.call_once(|| {
        let ctx = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("system-theme".into())
            .spawn(move || {
                if let Err(e) = listen(&ctx) {
                    log::info!("sistem teması okunamadı (masaüstü portalı): {e}");
                }
            });
        if let Err(e) = spawned {
            log::warn!("sistem teması iş parçacığı başlatılamadı: {e}");
        }
    });
    match CURRENT.load(Ordering::Relaxed) {
        1 => Some(Theme::Dark),
        2 => Some(Theme::Light),
        _ => None,
    }
}

/// Portal value → [`CURRENT`]. "No preference" counts as light: it is what
/// GNOME reports when its appearance setting is "Light".
fn code(color_scheme: u32) -> u8 {
    if color_scheme == 1 { 1 } else { 2 }
}

fn store(ctx: &egui::Context, color_scheme: u32) {
    let c = code(color_scheme);
    if CURRENT.swap(c, Ordering::Relaxed) != c {
        ctx.request_repaint();
    }
}

/// The value may be wrapped in several variants (the old `Read` method returns
/// a variant inside a variant).
fn as_u32(v: &zbus::zvariant::Value<'_>) -> Option<u32> {
    match v {
        zbus::zvariant::Value::U32(n) => Some(*n),
        zbus::zvariant::Value::Value(inner) => as_u32(inner),
        _ => None,
    }
}

/// Reads the setting, then follows `SettingChanged`; returns only on an error.
fn listen(ctx: &egui::Context) -> zbus::Result<()> {
    use zbus::zvariant::{OwnedValue, Value};
    let conn = zbus::blocking::Connection::session()?;
    let proxy = zbus::blocking::Proxy::new(
        &conn,
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.portal.Settings",
    )?;
    // Subscribe before reading so that no change in between is lost.
    let changes = proxy.receive_signal("SettingChanged")?;
    // `ReadOne` exists since version 2 of the interface.
    let value: OwnedValue = proxy
        .call("ReadOne", &(NAMESPACE, KEY))
        .or_else(|_| proxy.call("Read", &(NAMESPACE, KEY)))?;
    if let Some(n) = as_u32(&value) {
        store(ctx, n);
    }
    for msg in changes {
        let body = msg.body();
        let (ns, key, value): (&str, &str, Value<'_>) = body.deserialize()?;
        if ns == NAMESPACE
            && key == KEY
            && let Some(n) = as_u32(&value)
        {
            store(ctx, n);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use zbus::zvariant::Value;

    #[test]
    fn portal_value_to_theme() {
        assert_eq!(code(1), 1);
        assert_eq!(code(2), 2);
        assert_eq!(code(0), 2);
        let nested = Value::Value(Box::new(Value::U32(1)));
        assert_eq!(as_u32(&nested), Some(1));
        assert_eq!(as_u32(&Value::from("dark")), None);
    }
}
