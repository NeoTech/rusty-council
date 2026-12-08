//! The browser screen of `council serve`: the same room as the terminal, drawn
//! by egui. It holds no rules of its own; it shows what the server sends and
//! sends back commands.

mod input;
mod link;
mod markdown;
mod popups;
mod term;
mod theme;

use eframe::egui::{self, Panel, RichText};
use link::{Incoming, Link};
use std::collections::BTreeMap;
use popups::Filling;
use protocol::{Button, Command, Dialog, Kind, Message, Presence, Sheet, State, ToBrowser, ToServer, Tone};
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;

/// Where a member's name starts, past its dot.
const INDENT: f32 = 26.0;

struct Council {
    link: Link,
    /// What is being typed where the key is asked for.
    key: String,
    state: State,
    /// Its messages, each with its text made ready to draw.
    chat: Vec<Message>,
    markdown: egui_commonmark::CommonMarkCache,
    /// The member whose activity is shown instead of the chat.
    watch: Option<String>,
    activity: Vec<(String, Tone)>,
    input: input::Input,
    sheet: Option<Sheet>,
    form: Option<Filling>,
    /// A button waiting for yes or no.
    asking: Option<Button>,
    /// The panel with the keyboard, or the one on show.
    shown: Option<String>,
    /// All open panels side by side.
    tiled: bool,
    terminals: BTreeMap<String, term::Terminal>,
    /// The panel whose terminal has the keyboard.
    keyboard: Option<String>,
    /// Give this one the keyboard when it is next drawn.
    grab: Option<String>,
    below: bool,
    zoom: bool,
    typing: bool,
}

impl Council {
    fn run(&self, command: Command) {
        self.link.send(&ToServer::Run(command));
    }

    fn open(&self, dialog: Dialog) {
        self.run(Command::Open(dialog));
    }

    fn watch(&mut self, name: Option<String>) {
        if self.watch != name {
            self.activity.clear();
            self.watch = name;
            self.link.send(&ToServer::Watch(self.watch.clone()));
        }
    }

    fn receive(&mut self) {
        if self.link.keep() {
            // A new connection knows nothing about this page.
            (self.sheet, self.form, self.asking, self.shown) = (None, None, None, None);
            self.terminals.clear();
            self.tiled = false;
            self.input.menu = None;
            self.typing = false;
            self.link.send(&ToServer::Watch(self.watch.clone()));
        }
        for incoming in self.link.receive() {
            let message = match incoming {
                Incoming::Screen(frame) => {
                    self.screen(&frame);
                    continue;
                }
                Incoming::Message(message) => *message,
            };
            match message {
                ToBrowser::State(state) => {
                    self.terminals.retain(|name, _| state.panels.iter().any(|p| p.name == *name));
                    self.state = state;
                }
                ToBrowser::Chat(mut chat) => {
                    for message in &mut chat {
                        if matches!(message.kind, Kind::You | Kind::Member | Kind::Guest | Kind::Summary) {
                            message.text = markdown::prepare(&message.text);
                        }
                    }
                    self.chat = chat;
                }
                ToBrowser::Activity { name, lines } => {
                    if self.watch.as_ref() == Some(&name) {
                        self.activity = lines;
                    }
                }
                ToBrowser::Menu(menu) => self.input.menu = menu,
                ToBrowser::Sheet(sheet) => self.sheet = sheet,
                ToBrowser::Form(form) => self.form = form.map(Filling::new),
                ToBrowser::SetInput(text) => self.input.set(text),
                ToBrowser::Watch(name) => self.watch(name),
                ToBrowser::Show(panel) => {
                    self.zoom &= panel.is_some();
                    // If a panel had the keyboard, it moves with the choice.
                    if self.keyboard.is_some() {
                        self.grab.clone_from(&panel);
                    }
                    if let Some(terminal) = panel.as_ref().and_then(|n| self.terminals.get_mut(n)) {
                        terminal.resize();
                    }
                    self.shown = panel;
                }
                ToBrowser::MovePanel => self.below = !self.below,
                ToBrowser::ZoomPanel => self.zoom = !self.zoom,
                ToBrowser::Tiled(tiled) => self.tiled = tiled,
            }
        }
    }

