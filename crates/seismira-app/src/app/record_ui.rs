//! Recording a simulation as GIF / MP4 (View → Record simulation…). The map
//! area is captured image by image while the simulation clock is moved by a
//! fixed step, so the animation is smooth however slow the computer is. Files:
//! `~/Seismira/seismira-kayit-<UTC>.gif|mp4`; encoding is in record.rs.

use super::{SeismiraApp, window_area};
use crate::record::{Encoder, Format, Image};
use crate::timeline::{Clock, format_hms};
use eframe::egui::{self, RichText};
use std::sync::{Arc, Mutex};

pub(super) struct RecordState {
    pub show: bool,
    format: Format,
    /// Recorded part of the simulation (s); `None`: not chosen yet for this
    /// simulation.
    range: Option<[f64; 2]>,
    /// Length of the animation (s).
    length: f64,
    active: Option<Active>,
}

impl Default for RecordState {
    fn default() -> Self {
        Self {
            show: false,
            format: Format::Gif,
            range: None,
            length: 15.0,
            active: None,
        }
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    /// The clock was moved; the coming frame shows it.
    Moved,
    /// Waiting for the image.
    Requested,
    /// All images are handed over.
    Encoding,
}

struct Active {
    encoder: Encoder,
    phase: Phase,
    inbox: Arc<Mutex<Option<Image>>>,
    k: usize,
    n: usize,
    from: f64,
    step: f64,
    fps: f64,
    /// Clock to return to.
    before: Clock,
}

/// Simulations without a tsunami: the first minutes are the interesting part.
const DEFAULT_END_S: f64 = 300.0;

impl SeismiraApp {
    pub(super) fn recording(&self) -> bool {
        self.record.active.is_some()
    }

    /// Time that drives the blinking: the wall clock, or the time in the
    /// animation while recording.
    pub(super) fn wall_time(&self, ui: &egui::Ui) -> f64 {
        #[cfg(feature = "screenshot")]
        if let Some(t) = crate::devshot::video_time() {
            return t;
        }
        match &self.record.active {
            Some(a) => a.k as f64 / a.fps,
            None => ui.input(|i| i.time),
        }
    }

    /// New or closed simulation: the range is chosen again.
    pub(super) fn record_reset(&mut self) {
        self.record.range = None;
        if let Some(mut a) = self.record.active.take() {
            a.encoder.cancel();
        }
    }

    pub(super) fn record_window(&mut self, ctx: &egui::Context) {
        if !self.record.show || self.recording() {
            return;
        }
        let lang = self.lang;
        let t = |k| lang.t(k);
        let end = self.sim_end();
        let busy = self.job.is_some();
        let tsunami = self.tsunami.as_ref().and_then(|t| t.end_time()).is_some();
        let mut open = true;
        let mut start = false;
        let r = &mut self.record;
        egui::Window::new(t("record-title"))
            .open(&mut open)
            .default_pos([380.0, 120.0])
            .constrain_to(window_area(ctx))
            .resizable(false)
            .collapsible(false)
            .default_width(380.0)
            .show(ctx, |ui| {
                let Some(end) = end else {
                    ui.label(t("record-need-sim"));
                    return;
                };
                let default = [0.0, if tsunami { end } else { end.min(DEFAULT_END_S) }];
                // The tsunami result may still move the default.
                if busy {
                    r.range = None;
                }
                let range = r.range.get_or_insert(default);
                ui.spacing_mut().slider_width = 200.0;
                egui::Grid::new("record").num_columns(2).show(ui, |ui| {
                    ui.label(t("record-format"));
                    ui.horizontal(|ui| {
                        ui.radio_value(&mut r.format, Format::Gif, "GIF");
                        let mp4 = crate::record::has_ffmpeg();
                        ui.add_enabled_ui(mp4, |ui| {
                            ui.radio_value(&mut r.format, Format::Mp4, "MP4")
                                .on_disabled_hover_text(t("record-no-ffmpeg"));
                        });
                    });
                    ui.end_row();
                    ui.label(t("record-from"));
                    ui.add(time_slider(&mut range[0], end));
                    ui.end_row();
                    ui.label(t("record-to"));
                    ui.add(time_slider(&mut range[1], end));
                    ui.end_row();
                    ui.label(t("record-length"));
                    ui.add(egui::Slider::new(&mut r.length, 5.0..=60.0).fixed_decimals(0));
                    ui.end_row();
                });
                let span = range[1] - range[0];
                let speed = span / r.length;
                ui.label(
                    RichText::new(lang.t_args(
                        "record-info",
                        &[
                            ("n", lang.num((r.length * r.format.fps()).round(), 0)),
                            (
                                "x",
                                lang.num(speed.max(0.0), if speed < 10.0 { 1 } else { 0 }),
                            ),
                        ],
                    ))
                    .small()
                    .weak(),
                );
                ui.label(RichText::new(t("record-note")).small().weak());
                ui.add_space(4.0);
                let ok = span >= 1.0 && !busy;
                let b = ui
                    .add_enabled(ok, egui::Button::new(t("record-start")))
                    .on_disabled_hover_text(t(if busy { "record-busy" } else { "record-range" }));
                start = b.clicked();
            });
        self.record.show = open;
        if start {
            self.record_start();
        }
    }

