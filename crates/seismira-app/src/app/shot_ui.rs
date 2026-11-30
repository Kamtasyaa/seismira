//! Ekran görüntüsü kaydetme (Görünüm menüsü, F12; yol haritası "ekran
//! görüntüsü"). Pencerenin o anki görüntüsü PNG olarak
//! `~/Seismira/seismira-ekran-<UTC>.png` dosyasına yazılır. PNG kodlama ve
//! yazma arka plan iş parçacığında (arayüz bloklanmaz); sonuç haritanın
//! üstünde birkaç saniye görünür.

use super::SeismiraApp;
use eframe::egui;
use std::sync::{Arc, Mutex};

/// Sonuç iletisinin görünme süresi (s).
const SHOW_S: f64 = 5.0;

#[derive(Default)]
pub(super) struct ShotState {
    /// Arka plandan gelen sonuç: Ok(yol) ya da Err(hata).
    done: Arc<Mutex<Option<Result<std::path::PathBuf, String>>>>,
    /// Gösterilen ileti ve gösterilmeye başladığı an.
    shown: Option<(String, f64)>,
}

impl SeismiraApp {
    /// Bir sonraki karenin görüntüsünü ister.
    pub(super) fn take_screenshot(&mut self, ctx: &egui::Context) {
        let done = self.shot.done.clone();
        let ctx2 = ctx.clone();
        ctx.request_screenshot(move |img| {
            let [w, h] = img.size;
            let raw = img.as_raw().to_vec();
            std::thread::spawn(move || {
                let r = (|| {
                    let dir = super::user_ui::export_base();
                    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
                    let path = dir.join(format!(
                        "seismira-ekran-{}.png",
                        super::user_ui::timestamp()
                    ));
                    let buf = image::RgbaImage::from_raw(w as u32, h as u32, raw)
                        .ok_or("görüntü boyutu")?;
                    buf.save(&path)
                        .map_err(|e| format!("{}: {e}", path.display()))?;
                    Ok(path)
                })();
                match &r {
                    Ok(p) => log::info!("ekran görüntüsü: {}", p.display()),
                    Err(e) => log::error!("ekran görüntüsü kaydedilemedi: {e}"),
                }
                if let Ok(mut d) = done.lock() {
                    *d = Some(r);
                }
                ctx2.request_repaint();
            });
        });
    }

    /// F12 ve sonuç iletisi (harita alanının üstünde ortada).
    pub(super) fn screenshot_ui(&mut self, ui: &egui::Ui, rect: egui::Rect) {
        let ctx = ui.ctx().clone();
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F12)) {
            self.take_screenshot(&ctx);
        }
        let now = ui.input(|i| i.time);
        if let Some(r) = self.shot.done.lock().ok().and_then(|mut d| d.take()) {
            let msg = match r {
                Ok(p) => self
                    .lang
                    .t_args("shot-saved", &[("path", p.display().to_string())]),
                Err(e) => self.lang.t_args("shot-error", &[("e", e)]),
            };
            self.shot.shown = Some((msg, now));
        }
        if let Some((msg, since)) = &self.shot.shown {
            if now - since > SHOW_S {
                self.shot.shown = None;
                return;
            }
            let painter = ui.painter_at(rect);
            let galley = painter.layout(
                msg.clone(),
                egui::FontId::proportional(13.0),
                ui.visuals().text_color(),
                rect.width() - 60.0,
            );
            let pos = egui::pos2(rect.center().x - galley.size().x / 2.0, rect.top() + 14.0);
            let bg = egui::Rect::from_min_size(pos, galley.size()).expand(6.0);
            painter.rect_filled(bg, 4.0, ui.visuals().extreme_bg_color);
            painter.galley(pos, galley, ui.visuals().text_color());
            ctx.request_repaint_after(std::time::Duration::from_millis(500));
        }
    }
}