    /// A piece of one panel's screen, as `frame` in the server writes it.
    fn screen(&mut self, frame: &[u8]) {
        let [full, r0, r1, c0, c1, length, rest @ ..] = frame else { return };
        let Some((name, bytes)) = rest.split_at_checked(usize::from(*length)) else { return };
        let (rows, columns) = (u16::from_le_bytes([*r0, *r1]), u16::from_le_bytes([*c0, *c1]));
        let terminal = self.terminals.entry(String::from_utf8_lossy(name).into_owned()).or_default();
        terminal.process(*full != 0, rows, columns, bytes);
    }

    /// Shown while there is no connection: the way in is the key.
    fn ask_for_key(&mut self, ui: &mut egui::Ui) {
        let refused = link::has_key();
        egui::Modal::new(egui::Id::unique("key")).frame(theme::dialog()).show(ui.ctx(), |ui| {
            ui.set_width(420.0_f32.min(ui.ctx().content_rect().width() - 40.0));
            ui.label(RichText::new(if refused { "Not connected to council" } else { "Enter the key" }).heading());
            ui.label("`council serve` prints a new key each time it starts.");
            if refused {
                ui.label(RichText::new("Trying again. If council was restarted, enter its new key.").color(theme::WARN));
            }
            ui.add_space(4.0);
            let field = egui::TextEdit::singleline(&mut self.key)
                .password(true)
                .margin(egui::Margin::symmetric(10, 8))
                .hint_text("key, or the whole address")
                .desired_width(f32::INFINITY);
            let field = ui.add(field);
            // Read before taking the focus back, which would hide that Enter left.
            let entered = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if !entered && ui.memory(|m| m.focused().is_none()) {
                field.request_focus();
            }
            let pressed = ui.button(RichText::new("Connect").color(theme::ACCENT)).clicked();
            let key = link::key_from(&self.key);
            if (entered || pressed) && !key.is_empty() {
                self.key.clear();
                // The new address loads the page again, which connects.
                let _ = web_sys::window().map(|w| w.location().set_hash(&key));
            }
        });
    }