    pub(super) fn record_start(&mut self) {
        let r = &mut self.record;
        let Some([from, to]) = r.range else {
            return;
        };
        let fps = r.format.fps();
        let n = ((r.length * fps).round() as usize).max(2);
        let stem = super::user_ui::export_base()
            .join(format!("seismira-kayit-{}", super::user_ui::timestamp()));
        r.active = Some(Active {
            encoder: Encoder::start(r.format, &stem),
            phase: Phase::Moved,
            inbox: Default::default(),
            k: 0,
            n,
            from,
            step: (to - from) / (n - 1) as f64,
            fps,
            before: self.clock,
        });
        self.clock.playing = false;
        self.clock.t = from;
    }

    /// Development: `SEISMIRA_RECORD_TEST=gif|mp4,<from s>,<to s>,<length s>`
    /// records once through the user interface path and closes the window.
    #[cfg(feature = "screenshot")]
    pub(super) fn record_dev(&mut self, ctx: &egui::Context) {
        static STARTED: std::sync::OnceLock<()> = std::sync::OnceLock::new();
        let Ok(v) = std::env::var("SEISMIRA_RECORD_TEST") else {
            return;
        };
        if self.recording() || self.job.is_some() || !self.map.is_ready() {
            ctx.request_repaint();
            return;
        }
        if STARTED.set(()).is_err() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        let mut it = v.split(',');
        self.record.format = if it.next() == Some("mp4") {
            Format::Mp4
        } else {
            Format::Gif
        };
        let f: Vec<f64> = it.filter_map(|x| x.parse().ok()).collect();
        if let [from, to, length] = f[..] {
            self.record.range = Some([from, to]);
            self.record.length = length;
            self.record_start();
        }
    }

    /// One step of the recording, at the end of a frame. `map`: captured area
    /// (points).
    pub(super) fn record_tick(&mut self, ctx: &egui::Context, map: egui::Rect) {
        let Some(a) = &mut self.record.active else {
            return;
        };
        ctx.request_repaint();
        if a.phase == Phase::Requested
            && let Some(img) = a.inbox.lock().ok().and_then(|mut i| i.take())
        {
            match a.encoder.push(img) {
                Ok(None) => {
                    a.k += 1;
                    a.phase = if a.k == a.n {
                        a.encoder.finish();
                        Phase::Encoding
                    } else {
                        Phase::Moved
                    };
                }
                // The encoder is busy: try again in the next frame.
                Ok(Some(img)) => {
                    if let Ok(mut i) = a.inbox.lock() {
                        *i = Some(img);
                    }
                }
                // Stopped: the error is collected below.
                Err(()) => a.phase = Phase::Encoding,
            }
            self.clock.t = a.from + a.k.min(a.n - 1) as f64 * a.step;
            self.clock.playing = false;
        } else if a.phase == Phase::Moved {
            a.phase = Phase::Requested;
            let inbox = a.inbox.clone();
            let ctx2 = ctx.clone();
            let px = map * ctx.pixels_per_point();
            ctx.request_screenshot(move |img| {
                let [w, h] = img.size.map(|v| v as u32);
                let x = (px.left().round().max(0.0) as u32).min(w);
                let y = (px.top().round().max(0.0) as u32).min(h);
                let (cw, ch) = (
                    (px.width() as u32).min(w - x),
                    (px.height() as u32).min(h - y),
                );
                let raw = img.as_raw();
                let mut out = Vec::with_capacity((cw * ch * 4) as usize);
                for r in y..y + ch {
                    let s = ((r * w + x) * 4) as usize;
                    out.extend_from_slice(&raw[s..s + (cw * 4) as usize]);
                }
                if let (Some(img), Ok(mut i)) = (Image::from_raw(cw, ch, out), inbox.lock()) {
                    *i = Some(img);
                }
                ctx2.request_repaint();
            });
        }
        if a.phase == Phase::Encoding
            && let Some(r) = a.encoder.result()
        {
            self.clock = a.before;
            self.record.active = None;
            match &r {
                Ok(p) => log::info!("simülasyon kaydı: {}", p.display()),
                Err(e) => log::error!("simülasyon kaydedilemedi: {e}"),
            }
            let msg = match r {
                Ok(p) => self
                    .lang
                    .t_args("record-saved", &[("path", p.display().to_string())]),
                Err(e) => self.lang.t_args("record-error", &[("e", e)]),
            };
            self.shot.message(msg, ctx.input(|i| i.time));
        }
    }

