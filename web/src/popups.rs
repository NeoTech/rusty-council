//! Lists and forms. The server says what is in them; this only draws them.

use crate::theme;
use eframe::egui::{self, RichText, Ui};
use protocol::{Button, Form, FormAction, Row, Sheet, ToServer, Tone};

/// An open form and what has been typed into it.
pub struct Filling {
    pub form: Form,
    pub values: Vec<String>,
}

impl Filling {
    pub fn new(form: Form) -> Filling {
        let values = form.values.clone();
        Filling { form, values }
    }
}

/// A button that was pressed, to be run or first asked about.
fn buttons(ui: &mut Ui, all: &[Button], pressed: &mut Option<Button>) {
    for button in all {
        if ui.button(&button.label).clicked() {
            *pressed = Some(button.clone());
        }
    }
}

/// The size a pop-up may take.
fn room(ctx: &egui::Context, wanted: f32) -> (f32, f32) {
    let screen = ctx.content_rect();
    (wanted.min(screen.width() - 80.0), screen.height() - 180.0)
}

fn heading(ui: &mut Ui, title: &str) -> bool {
    let mut closed = false;
    ui.horizontal(|ui| {
        ui.label(RichText::new(title).heading());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| closed = ui.button("Close").clicked());
    });
    ui.add_space(2.0);
    ui.separator();
    ui.add_space(4.0);
    closed
}

/// True to close it.
pub fn sheet(ctx: &egui::Context, sheet: &Sheet, pressed: &mut Option<Button>) -> bool {
    let (width, height) = room(ctx, 720.0);
    let modal = egui::Modal::new(egui::Id::unique("sheet")).frame(theme::dialog()).show(ctx, |ui| {
        ui.set_width(width);
        let closed = heading(ui, &sheet.title);
        let scroll = egui::ScrollArea::vertical().max_height(height).min_scrolled_height(height).auto_shrink([false, true]);
        scroll.show(ui, |ui| {
            for (n, row) in sheet.rows.iter().enumerate() {
                ui.push_id(n, |ui| match row {
                    Row::Heading(text) => {
                        ui.add_space(6.0);
                        ui.label(RichText::new(text).color(theme::ACCENT).strong());
                    }
                    Row::Text(text, tone) => {
                        ui.label(RichText::new(text).color(theme::tone(*tone)));
                    }
                    Row::Copy(text) => {
                        theme::card(theme::TERMINAL).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.add(egui::Label::new(RichText::new(text).monospace().color(theme::ACCENT)).wrap());
                        });
                        if ui.button("Copy").clicked() {
                            ui.ctx().copy_text(text.clone());
                        }
                    }
                    Row::Entry { title, detail, status, tone, buttons: all } => {
                        theme::card(theme::RAISED.gamma_multiply(0.6)).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.label(RichText::new(title).strong());
                            if !detail.is_empty() {
                                ui.label(detail);
                            }
                            if !status.is_empty() {
                                ui.label(RichText::new(status).small().color(theme::tone(*tone)));
                            }
                            ui.horizontal_wrapped(|ui| buttons(ui, all, pressed));
                        });
                    }
                    Row::Buttons(all) => {
                        ui.horizontal_wrapped(|ui| buttons(ui, all, pressed));
                    }
                });
            }
        });
        closed
    });
    modal.inner || modal.should_close()
}