    fn title(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("council").heading().color(theme::ACCENT));
            if !self.state.folder.is_empty() {
                ui.label(RichText::new(&self.state.folder).color(theme::FAINT));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if !self.link.open() {
                    ui.label(RichText::new("not connected").color(theme::BAD));
                    return;
                }
                if self.state.busy && ui.button("Stop").clicked() {
                    self.run(Command::Stop);
                }
                let color = if self.state.alarm { theme::BAD } else { theme::FAINT };
                ui.label(RichText::new(&self.state.status).small().color(color));
            });
        });
    }

    fn members(&mut self, ui: &mut egui::Ui) {
        let mut watch = None;
        let mut edit = None;
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            ui.label(RichText::new("MEMBERS").small().color(theme::FAINT));
            ui.spacing_mut().item_spacing.y = 2.0;
            for member in &self.state.members {
                let color = theme::member(member.color);
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let dot = match member.presence {
                        Presence::Working => "●",
                        Presence::Waiting | Presence::Joining => "◌",
                        Presence::Idle => "○",
                    };
                    ui.add_sized([INDENT - ui.spacing().item_spacing.x, 30.0], egui::Label::new(RichText::new(dot).color(color)));
                    let watched = self.watch.as_ref() == Some(&member.name);
                    let name = ui.selectable_label(watched, RichText::new(&member.name).color(color));
                    if name.on_hover_text("what it has been doing").clicked() {
                        watch = Some((!watched).then(|| member.name.clone()));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if member.presence != Presence::Joining && ui.button("edit").clicked() {
                            edit = Some(member.name.clone());
                        }
                    });
                });
                let under = |ui: &mut egui::Ui, text: RichText| {
                    // Close under the name, level with its text.
                    ui.scope(|ui| {
                        ui.spacing_mut().interact_size.y = 0.0;
                        ui.horizontal(|ui| {
                            ui.add_space(INDENT + ui.spacing().button_padding.x);
                            ui.add(egui::Label::new(text.small()).wrap());
                        });
                    });
                };
                under(ui, RichText::new(&member.detail).color(theme::FAINT));
                if !member.doing.is_empty() {
                    under(ui, RichText::new(&member.doing).color(color));
                }
            }
            ui.add_space(14.0);
            ui.spacing_mut().item_spacing.y = 8.0;
            ui.separator();
            ui.add_space(8.0);
            let actions = [
                ("+ new member", Dialog::NewMember),
                ("add a team", Dialog::Teams(None)),
                ("work folder", Dialog::Folder),
                ("panels", Dialog::Panels),
                ("settings", Dialog::Settings),
                ("start over from…", Dialog::Rewind),
            ];
            for (label, dialog) in actions {
                if ui.add_sized([ui.available_width(), 34.0], egui::Button::new(label)).clicked() {
                    self.open(dialog);
                }
            }
        });
        if let Some(name) = watch {
            self.watch(name);
        }
        if let Some(name) = edit {
            self.open(Dialog::EditMember(name));
        }
    }

    fn working(&self, ui: &mut egui::Ui) {
        for working in &self.state.working {
            ui.horizontal(|ui| {
                ui.add(egui::Spinner::new().size(12.0).color(theme::member(working.color)));
                let head = format!("{}  {}", working.name, working.time);
                ui.label(RichText::new(head).color(theme::member(working.color)));
                if !working.quiet.is_empty() {
                    ui.label(RichText::new(&working.quiet).small().color(theme::FAINT));
                }
                ui.add(egui::Label::new(RichText::new(&working.doing).small()).truncate());
            });
        }
    }

    fn activity(&mut self, ui: &mut egui::Ui, name: &str) {
        let mut back = false;
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("Activity of {name}")).strong());
            back = ui.button("Back to chat").clicked();
            if ui.button("Edit member").clicked() {
                self.open(Dialog::EditMember(name.to_string()));
            }
        });
        egui::ScrollArea::vertical().auto_shrink(false).stick_to_bottom(true).show(ui, |ui| {
            for (line, tone) in &self.activity {
                ui.label(RichText::new(line).monospace().color(theme::tone(*tone)));
            }
        });
        if back {
            self.watch(None);
        }
    }

    fn chat(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical().auto_shrink(false).stick_to_bottom(true).show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 10.0;
            for (number, message) in self.chat.iter().enumerate() {
                let name = theme::member(message.color);
                let (fill, who, color) = match message.kind {
                    Kind::You => (theme::RAISED, message.who.clone(), egui::Color32::WHITE),
                    Kind::Guest => (theme::SURFACE, format!("{} · guest", message.who), theme::WARN),
                    Kind::Summary => (theme::SURFACE, format!("{} · summary", message.who), name),
                    Kind::Error => (theme::SURFACE, message.who.clone(), theme::BAD),
                    Kind::Member => (theme::SURFACE, message.who.clone(), name),
                    Kind::Passed => {
                        aside(ui, RichText::new(format!("{} passed", message.who)));
                        continue;
                    }
                    Kind::Info => {
                        // Lists and help are laid out in columns.
                        let text = RichText::new(&message.text);
                        aside(ui, if message.text.contains("  ") { text.monospace() } else { text });
                        continue;
                    }
                };
                theme::card(fill).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(RichText::new(who).strong().color(color));
                    if message.kind == Kind::Error {
                        ui.label(RichText::new(&message.text).color(theme::BAD));
                    } else {
                        ui.push_id(number, |ui| markdown::show(ui, &mut self.markdown, &message.text));
                    }
                    if !message.note.is_empty() {
                        ui.label(RichText::new(&message.note).small().color(theme::FAINT));
                    }
                });
            }
        });
    }

    /// The panel area: a tab for each open panel, then one of them or all.
    fn panels(&mut self, ui: &mut egui::Ui, shown: &str) {
        let tiled = self.tiled && self.state.panels.len() > 1;
        ui.horizontal_wrapped(|ui| {
            for panel in &self.state.panels {
                let on = panel.name == shown;
                if ui.selectable_label(on, RichText::new(&panel.name).strong()).clicked() && !on {
                    self.run(Command::SwitchPanel(panel.name.clone()));
                }
                if !panel.note.is_empty() {
                    ui.label(RichText::new(&panel.note).small().color(theme::tone(panel.tone)));
                }
            }
            if ui.button("+").on_hover_text("open another panel").clicked() {
                self.open(Dialog::Panels);
            }
        });
        ui.horizontal_wrapped(|ui| {
            if ui.button("send screen").on_hover_text("ask the council about what it shows").clicked() {
                self.zoom = false;
                self.input.set("/look ".into());
            }
            if self.state.panels.len() > 1 && ui.button(if tiled { "one at a time" } else { "tile" }).clicked() {
                self.run(Command::TilePanels);
            }
            if !self.zoom && ui.button(if self.below { "move right" } else { "move below" }).clicked() {
                self.below = !self.below;
            }
            if ui.button(if self.zoom { "restore" } else { "zoom" }).clicked() {
                self.zoom = !self.zoom;
            }
            if ui.button("stop").on_hover_text("end the program").clicked() {
                self.run(Command::StopPanel(shown.to_string()));
            }
            if ui.button("hide").clicked() {
                self.run(Command::HidePanel);
            }
        });
        ui.separator();
        if !tiled {
            self.terminal(ui, shown);
            return;
        }
        let area = ui.available_rect_before_wrap();
        ui.allocate_rect(area, egui::Sense::hover());
        let names: Vec<String> = self.state.panels.iter().map(|p| p.name.clone()).collect();
        // About 80 by 24 characters, in points.
        let tiles = protocol::tiles(names.len(), area.width() as u32, area.height() as u32, (640, 384));
        for (name, [x, y, width, height]) in names.iter().zip(tiles) {
            let at = area.min + egui::vec2(x as f32, y as f32);
            let tile = egui::Rect::from_min_size(at, egui::vec2(width as f32, height as f32)).shrink(3.0);
            ui.scope_builder(egui::UiBuilder::new().max_rect(tile), |ui| {
                let color = if name == shown { theme::ACCENT } else { theme::FAINT };
                ui.label(RichText::new(name).small().color(color));
                self.terminal(ui, name);
            });
        }
    }

    fn terminal(&mut self, ui: &mut egui::Ui, name: &str) {
        let take = self.grab.as_deref() == Some(name);
        if take {
            self.grab = None;
        }
        let terminal = self.terminals.entry(name.to_string()).or_default();
        let clicked = terminal.show(ui, &self.link, name, take);
        if terminal.focused {
            self.keyboard = Some(name.to_string());
        }
        if clicked && self.shown.as_deref() != Some(name) {
            self.run(Command::SwitchPanel(name.to_string()));
        }
    }

    fn pop_ups(&mut self, ctx: &egui::Context) {
        let mut pressed = None;
        if let Some(sheet) = &self.sheet
            && popups::sheet(ctx, sheet, &mut pressed)
            && self.form.is_none()
            && self.asking.is_none()
        {
            self.sheet = None;
            self.link.send(&ToServer::Close);
        }
        if let Some(filling) = &mut self.form {
            let (message, close) = popups::form(ctx, filling, &mut pressed);
            if let Some(message) = message {
                self.link.send(&message);
            } else if close && self.asking.is_none() {
                self.form = None;
                self.link.send(&ToServer::Close);
            }
        }
        match pressed {
            Some(button) if button.confirm.is_some() => self.asking = Some(button),
            Some(button) => self.run(button.command),
            None => {}
        }
        if let Some(button) = &self.asking
            && let Some(question) = &button.confirm
            && let Some(yes) = popups::confirm(ctx, question)
        {
            if yes {
                self.run(button.command.clone());
            }
            self.asking = None;
        }
    }
}

