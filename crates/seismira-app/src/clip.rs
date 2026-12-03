//! Metin ve sayı kutularında sağ tık menüsü: Kes / Kopyala / Yapıştır /
//! Tümünü seç (kullanıcı isteği 2026-11-27). Ctrl+C / Ctrl+X / Ctrl+V
//! eframe'in `clipboard` özelliğiyle çalışır; menü aynı yolu kullanır:
//! kutuya odak verilir ve platforma kes / kopyala / yapıştır isteği
//! gönderilir ([`egui::ViewportCommand::RequestCopy`] vb.), olay bir sonraki
//! karede odaktaki kutuya ulaşır. Seçim yoksa Kes / Kopyala tüm metni alır,
//! Yapıştır tüm metnin yerine geçer (sayı kutusunda beklenen davranış);
//! seçim varsa yalnızca o.
//!
//! Etiketlerde (paneller, bildirimler, kartlar, pencereler) fareyle seçilen
//! metin için de sağ tık menüsü vardır ([`SelectionMenu`], 2026-12-03
//! kullanıcı isteği: "harita hariç her yerde"). Salt okunur metinde Kes ve
//! Yapıştır soluk görünür.

use crate::i18n::Lang;
use eframe::egui::{self, Response, Ui, ViewportCommand, Widget};
use egui::text::{CCursor, CCursorRange};
use egui::text_selection::LabelSelectionState;
use egui::{Event, OutputCommand, PointerButton, Pos2, Rect};

/// Kutunun metin durumunda seçim yoksa tümünü seçer; odağı verir.
fn prepare(ctx: &egui::Context, id: egui::Id, select_all: bool) {
    let mut st = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
    let has_selection = st
        .cursor
        .char_range()
        .is_some_and(|r| r.primary.index != r.secondary.index);
    if select_all || !has_selection {
        // Uç, metnin uzunluğuna egui tarafından kırpılır (CursorRange::range).
        st.cursor.set_char_range(Some(CCursorRange::two(
            CCursor::new(0),
            CCursor::new(usize::MAX / 4),
        )));
        st.store(ctx, id);
    }
    ctx.memory_mut(|m| m.request_focus(id));
}

pub trait EditMenu {
    /// Sağ tık menüsünü ekler.
    fn edit_menu(self, lang: Lang) -> Self;
}

impl EditMenu for Response {
    fn edit_menu(self, lang: Lang) -> Self {
        let (ctx, id, enabled) = (self.ctx.clone(), self.id, self.enabled());
        if !enabled {
            return self;
        }
        // Burada sağ tık kutunun kendi menüsünü açar (etiket seçimi menüsü değil).
        let rect = self.rect;
        ctx.with_plugin(|m: &mut SelectionMenu| m.edit_rects.push(rect));
        self.context_menu(|ui| {
            let item = |ui: &mut Ui, key: &str, shortcut: &str| {
                ui.add(egui::Button::new(lang.t(key)).shortcut_text(shortcut))
                    .clicked()
            };
            if item(ui, "edit-cut", "Ctrl+X") {
                prepare(&ctx, id, false);
                ctx.send_viewport_cmd(ViewportCommand::RequestCut);
                ui.close();
            }
            if item(ui, "edit-copy", "Ctrl+C") {
                prepare(&ctx, id, false);
                ctx.send_viewport_cmd(ViewportCommand::RequestCopy);
                ui.close();
            }
            if item(ui, "edit-paste", "Ctrl+V") {
                prepare(&ctx, id, false);
                ctx.send_viewport_cmd(ViewportCommand::RequestPaste);
                ui.close();
            }
            ui.separator();
            if item(ui, "edit-select-all", "Ctrl+A") {
                prepare(&ctx, id, true);
                ui.close();
            }
        });
        self
    }
}

/// Seçili etiket metninde sağ tık menüsü.
///
/// egui'de etiket metni fareyle seçilip Ctrl+C ile kopyalanabiliyor, ama sağ
/// tık seçimi siliyor (sağ basış yeni bir seçim başlatır) ve seçili metin
/// dışarıdan okunamıyor. Bu eklenti iki kanca kullanır:
/// 1. Giriş kancası: etiket seçimi varken haritanın ve girdi kutularının
///    dışında sağ tuşa basılırsa basış (ve bırakış) girdiden çıkarılır
///    (seçim bozulmaz), yerine bir `Copy` olayı konur. egui seçili metni bu
///    karede kendisi toplar ve panoya yazma komutu üretir.
/// 2. Çıkış kancası: o komut panoya gitmeden alınır (sağ tık panoyu
///    değiştirmesin); metin saklanır, menü imleç konumunda açılır.
///    "Kopyala" seçilince metin panoya yazılır.
#[derive(Default)]
pub struct SelectionMenu {
    lang: Option<Lang>,
    /// Harita alanı (son kare). Haritada sağ tık haritaya aittir.
    map_rect: Option<Rect>,
    /// Sağ tık menüsü olan girdi kutularının alanları (son kare).
    edit_rects: Vec<Rect>,
    /// Bu karede `Copy` eklendi: çıktıdaki pano komutu yakalanacak.
    capture: Option<Pos2>,
    /// Yutulan basışın bırakışı da yutulacak.
    swallow_release: bool,
    /// Açık menü: konum ve seçili metin.
    open: Option<(Pos2, String)>,
}

