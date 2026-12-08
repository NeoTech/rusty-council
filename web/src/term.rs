//! A terminal drawn by egui: the screen the server sends, painted.

use crate::link::Link;
use crate::theme;
use eframe::egui::{self, Align2, Color32, Event, EventFilter, FontId, Key, Rect, Sense, vec2};
use protocol::ToServer;

pub struct Terminal {
    parser: vt100::Parser,
    /// Size the server was last told.
    told: (u16, u16),
    /// Whether it has the keyboard.
    pub focused: bool,
}

impl Default for Terminal {
    fn default() -> Terminal {
        Terminal { parser: vt100::Parser::new(30, 100, 0), told: (0, 0), focused: false }
    }
}

impl Terminal {
    /// Part of the screen, from the start of it when `full`.
    pub fn process(&mut self, full: bool, rows: u16, columns: u16, bytes: &[u8]) {
        if full {
            self.parser = vt100::Parser::new(rows, columns, 0);
        }
        self.parser.process(bytes);
    }

    /// Tell the server the size again.
    pub fn resize(&mut self) {
        self.told = (0, 0);
    }

    /// Draw it in the space left. `take` gives it the keyboard. True if clicked.
    pub fn show(&mut self, ui: &mut egui::Ui, link: &Link, panel: &str, take: bool) -> bool {
        let font = FontId::monospace(13.0);
        let (wide, high) = ui.fonts_mut(|f| (f.glyph_width(&font, 'M'), f.row_height(&font)));
        let margin = vec2(6.0, 4.0);
        let space = ui.available_size();
        let inside = space - margin * 2.0;
        let size = (((inside.y / high) as u16).max(2), ((inside.x / wide) as u16).max(10));
        let resize = ToServer::Resize { panel: panel.to_string(), rows: size.0, columns: size.1 };
        if size != self.told && link.send(&resize) {
            self.told = size;
        }
        let (rect, _) = ui.allocate_exact_size(space, Sense::hover());
        // Named for the panel, so the keyboard stays with it as tiles move.
        let response = ui.interact(rect, egui::Id::unique(("terminal", panel)), Sense::click());
        if response.clicked() || take {
            response.request_focus();
        }
        let focused = response.has_focus();
        self.focused = focused;
        if focused {
            // Otherwise egui would use these to move between widgets.
            let all = EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: true };
            ui.memory_mut(|m| m.set_focus_lock_filter(response.id, all));
            let screen = self.parser.screen();
            let typed = ui.input(|i| typed(&i.events, screen.application_cursor(), screen.bracketed_paste()));
            if !typed.is_empty() {
                link.send(&ToServer::Input { panel: panel.to_string(), text: typed });
            }
        }

        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 6.0, theme::TERMINAL);
        let screen = self.parser.screen();
        let (rows, columns) = screen.size();
        for row in 0..rows {
            for column in 0..columns {
                let Some(cell) = screen.cell(row, column) else { continue };
                let mut fg = color(cell.fgcolor(), theme::TEXT);
                let mut bg = color(cell.bgcolor(), theme::TERMINAL);
                if cell.inverse() {
                    (fg, bg) = (bg, fg);
                }
                if cell.is_wide_continuation() {
                    continue;
                }
                let at = rect.min + margin + vec2(f32::from(column) * wide, f32::from(row) * high);
                if bg != theme::TERMINAL {
                    let cells = if cell.is_wide() { 2.0 } else { 1.0 };
                    painter.rect_filled(Rect::from_min_size(at, vec2(wide * cells + 0.5, high + 0.5)), 0.0, bg);
                }
                if cell.has_contents() && cell.contents() != " " && !shape(&painter, cell.contents(), at, vec2(wide, high), fg) {
                    painter.text(at, Align2::LEFT_TOP, cell.contents(), font.clone(), fg);
                }
            }
        }
        if !screen.hide_cursor() && focused {
            let (row, column) = screen.cursor_position();
            let at = rect.min + margin + vec2(f32::from(column) * wide, f32::from(row) * high);
            painter.rect_filled(Rect::from_min_size(at, vec2(wide, high)), 0.0, theme::ACCENT.gamma_multiply(0.6));
        }
        if response.has_focus() {
            painter.rect_stroke(rect, 6.0, (1.0, theme::ACCENT), egui::StrokeKind::Inside);
        }
        response.clicked()
    }
}