/// A line of the chat that is not somebody speaking.
fn aside(ui: &mut egui::Ui, text: RichText) {
    ui.horizontal(|ui| {
        ui.add_space(f32::from(theme::CARD));
        ui.add(egui::Label::new(text.small().color(theme::FAINT)).wrap());
    });
}

impl eframe::App for Council {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        self.receive();
        let ctx = ui.ctx().clone();
        let covered = self.sheet.is_some() || self.form.is_some() || self.asking.is_some();
        let mut escape = false;

        Panel::top("title").frame(theme::region()).show(ui, |ui| self.title(ui));
        if !self.link.open() {
            egui::CentralPanel::default().show(ui, |_| {});
            self.ask_for_key(ui);
            return;
        }

        let shown = self.shown.clone();
        self.keyboard = None;
        let zoomed = self.zoom && shown.is_some();
        if let Some(name) = &shown {
            if zoomed {
                egui::CentralPanel::default().frame(theme::region()).show(ui, |ui| self.panels(ui, name));
            } else {
                let size = ui.available_size();
                // Both can be dragged by their edge. The limits keep the chat usable.
                let panel = if self.below {
                    Panel::bottom("below").default_size(size.y * 0.45).min_size(140.0).max_size((size.y - 220.0).max(140.0))
                } else {
                    Panel::right("right").default_size(size.x * 0.46).min_size(300.0).max_size((size.x - 520.0).max(300.0))
                };
                panel.frame(theme::region()).resizable(true).show(ui, |ui| {
                    // Take the size given, whatever the content: no more and no less.
                    ui.set_min_size(ui.available_size());
                    self.panels(ui, name);
                });
            }
        }
        if !zoomed {
            Panel::left("members").frame(theme::region()).default_size(220.0).show(ui, |ui| self.members(ui));
            Panel::bottom("input").frame(theme::region()).show(ui, |ui| {
                self.working(ui);
                escape = self.input.show(ui, &self.link, !covered);
            });
            egui::CentralPanel::default().frame(theme::region()).show(ui, |ui| match self.watch.clone() {
                Some(name) => self.activity(ui, &name),
                None => self.chat(ui),
            });
        }
        // Members may not type where a human is typing, so say when one is.
        let typing = shown.is_some() && self.keyboard == shown && !covered;
        if typing != self.typing && self.link.send(&ToServer::Typing(typing)) {
            self.typing = typing;
        }
        if escape && !covered {
            match self.watch {
                Some(_) => self.watch(None),
                None => self.run(Command::Stop),
            }
        }
        self.pop_ups(&ctx);
        markdown::open_links(&ctx);
    }
}

