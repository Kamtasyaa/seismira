//! Right-click menu in text and number boxes: Cut / Copy / Paste / Select all
//! (user request 2026-11-27). Ctrl+C / Ctrl+X / Ctrl+V work through eframe's
//! `clipboard` feature; the menu uses the same path: the box is given focus and
//! a cut / copy / paste request is sent to the platform
//! ([`egui::ViewportCommand::RequestCopy`] etc.), and the event reaches the
//! focused box in the next frame. Without a selection, Cut / Copy take the
//! whole text and Paste replaces the whole text (the expected behaviour in a
//! number box); with a selection, only the selection.
//!
//! There is also a right-click menu for text selected with the mouse in labels
//! (panels, notifications, cards, windows) ([`SelectionMenu`], user request
//! 2026-12-03: "harita hariç her yerde", everywhere except the map). In
//! read-only text Cut and Paste are greyed out.

use crate::i18n::Lang;
use eframe::egui::{self, Response, Ui, ViewportCommand, Widget};
use egui::text::{CCursor, CCursorRange};
use egui::text_selection::LabelSelectionState;
use egui::{Event, OutputCommand, PointerButton, Pos2, Rect};

/// Selects everything if there is no selection in the text state of the box;
/// gives it focus.
fn prepare(ctx: &egui::Context, id: egui::Id, select_all: bool) {
    let mut st = egui::TextEdit::load_state(ctx, id).unwrap_or_default();
    let has_selection = st
        .cursor
        .char_range()
        .is_some_and(|r| r.primary.index != r.secondary.index);
    if select_all || !has_selection {
        // The end is clamped to the text length by egui (CursorRange::range).
        st.cursor.set_char_range(Some(CCursorRange::two(
            CCursor::new(0),
            CCursor::new(usize::MAX / 4),
        )));
        st.store(ctx, id);
    }
    ctx.memory_mut(|m| m.request_focus(id));
}

pub trait EditMenu {
    /// Adds the right-click menu.
    fn edit_menu(self, lang: Lang) -> Self;
}

impl EditMenu for Response {
    fn edit_menu(self, lang: Lang) -> Self {
        let (ctx, id, enabled) = (self.ctx.clone(), self.id, self.enabled());
        if !enabled {
            return self;
        }
        // Here a right click opens the box's own menu (not the label selection
        // menu).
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

/// Right-click menu on selected label text.
///
/// In egui, label text can be selected with the mouse and copied with Ctrl+C,
/// but a right click clears the selection (a right press starts a new one) and
/// the selected text cannot be read from outside. This plugin uses two hooks:
/// 1. Input hook: if the right button is pressed while a label selection
///    exists, outside the map and the input boxes, the press (and release) is
///    removed from the input (the selection stays intact) and a `Copy` event is
///    put in its place. egui itself collects the selected text in that frame
///    and produces a command that writes to the clipboard.
/// 2. Output hook: that command is taken before it reaches the clipboard (a
///    right click must not change the clipboard); the text is kept and the menu
///    opens at the cursor position. When "Copy" is chosen the text is written
///    to the clipboard.
#[derive(Default)]
pub struct SelectionMenu {
    /// Map area (last frame). On the map a right click belongs to the map.
    map_rect: Option<Rect>,
    /// Areas of the input boxes that have a right-click menu (last frame).
    edit_rects: Vec<Rect>,
    /// `Copy` was added in this frame: the clipboard command in the output will
    /// be caught.
    capture: Option<Pos2>,
    /// The release of the swallowed press will be swallowed too.
    swallow_release: bool,
    /// Open menu: position and selected text.
    open: Option<(Pos2, String)>,
}

/// Installs the menu plugin (once, at application startup).
pub fn install(ctx: &egui::Context) {
    ctx.add_plugin(SelectionMenu::default());
}

/// In each frame: the map area (there a right click belongs to the map).
pub fn set_map_rect(ctx: &egui::Context, rect: Rect) {
    ctx.with_plugin(|m: &mut SelectionMenu| m.map_rect = Some(rect));
}

impl SelectionMenu {
    fn over_map(&self, ctx: &egui::Context, pos: Pos2) -> bool {
        // The map is in the background layer of the central panel; the cards
        // and windows on top of it are in other layers.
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
}

/// In each frame, while the interface is drawn: shows the open selection menu.
/// NOT in the plugin's `on_end_pass`: drawing interface while the plugin is
/// locked deadlocks in a debug build because of egui's
/// `on_widget_under_pointer` hook.
pub fn frame(ctx: &egui::Context, lang: Lang) {
    let Some((pos, text)) = ctx
        .with_plugin(|m: &mut SelectionMenu| m.open.take())
        .flatten()
    else {
        return;
    };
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
        ctx.with_plugin(|m: &mut SelectionMenu| m.open = Some((pos, text)));
    }
}

/// Wraps an input box with the right-click menu (`ui.add(WithMenu(w, lang))`).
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

/// Development: `SEISMIRA_CLIPTEST=1` writes a known text to the clipboard,
/// requests a paste ~1 s later and logs the text that arrives (Wayland
/// clipboard trial).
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

    /// The right-click menu opens in a number box; "Select all" puts the box in
    /// edit mode and gives it focus.
    #[test]
    fn right_click_menu() {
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
        // The menu closed.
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

    /// Copy: when the Copy event (the platform's answer to RequestCopy)
    /// arrives, the value is written to the clipboard.
    #[test]
    fn copy_from_menu() {
        let lang = Lang::Tr;
        let mut h = harness(lang);
        h.run();
        h.get_by_role(egui::accesskit::Role::SpinButton)
            .click_secondary();
        h.run();
        h.run();
        h.get_by_label_contains(&lang.t("edit-copy")).click();
        h.run();
        // The integration turns RequestCopy into a Copy event in the next
        // frame.
        h.event(egui::Event::Copy);
        let mut got = None;
        for _ in 0..4 {
            h.step();
            got = got.or_else(|| copied(&h));
        }
        assert_eq!(got.as_deref(), Some("7,5"));
    }

    /// Paste: the Paste event replaces the whole text, and with Enter it
    /// becomes the value.
    #[test]
    fn paste_from_menu() {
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

    /// Right click on text selected with the mouse in a label: the selection
    /// stays intact, the clipboard does not change, the menu opens; "Copy"
    /// writes the selected text to the clipboard. Without a selection a right
    /// click opens no menu. The label is inside a clickable frame such as a
    /// notification row (selection must still work).
    #[test]
    fn label_selection_right_click() {
        let lang = Lang::Tr;
        let mut h = egui_kittest::Harness::builder()
            .with_size([400.0, 200.0])
            .with_context_setup(move |ctx| {
                crate::fonts::install(ctx, &crate::paths::assets_dir(), lang);
                install(ctx);
            })
            .build_ui(move |ui| {
                frame(ui.ctx(), lang);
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

        // Right click without a selection: no menu.
        press(&mut h, a, PointerButton::Secondary, true);
        press(&mut h, a, PointerButton::Secondary, false);
        assert!(h.query_by_label_contains(&lang.t("edit-copy")).is_none());

        // Select everything by dragging.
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

        // Right click: nothing is written to the clipboard, the menu opens.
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