/// Draw braille and block characters, which graphs are made of. The fonts lack
/// braille, and drawn this way neighbouring blocks meet without seams. False if
/// it is some other character.
fn shape(painter: &egui::Painter, text: &str, at: egui::Pos2, cell: egui::Vec2, color: Color32) -> bool {
    let mut characters = text.chars();
    let (Some(c), None) = (characters.next(), characters.next()) else { return false };
    // Part of the cell, as fractions: left, top, right, bottom.
    let part = |l: f32, t: f32, r: f32, b: f32, color: Color32| {
        let rect = Rect::from_min_max(at + vec2(cell.x * l, cell.y * t), at + vec2(cell.x * r, cell.y * b));
        painter.rect_filled(rect.expand(0.25), 0.0, color);
    };
    match u32::from(c) {
        code @ 0x2800..=0x28ff => {
            let dots = code - 0x2800;
            // Which column and row each bit of the character is.
            let places = [(0, 0), (0, 1), (0, 2), (1, 0), (1, 1), (1, 2), (0, 3), (1, 3)];
            let radius = (cell.x / 6.0).max(0.8);
            for (bit, (column, row)) in places.into_iter().enumerate() {
                if dots & (1 << bit) != 0 {
                    let centre = at + vec2(cell.x * (0.27 + 0.46 * column as f32), cell.y * (0.14 + 0.24 * row as f32));
                    painter.circle_filled(centre, radius, color);
                }
            }
        }
        0x2580 => part(0.0, 0.0, 1.0, 0.5, color),
        // Filled from the bottom, an eighth at a time.
        code @ 0x2581..=0x2588 => part(0.0, 1.0 - (code - 0x2580) as f32 / 8.0, 1.0, 1.0, color),
        // Filled from the left.
        code @ 0x2589..=0x258f => part(0.0, 0.0, (0x2590 - code) as f32 / 8.0, 1.0, color),
        0x2590 => part(0.5, 0.0, 1.0, 1.0, color),
        code @ 0x2591..=0x2593 => part(0.0, 0.0, 1.0, 1.0, color.gamma_multiply((code - 0x2590) as f32 * 0.25)),
        0x2594 => part(0.0, 0.0, 1.0, 0.125, color),
        0x2595 => part(0.875, 0.0, 1.0, 1.0, color),
        code @ 0x2596..=0x259f => {
            // Which quarters: upper left 1, upper right 2, lower left 4, lower right 8.
            let quarters = [4, 8, 1, 13, 9, 7, 11, 2, 6, 14][(code - 0x2596) as usize];
            for (bit, (x, y)) in [(1, (0.0, 0.0)), (2, (0.5, 0.0)), (4, (0.0, 0.5)), (8, (0.5, 0.5))] {
                if quarters & bit != 0 {
                    part(x, y, x + 0.5, y + 0.5, color);
                }
            }
        }
        _ => return false,
    }
    true
}

/// What was typed, as a terminal would send it.
fn typed(events: &[Event], application: bool, bracketed: bool) -> String {
    let arrow = |c: char| if application { format!("\x1bO{c}") } else { format!("\x1b[{c}") };
    let mut out = String::new();
    for event in events {
        match event {
            Event::Text(text) => out.push_str(text),
            Event::Paste(text) => {
                // An escape inside a paste could end the bracket early and type commands.
                let text = text.replace('\x1b', "").replace("\r\n", "\r").replace('\n', "\r");
                match bracketed {
                    true => out.push_str(&format!("\x1b[200~{text}\x1b[201~")),
                    false => out.push_str(&text),
                }
            }
            // The browser turns these into clipboard events.
            Event::Copy => out.push('\x03'),
            Event::Cut => out.push('\x18'),
            Event::Key { key, pressed: true, modifiers, .. } => match key {
                Key::Enter => out.push('\r'),
                Key::Tab if modifiers.shift => out.push_str("\x1b[Z"),
                Key::Tab => out.push('\t'),
                Key::Backspace => out.push('\x7f'),
                Key::Escape => out.push('\x1b'),
                Key::ArrowUp => out.push_str(&arrow('A')),
                Key::ArrowDown => out.push_str(&arrow('B')),
                Key::ArrowRight => out.push_str(&arrow('C')),
                Key::ArrowLeft => out.push_str(&arrow('D')),
                Key::Home => out.push_str(&arrow('H')),
                Key::End => out.push_str(&arrow('F')),
                Key::PageUp => out.push_str("\x1b[5~"),
                Key::PageDown => out.push_str("\x1b[6~"),
                Key::Delete => out.push_str("\x1b[3~"),
                Key::F1 => out.push_str("\x1bOP"),
                Key::F2 => out.push_str("\x1bOQ"),
                Key::F3 => out.push_str("\x1bOR"),
                Key::F4 => out.push_str("\x1bOS"),
                Key::F5 => out.push_str("\x1b[15~"),
                Key::F6 => out.push_str("\x1b[17~"),
                Key::F7 => out.push_str("\x1b[18~"),
                Key::F8 => out.push_str("\x1b[19~"),
                Key::F9 => out.push_str("\x1b[20~"),
                Key::F11 => out.push_str("\x1b[23~"),
                Key::F12 => out.push_str("\x1b[24~"),
                Key::F10 => out.push_str("\x1b[21~"),
                other if modifiers.ctrl => {
                    let name = other.name().as_bytes();
                    if let [letter @ b'A'..=b'Z'] = name {
                        out.push(char::from(letter - b'A' + 1));
                    }
                }
                _ => {}
            },
            _ => {}
        }
    }
    out
}

fn color(color: vt100::Color, default: Color32) -> Color32 {
    const BASIC: [(u8, u8, u8); 16] = [
        (40, 44, 52), (224, 108, 117), (152, 195, 121), (229, 192, 123), (97, 175, 239), (198, 120, 221), (86, 182, 194), (171, 178, 191),
        (92, 99, 112), (240, 135, 143), (176, 216, 146), (240, 210, 150), (130, 195, 250), (218, 150, 238), (120, 210, 220), (230, 233, 240),
    ];
    match color {
        vt100::Color::Default => default,
        vt100::Color::Rgb(r, g, b) => Color32::from_rgb(r, g, b),
        vt100::Color::Idx(n @ 0..=15) => {
            let (r, g, b) = BASIC[usize::from(n)];
            Color32::from_rgb(r, g, b)
        }
        vt100::Color::Idx(n @ 16..=231) => {
            let n = n - 16;
            let level = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
            Color32::from_rgb(level(n / 36), level(n / 6 % 6), level(n % 6))
        }
        vt100::Color::Idx(n) => Color32::from_gray(8 + (n - 232) * 10),
    }
}
