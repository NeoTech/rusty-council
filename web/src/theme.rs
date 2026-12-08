//! Colours, spacing and shapes in one place: what a stylesheet would hold.

use eframe::egui::{self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke, TextStyle};
use protocol::Tone;

pub const BACKGROUND: Color32 = Color32::from_rgb(15, 18, 22);
pub const SURFACE: Color32 = Color32::from_rgb(23, 27, 33);
pub const RAISED: Color32 = Color32::from_rgb(32, 38, 46);
pub const LINE: Color32 = Color32::from_rgb(44, 51, 61);
pub const TERMINAL: Color32 = Color32::from_rgb(11, 13, 16);
pub const TEXT: Color32 = Color32::from_rgb(214, 220, 228);
pub const FAINT: Color32 = Color32::from_rgb(125, 135, 150);
pub const ACCENT: Color32 = Color32::from_rgb(94, 214, 190);
pub const GOOD: Color32 = Color32::from_rgb(152, 195, 121);
pub const WARN: Color32 = Color32::from_rgb(229, 192, 123);
pub const BAD: Color32 = Color32::from_rgb(240, 113, 120);

/// A speaker's colour, from the number the server gives each name.
pub fn member(index: u8) -> Color32 {
    const ALL: [Color32; 6] = [
        Color32::from_rgb(137, 221, 255),
        Color32::from_rgb(199, 146, 234),
        Color32::from_rgb(255, 203, 107),
        Color32::from_rgb(195, 232, 141),
        Color32::from_rgb(130, 170, 255),
        Color32::from_rgb(247, 140, 108),
    ];
    ALL[usize::from(index) % ALL.len()]
}

pub fn tone(tone: Tone) -> Color32 {
    match tone {
        Tone::Normal => TEXT,
        Tone::Faint => FAINT,
        Tone::Good => GOOD,
        Tone::Warn => WARN,
        Tone::Bad => BAD,
    }
}

pub fn apply(ctx: &egui::Context) {
    // The monospace font has arrows, ticks and lines the others lack.
    let mut fonts = FontDefinitions::default();
    let mono: Vec<String> = fonts.families.get(&FontFamily::Monospace).cloned().unwrap_or_default();
    let missing = |name: &String, fonts: &FontDefinitions| {
        let known: Option<&std::sync::Arc<FontData>> = fonts.font_data.get(name);
        known.is_some() && !fonts.families.get(&FontFamily::Proportional).is_some_and(|all| all.contains(name))
    };
    for name in mono {
        if missing(&name, &fonts) {
            fonts.families.entry(FontFamily::Proportional).or_default().push(name);
        }
    }
    ctx.set_fonts(fonts);

    let mut visuals = egui::Visuals::dark();
    visuals.override_text_color = Some(TEXT);
    visuals.panel_fill = BACKGROUND;
    visuals.window_fill = SURFACE;
    visuals.extreme_bg_color = TERMINAL;
    visuals.selection.bg_fill = ACCENT.gamma_multiply(0.35);
    visuals.selection.stroke = Stroke::new(1.0, ACCENT);
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
    visuals.widgets.inactive.weak_bg_fill = RAISED;
    visuals.widgets.inactive.bg_fill = RAISED;
    visuals.widgets.hovered.weak_bg_fill = LINE;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT);
    for widget in [
        &mut visuals.widgets.inactive,
        &mut visuals.widgets.hovered,
        &mut visuals.widgets.active,
        &mut visuals.widgets.noninteractive,
    ] {
        widget.corner_radius = CornerRadius::same(7);
    }
    ctx.set_theme(egui::Theme::Dark);
    ctx.set_visuals_of(egui::Theme::Dark, visuals);
    ctx.all_styles_mut(|style| {
        style.spacing.item_spacing = egui::vec2(10.0, 8.0);
        style.spacing.button_padding = egui::vec2(14.0, 6.0);
        style.spacing.interact_size.y = 30.0;
        style.spacing.icon_spacing = 8.0;
        style.text_styles.insert(TextStyle::Heading, FontId::proportional(20.0));
        style.text_styles.insert(TextStyle::Body, FontId::proportional(14.5));
        style.text_styles.insert(TextStyle::Button, FontId::proportional(13.5));
        style.text_styles.insert(TextStyle::Small, FontId::proportional(11.5));
    });
}

/// Space inside a card, and so the indent of text that sits between cards.
pub const CARD: i8 = 14;

/// A rounded block, as behind a chat message or a list entry.
pub fn card(fill: Color32) -> egui::Frame {
    egui::Frame::new().fill(fill).corner_radius(CornerRadius::same(10)).inner_margin(egui::Margin::symmetric(CARD, 11))
}

/// One region of the window, held off its edges.
pub fn region() -> egui::Frame {
    egui::Frame::new().fill(BACKGROUND).inner_margin(egui::Margin::symmetric(18, 14))
}

/// The box of a pop-up.
pub fn dialog() -> egui::Frame {
    let outline = Stroke::new(1.0, LINE);
    egui::Frame::new().fill(SURFACE).stroke(outline).corner_radius(CornerRadius::same(14)).inner_margin(egui::Margin::same(22))
}