/// Returns what to send, and true to close it.
pub fn form(ctx: &egui::Context, filling: &mut Filling, pressed: &mut Option<Button>) -> (Option<ToServer>, bool) {
    let Filling { form, values } = filling;
    let multiline = form.fields.iter().any(|f| f.multiline);
    let (width, height) = room(ctx, if multiline { 860.0 } else { 600.0 });
    let mut action = None;
    let modal = egui::Modal::new(egui::Id::unique("form")).frame(theme::dialog()).show(ctx, |ui| {
        ui.set_width(width);
        let closed = heading(ui, &form.title);
        let most = height - 80.0;
        let scroll = egui::ScrollArea::vertical().max_height(most).min_scrolled_height(most).auto_shrink([false, true]);
        scroll.show(ui, |ui| {
            for field in &form.fields {
                let Some(value) = values.get_mut(field.index) else { continue };
                if !field.heading.is_empty() {
                    ui.add_space(4.0);
                    ui.label(RichText::new(&field.heading).strong());
                }
                ui.push_id((form.id, field.index), |ui| {
                    if let Some(text) = &field.check {
                        let mut on = value == "x";
                        if ui.checkbox(&mut on, text).changed() {
                            *value = if on { "x".into() } else { String::new() };
                            action = Some(FormAction::Changed(field.index));
                        }
                        return;
                    }
                    if field.multiline {
                        let edit = egui::TextEdit::multiline(value).code_editor().desired_rows(20).desired_width(f32::INFINITY);
                        ui.add(edit);
                        return;
                    }
                    ui.horizontal(|ui| {
                        let left = egui::Layout::left_to_right(egui::Align::Center);
                        ui.allocate_ui_with_layout(egui::vec2(100.0, 30.0), left, |ui| {
                            ui.set_min_width(100.0);
                            ui.label(RichText::new(&field.label).color(theme::FAINT));
                        });
                        let mut picked = false;
                        if field.typed {
                            let beside = if field.choices.is_empty() { 0.0 } else { 70.0 };
                            let edit = egui::TextEdit::singleline(value).margin(egui::Margin::symmetric(8, 6)).desired_width(ui.available_width() - beside - 20.0);
                            let edited = ui.add(edit);
                            if edited.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                                action = Some(FormAction::Save);
                            }
                            if !field.choices.is_empty() {
                                ui.menu_button("pick", |ui| {
                                    for choice in &field.choices {
                                        if ui.selectable_label(value == choice, choice).clicked() {
                                            value.clone_from(choice);
                                            picked = true;
                                        }
                                    }
                                });
                            }
                        } else {
                            egui::ComboBox::from_id_salt("choice").selected_text(value.as_str()).width(300.0).show_ui(ui, |ui| {
                                for choice in &field.choices {
                                    picked |= ui.selectable_value(value, choice.clone(), choice).changed();
                                }
                            });
                        }
                        if picked {
                            action = Some(FormAction::Changed(field.index));
                        }
                    });
                });
            }
        });
        for (text, tone) in &form.notes {
            let tone = if *tone == Tone::Normal { Tone::Faint } else { *tone };
            ui.label(RichText::new(text).color(theme::tone(tone)));
        }
        ui.separator();
        let mut cancelled = false;
        ui.horizontal_wrapped(|ui| {
            if ui.button(RichText::new(&form.save).color(theme::ACCENT)).clicked() {
                action = Some(FormAction::Save);
            }
            if form.test && ui.button("Test").clicked() {
                action = Some(FormAction::Test);
            }
            buttons(ui, &form.buttons, pressed);
            cancelled = ui.button("Cancel").clicked();
        });
        closed || cancelled
    });
    let message = action.map(|action| ToServer::Form { values: values.clone(), action });
    (message, modal.inner || modal.should_close())
}

/// `Some(true)` for yes, `Some(false)` for no.
pub fn confirm(ctx: &egui::Context, question: &str) -> Option<bool> {
    let modal = egui::Modal::new(egui::Id::unique("confirm")).frame(theme::dialog()).show(ctx, |ui| {
        ui.set_width(360.0);
        ui.label(question);
        ui.separator();
        let mut answer = None;
        ui.horizontal(|ui| {
            if ui.button(RichText::new("Yes").color(theme::BAD)).clicked() {
                answer = Some(true);
            }
            if ui.button("No").clicked() {
                answer = Some(false);
            }
        });
        answer
    });
    modal.inner.or_else(|| modal.should_close().then_some(false))
}