#[wasm_bindgen(start)]
pub fn start() {
    let Some(window) = web_sys::window() else { return };
    // A new key pasted into the same tab changes only the part after `#`,
    // which does not load the page again by itself.
    let reload = Closure::<dyn FnMut()>::new(|| {
        let _ = web_sys::window().map(|w| w.location().reload());
    });
    let _ = window.add_event_listener_with_callback("hashchange", reload.as_ref().unchecked_ref());
    reload.forget();
    let canvas = window
        .document()
        .and_then(|d| d.get_element_by_id("council"))
        .and_then(|e| e.dyn_into::<web_sys::HtmlCanvasElement>().ok());
    let Some(canvas) = canvas else { return };
    wasm_bindgen_futures::spawn_local(async move {
        let result = eframe::WebRunner::new()
            .start(
                canvas,
                eframe::WebOptions::default(),
                Box::new(|cc| {
                    theme::apply(&cc.egui_ctx);
                    Ok(Box::new(Council {
                        link: Link::new(cc.egui_ctx.clone()),
                        key: String::new(),
                        state: State::default(),
                        chat: vec![],
                        markdown: Default::default(),
                        watch: None,
                        activity: vec![],
                        input: input::Input::default(),
                        sheet: None,
                        form: None,
                        asking: None,
                        shown: None,
                        tiled: false,
                        terminals: BTreeMap::new(),
                        keyboard: None,
                        grab: None,
                        below: false,
                        zoom: false,
                        typing: false,
                    }))
                }),
            )
            .await;
        if let Err(e) = result {
            web_sys::window().and_then(|w| w.document()).and_then(|d| d.body()).iter().for_each(|body| {
                body.set_text_content(Some(&format!("could not start: {e:?}")));
            });
        }
    });
}