/// Menü eklentisini kurar (uygulama açılışında bir kez).
pub fn install(ctx: &egui::Context) {
    ctx.add_plugin(SelectionMenu::default());
}

/// Her karede: arayüz dili.
pub fn set_lang(ctx: &egui::Context, lang: Lang) {
    ctx.with_plugin(|m: &mut SelectionMenu| m.lang = Some(lang));
}

/// Her karede: harita alanı (orada sağ tık haritaya aittir).
pub fn set_map_rect(ctx: &egui::Context, rect: Rect) {
    ctx.with_plugin(|m: &mut SelectionMenu| m.map_rect = Some(rect));
}

impl SelectionMenu {
    fn over_map(&self, ctx: &egui::Context, pos: Pos2) -> bool {
        // Harita orta panelin arka plan katmanında; üstündeki kartlar ve
        // pencereler başka katmanda.
        self.map_rect.is_some_and(|r| r.contains(pos))
            && ctx
                .layer_id_at(pos)
                .is_none_or(|l| l.order == egui::Order::Background)
    }
}

impl egui::Plugin for SelectionMenu {
    fn debug_name(&self) -> &'static str {
        "SelectionMenu"
    }

    fn on_begin_pass(&mut self, _ui: &mut Ui) {
        self.edit_rects.clear();
    }

    fn input_hook(&mut self, ctx: &egui::Context, input: &mut egui::RawInput) {
        let selection = ctx
            .with_plugin(|s: &mut LabelSelectionState| s.has_selection())
            .unwrap_or(false);
        let typing = ctx.text_edit_focused();
        let mut at = None;
        input.events.retain(|e| match e {
            Event::PointerButton {
                pos,
                button: PointerButton::Secondary,
                pressed: true,
                ..
            } if selection
                && !typing
                && at.is_none()
                && !self.over_map(ctx, *pos)
                && !self.edit_rects.iter().any(|r| r.contains(*pos)) =>
            {
                at = Some(*pos);
                self.swallow_release = true;
                false
            }
            Event::PointerButton {
                button: PointerButton::Secondary,
                pressed: false,
                ..
            } if self.swallow_release => {
                self.swallow_release = false;
                false
            }
            _ => true,
        });
        if let Some(pos) = at {
            input.events.push(Event::Copy);
            self.capture = Some(pos);
            self.open = None;
        }
    }

    fn output_hook(&mut self, ctx: &egui::Context, output: &mut egui::FullOutput) {
        let Some(pos) = self.capture.take() else {
            return;
        };
        let cmds = &mut output.platform_output.commands;
        if let Some(i) = cmds
            .iter()
            .position(|c| matches!(c, OutputCommand::CopyText(_)))
            && let OutputCommand::CopyText(text) = cmds.remove(i)
        {
            self.open = Some((pos, text));
            ctx.request_repaint();
        }
    }

    fn on_end_pass(&mut self, ui: &mut Ui) {
        let Some((pos, text)) = self.open.take() else {
            return;
        };
        let lang = self.lang.unwrap_or(Lang::Tr);
        let ctx = ui.ctx().clone();
        let id = egui::Id::unique("seismira-selection-menu");
        let mut open = true;
        egui::Popup::new(
            id,
            ctx.clone(),
            egui::PopupAnchor::Position(pos),
            egui::LayerId::new(egui::Order::Foreground, id),
        )
        .kind(egui::PopupKind::Menu)
        .layout(egui::Layout::top_down_justified(egui::Align::Min))
        .style(egui::containers::menu::menu_style)
        .open_bool(&mut open)
        .show(|ui| {
            let item = |ui: &mut Ui, key: &str, shortcut: &str, enabled: bool| {
                ui.add_enabled(
                    enabled,
                    egui::Button::new(lang.t(key)).shortcut_text(shortcut),
                )
                .clicked()
            };
            item(ui, "edit-cut", "Ctrl+X", false);
            if item(ui, "edit-copy", "Ctrl+C", true) {
                ctx.copy_text(text.clone());
                ui.close();
            }
            item(ui, "edit-paste", "Ctrl+V", false);
        });
        if open && !ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.open = Some((pos, text));
        }
    }
}

