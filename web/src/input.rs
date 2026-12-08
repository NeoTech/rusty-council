//! The message box and the pop-up above it that offers commands and names.

use crate::link::Link;
use crate::theme;
use eframe::egui::{self, EventFilter, Key, Modifiers, RichText, text::CCursor, text::CCursorRange};
use protocol::{Command, Menu, Suggestion, ToServer};

#[derive(Default)]
pub struct Input {
    pub text: String,
    pub menu: Option<Menu>,
    /// Row picked with the arrows.
    picked: Option<usize>,
    /// Text at which Esc closed the pop-up.
    dismissed: String,
    /// The text the server was last asked about.
    asked: String,
    /// Set when the text was changed from outside the box.
    moved: bool,
}

impl Input {
    pub fn set(&mut self, text: String) {
        self.text = text;
        self.picked = None;
        self.moved = true;
    }

    fn open(&self) -> Option<&Menu> {
        self.menu.as_ref().filter(|m| m.input == self.text && self.dismissed != self.text)
    }

    fn highlighted(&self) -> Option<usize> {
        let menu = self.open()?;
        let at = self.picked.map(|i| i.min(menu.items.len().saturating_sub(1)));
        at.or_else(|| menu.auto.then_some(0)).filter(|_| !menu.items.is_empty())
    }

    fn send(&mut self, line: &str, link: &Link) {
        // Keep what was typed if there is nobody to send it to.
        if link.send(&ToServer::Run(Command::Line(line.to_string()))) {
            self.text.clear();
            self.picked = None;
        }
    }

    fn choose(&mut self, item: &Suggestion, link: &Link) {
        if item.run {
            self.send(item.filled.trim(), link);
        } else {
            self.set(item.filled.clone());
        }
    }

    /// True when Esc was pressed and the box had no use for it.
    pub fn show(&mut self, ui: &mut egui::Ui, link: &Link, free: bool) -> bool {
        let id = egui::Id::unique("message");
        let focused = ui.memory(|m| m.has_focus(id));
        let mut escape = false;
        let mut chosen = None;
        // The keys the pop-up uses are taken before the box sees them.
        if focused {
            let key = |ui: &egui::Ui, key| ui.input_mut(|i| i.consume_key(Modifiers::NONE, key));
            let items = self.open().map_or(0, |m| m.items.len());
            if items > 0 {
                let last = items - 1;
                let at = self.highlighted();
                if key(ui, Key::ArrowUp) {
                    self.picked = Some(at.filter(|i| *i > 0).map_or(last, |i| i - 1));
                }
                if key(ui, Key::ArrowDown) {
                    self.picked = Some(at.filter(|i| *i < last).map_or(0, |i| i + 1));
                }
                let offered = self.open().map(|m| m.items.clone()).unwrap_or_default();
                if key(ui, Key::Tab)
                    && let Some(item) = offered.get(at.unwrap_or(0))
                {
                    self.set(item.filled.clone());
                }
                if let Some(at) = at
                    && key(ui, Key::Enter)
                {
                    chosen = offered.get(at).cloned();
                }
            }
            if key(ui, Key::Enter) && chosen.is_none() && !self.text.trim().is_empty() {
                let line = self.text.clone();
                self.send(&line, link);
            }
            if key(ui, Key::Escape) {
                if self.open().is_some() {
                    // A half-typed command goes; a message or argument stays.
                    if self.text.starts_with('/') && !self.text.contains(' ') {
                        self.text.clear();
                    }
                    self.dismissed.clone_from(&self.text);
                } else {
                    escape = true;
                }
            }
        }
        if let Some(item) = chosen {
            self.choose(&item, link);
        }
        if self.moved {
            let mut state = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
            state.cursor.set_char_range(Some(CCursorRange::one(CCursor::new(self.text.chars().count()))));
            state.store(ui.ctx(), id);
        }
        let hint = "Message the council, @name some of it, or / for commands";
        let edit = egui::TextEdit::singleline(&mut self.text).id(id).hint_text(hint).desired_width(f32::INFINITY);
        let edit = edit.margin(egui::Margin::symmetric(12, 10));
        let field = ui.add(edit);
        // Typing belongs here unless something else was clicked.
        if self.moved || (free && ui.memory(|m| m.focused().is_none())) {
            field.request_focus();
            self.moved = false;
        }
        if field.has_focus() {
            let all = EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true };
            ui.memory_mut(|m| m.set_focus_lock_filter(id, all));
        }
        if field.changed() {
            self.picked = None;
        }
        if self.text != self.asked && link.send(&ToServer::Complete(self.text.clone())) {
            self.asked.clone_from(&self.text);
        }
        self.pop_up(ui, link, field.rect);
        escape
    }

    fn pop_up(&mut self, ui: &mut egui::Ui, link: &Link, field: egui::Rect) {
        let Some(menu) = self.open().cloned() else { return };
        let at = self.highlighted();
        let mut clicked = None;
        let above = field.left_top() - egui::vec2(0.0, 6.0);
        let area = egui::Area::new(egui::Id::unique("suggestions")).order(egui::Order::Foreground);
        area.pivot(egui::Align2::LEFT_BOTTOM).fixed_pos(above).show(ui.ctx(), |ui| {
            egui::Frame::popup(ui.style()).show(ui, |ui| {
                ui.set_width(520.0_f32.min(field.width()));
                ui.label(RichText::new(&menu.usage).small().color(theme::FAINT));
                egui::ScrollArea::vertical().max_height(320.0).auto_shrink([false, true]).show(ui, |ui| {
                    for (n, item) in menu.items.iter().enumerate() {
                        let mut text = egui::text::LayoutJob::default();
                        let font = egui::FontId::proportional(14.0);
                        let format = |color| egui::TextFormat { font_id: font.clone(), color, ..Default::default() };
                        text.append(&item.value, 0.0, format(theme::TEXT));
                        text.append(&item.detail, 12.0, format(theme::FAINT));
                        let row = ui.selectable_label(Some(n) == at, text);
                        if Some(n) == at && self.picked.is_some() {
                            row.scroll_to_me(None);
                        }
                        if row.clicked() {
                            clicked = Some(item.clone());
                        }
                    }
                });
            });
        });
        if let Some(item) = clicked {
            self.choose(&item, link);
            self.moved = true;
        }
    }
}