    /// Bottom panel while recording: progress and cancel (also with Esc).
    pub(super) fn record_bar(&mut self, ui: &mut egui::Ui) {
        let lang = self.lang;
        let Some(a) = &self.record.active else {
            return;
        };
        let mut stop = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
        ui.horizontal(|ui| {
            stop |= ui.button(lang.t("record-cancel")).clicked();
            let text = if a.phase == Phase::Encoding {
                lang.t("record-encoding")
            } else {
                lang.t_args(
                    "record-progress",
                    &[("k", a.k.to_string()), ("n", a.n.to_string())],
                )
            };
            ui.add(egui::ProgressBar::new(a.k as f32 / a.n as f32).text(text));
        });
        if stop && let Some(mut a) = self.record.active.take() {
            a.encoder.cancel();
            self.clock = a.before;
        }
    }

    /// Caption on the recorded map: earthquake, time, and that it is a
    /// simulation (the notice at the bottom of the window is not in the
    /// picture).
    pub(super) fn record_caption(&self, ui: &egui::Ui, rect: egui::Rect) {
        let (true, Some(sim)) = (self.recording(), &self.sim) else {
            return;
        };
        let lang = self.lang;
        let name = self
            .presets
            .iter()
            .find(|p| p.quake == sim.quake)
            .map_or_else(
                || format!("Mw {}", lang.num(sim.quake.mw, 1)),
                |p| lang.t(&p.name_key()),
            );
        let time = lang.t_args("time-elapsed", &[("t", format_hms(self.clock.t))]);
        let painter = ui.painter_at(rect);
        let color = crate::theme::box_text();
        let main = painter.layout_no_wrap(
            format!("{name}   {time}"),
            egui::FontId::proportional(18.0),
            color,
        );
        let sub = painter.layout_no_wrap(
            lang.t("record-caption"),
            egui::FontId::proportional(12.0),
            color,
        );
        let size = egui::vec2(
            main.size().x.max(sub.size().x),
            main.size().y + sub.size().y + 2.0,
        );
        let pos = egui::pos2(rect.center().x - size.x / 2.0, rect.top() + 14.0);
        painter.rect_filled(
            egui::Rect::from_min_size(pos, size).expand(7.0),
            4.0,
            crate::theme::box_bg(0.85),
        );
        let at = |g: &egui::Galley, y: f32| egui::pos2(rect.center().x - g.size().x / 2.0, y);
        let y2 = pos.y + main.size().y + 2.0;
        painter.galley(at(&main, pos.y), main, color);
        painter.galley(at(&sub, y2), sub, color);
    }
}

fn time_slider(v: &mut f64, end: f64) -> egui::Slider<'_> {
    egui::Slider::new(v, 0.0..=end)
        // A tsunami lasts hours, the shaking a few minutes.
        .logarithmic(true)
        .smallest_positive(10.0)
        .custom_formatter(|v, _| format_hms(v))
        .custom_parser(parse_hms)
}

/// "1:02:03", "02:03" or plain seconds.
fn parse_hms(s: &str) -> Option<f64> {
    s.trim().split(':').try_fold(0.0, |acc, p| {
        Some(acc * 60.0 + p.trim().parse::<f64>().ok()?)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn time_text() {
        for t in [0.0, 59.0, 125.0, 3723.0] {
            assert_eq!(parse_hms(&format_hms(t)), Some(t));
        }
        assert_eq!(parse_hms("90"), Some(90.0));
        assert_eq!(parse_hms("1:x"), None);
    }
}