/// Bir girdi kutusunu sağ tık menüsüyle sarar (`ui.add(WithMenu(w, lang))`).
pub struct WithMenu<W>(pub W, pub Lang);

impl<W: Widget> Widget for WithMenu<W> {
    fn ui(self, ui: &mut Ui) -> Response {
        ui.add(self.0).edit_menu(self.1)
    }
}

impl<'a> WithMenu<egui::DragValue<'a>> {
    pub fn suffix(self, s: &'static str) -> Self {
        WithMenu(self.0.suffix(s), self.1)
    }
}

/// Geliştirme: `SEISMIRA_CLIPTEST=1` panoya bilinen metni yazar, ~1 s sonra
/// yapıştırma ister ve gelen metni günlüğe yazar (Wayland panosu denemesi).
pub fn self_test(ctx: &egui::Context) {
    use std::sync::atomic::{AtomicU32, Ordering};
    static FRAME: AtomicU32 = AtomicU32::new(0);
    if std::env::var("SEISMIRA_CLIPTEST").as_deref() != Ok("1") {
        return;
    }
    let n = FRAME.fetch_add(1, Ordering::Relaxed);
    ctx.request_repaint_after(std::time::Duration::from_millis(30));
    ctx.input(|i| {
        for e in &i.raw.events {
            match e {
                egui::Event::Paste(t) => log::info!("PANO yapıştırma: {t:?} (kare {n})"),
                egui::Event::Copy => log::info!("PANO Copy olayı (kare {n})"),
                _ => {}
            }
        }
    });
    if n == 40 {
        log::info!("PANO yazılıyor");
        ctx.copy_text("seismira-pano-denemesi".into());
    }
    if n == 80 {
        log::info!("PANO yapıştırma isteniyor");
        ctx.send_viewport_cmd(ViewportCommand::RequestPaste);
    }
    if n == 140 {
        ctx.send_viewport_cmd(ViewportCommand::Close);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::kittest::Queryable;

    /// Sayı kutusunda sağ tık menüsü açılır; "Tümünü seç" kutuyu düzenleme
    /// kipine alır ve odak verir.
    #[test]
    fn sag_tik_menusu() {
        let lang = Lang::Tr;
        let mut h = egui_kittest::Harness::builder()
            .with_size([300.0, 200.0])
            .with_context_setup(move |ctx| {
                crate::fonts::install(ctx, &crate::paths::assets_dir(), lang);
            })
            .build_ui_state(
                move |ui, v: &mut f64| {
                    let l = ui.label("Büyüklük").id;
                    ui.add(WithMenu(egui::DragValue::new(v), lang))
                        .labelled_by(l);
                },
                7.5f64,
            );
        h.run();
        h.get_by_role(egui::accesskit::Role::SpinButton)
            .click_secondary();
        h.run();
        h.run();
        for k in ["edit-cut", "edit-copy", "edit-paste", "edit-select-all"] {
            assert!(h.query_by_label_contains(&lang.t(k)).is_some(), "{k} yok");
        }
        h.get_by_label_contains(&lang.t("edit-select-all")).click();
        h.run();
        h.run();
        let focused = h.ctx.memory(|m| m.focused());
        assert!(focused.is_some(), "odak yok");
        // Menü kapandı.
        assert!(h.query_by_label_contains(&lang.t("edit-copy")).is_none());
    }

    fn harness(lang: Lang) -> egui_kittest::Harness<'static, f64> {
        egui_kittest::Harness::builder()
            .with_size([300.0, 200.0])
            .with_context_setup(move |ctx| {
                crate::fonts::install(ctx, &crate::paths::assets_dir(), lang);
            })
            .build_ui_state(
                move |ui, v: &mut f64| {
                    let l = ui.label("Büyüklük").id;
                    ui.add(WithMenu(
                        egui::DragValue::new(v)
                            .custom_formatter(move |v, _| lang.num(v, 1))
                            .custom_parser(|s| s.trim().replace(',', ".").parse().ok()),
                        lang,
                    ))
                    .labelled_by(l);
                    let _ = ui.button("başka");
                },
                7.5f64,
            )
    }

    fn copied(h: &egui_kittest::Harness<'static, f64>) -> Option<String> {
        h.output()
            .platform_output
            .commands
            .iter()
            .find_map(|c| match c {
                egui::OutputCommand::CopyText(t) => Some(t.clone()),
                _ => None,
            })
    }

    /// Kopyala: platformun RequestCopy karşılığı Copy olayı gelince değer
    /// panoya yazılır.
    #[test]
    fn kopyala_menuden() {
        let lang = Lang::Tr;
        let mut h = harness(lang);
        h.run();
        h.get_by_role(egui::accesskit::Role::SpinButton)
            .click_secondary();
        h.run();
        h.run();
        h.get_by_label_contains(&lang.t("edit-copy")).click();
        h.run();
        // Entegrasyon RequestCopy'yi bir sonraki karede Copy olayına çevirir.
        h.event(egui::Event::Copy);
        let mut got = None;
        for _ in 0..4 {
            h.step();
            got = got.or_else(|| copied(&h));
        }
        assert_eq!(got.as_deref(), Some("7,5"));
    }

    /// Yapıştır: Paste olayı tüm metnin yerine geçer, Enter ile değer olur.
    #[test]
    fn yapistir_menuden() {
        let lang = Lang::Tr;
        let mut h = harness(lang);
        h.run();
        h.get_by_role(egui::accesskit::Role::SpinButton)
            .click_secondary();
        h.run();
        h.run();
        h.get_by_label_contains(&lang.t("edit-paste")).click();
        h.run();
        h.event(egui::Event::Paste("6,8".into()));
        h.run();
        h.key_press(egui::Key::Enter);
        h.run();
        assert!((*h.state() - 6.8).abs() < 1e-9, "{}", h.state());
    }

    fn press(h: &mut egui_kittest::Harness<'_>, pos: Pos2, button: PointerButton, pressed: bool) {
        h.event(Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
        h.run();
    }

    fn copied_text(h: &egui_kittest::Harness<'_>) -> Option<String> {
        h.output()
            .platform_output
            .commands
            .iter()
            .find_map(|c| match c {
                OutputCommand::CopyText(t) => Some(t.clone()),
                _ => None,
            })
    }

    /// Etikette fareyle seçilen metne sağ tık: seçim bozulmaz, pano
    /// değişmez, menü açılır; "Kopyala" seçili metni panoya yazar. Seçim
    /// yokken sağ tık menü açmaz. Etiket, bildirim satırı gibi tıklanabilir
    /// bir çerçevenin içinde (seçim yine çalışmalı).
    #[test]
    fn etiket_secimi_sag_tik() {
        let lang = Lang::Tr;
        let mut h = egui_kittest::Harness::builder()
            .with_size([400.0, 200.0])
            .with_context_setup(move |ctx| {
                crate::fonts::install(ctx, &crate::paths::assets_dir(), lang);
                install(ctx);
            })
            .build_ui(|ui| {
                let r = egui::Frame::group(ui.style())
                    .show(ui, |ui| {
                        ui.add(egui::Label::new("Merkez üssü İzmit").wrap());
                    })
                    .response
                    .interact(egui::Sense::click());
                let _ = r.clicked();
                let _ = ui.button("başka");
            });
        h.run();
        let r = h.get_by_label("Merkez üssü İzmit").rect();
        let (a, b) = (r.left_center() + egui::vec2(1.0, 0.0), r.right_center());

        // Seçim yokken sağ tık: menü yok.
        press(&mut h, a, PointerButton::Secondary, true);
        press(&mut h, a, PointerButton::Secondary, false);
        assert!(h.query_by_label_contains(&lang.t("edit-copy")).is_none());

        // Sürükleyerek tümünü seç.
        h.event(Event::PointerMoved(a));
        h.run();
        press(&mut h, a, PointerButton::Primary, true);
        h.event(Event::PointerMoved(b));
        h.run();
        h.event(Event::PointerMoved(b + egui::vec2(20.0, 0.0)));
        h.run();
        press(
            &mut h,
            b + egui::vec2(20.0, 0.0),
            PointerButton::Primary,
            false,
        );

        // Sağ tık: pano yazılmaz, menü açılır.
        h.event(Event::PointerMoved(r.center()));
        h.run();
        h.event(Event::PointerButton {
            pos: r.center(),
            button: PointerButton::Secondary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        });
        h.step();
        assert_eq!(copied_text(&h), None, "sağ tık panoya yazmamalı");
        h.run();
        press(&mut h, r.center(), PointerButton::Secondary, false);
        assert!(
            h.query_by_label_contains(&lang.t("edit-copy")).is_some(),
            "menü açılmadı"
        );
        h.get_by_label_contains(&lang.t("edit-copy")).click();
        let mut got = None;
        for _ in 0..3 {
            h.step();
            got = got.or_else(|| copied_text(&h));
        }
        assert_eq!(got.as_deref(), Some("Merkez üssü İzmit"));
        h.run();
        assert!(h.query_by_label_contains(&lang.t("edit-copy")).is_none());
    }
}
