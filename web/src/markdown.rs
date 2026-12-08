//! Chat text as markdown. What members and guests write is untrusted, so it
//! fetches nothing by itself, and a link opens only if it is an ordinary one.

use crate::theme;
use eframe::egui::{self, Color32, OutputCommand, Ui};
use egui_commonmark::{CommonMarkCache, CommonMarkViewer};
use pulldown_cmark::{Event, Options, Parser, Tag};

/// Adjust the text before it is drawn: a line break stays a line break, as in a
/// chat, and an image becomes a link to it.
pub fn prepare(text: &str) -> String {
    let options = Options::ENABLE_TABLES | Options::ENABLE_TASKLISTS | Options::ENABLE_STRIKETHROUGH;
    let mut hard = Vec::new();
    let mut images = Vec::new();
    for (event, range) in Parser::new_ext(text, options).into_offset_iter() {
        match event {
            Event::SoftBreak => hard.push(range.start),
            Event::Start(Tag::Image { .. }) if text[range.start..].starts_with('!') => images.push(range.start),
            _ => {}
        }
    }
    let mut out = String::with_capacity(text.len() + hard.len() * 2);
    for (at, c) in text.char_indices() {
        if images.contains(&at) {
            continue;
        }
        // Two spaces before the end of a line break it.
        if hard.contains(&at) {
            out.push_str("  ");
        }
        out.push(c);
    }
    out
}

pub fn show(ui: &mut Ui, cache: &mut CommonMarkCache, text: &str) {
    ui.scope(|ui| {
        // With one colour forced on all text, bold and links would not show.
        let visuals = ui.visuals_mut();
        visuals.override_text_color = None;
        visuals.widgets.noninteractive.fg_stroke.color = theme::TEXT;
        visuals.widgets.active.fg_stroke.color = Color32::WHITE;
        visuals.hyperlink_color = theme::ACCENT;
        // The height of buttons would push list numbers and table rows apart.
        ui.spacing_mut().interact_size.y = 16.0;
        // Link text can say anything; show where it goes.
        ui.style_mut().url_in_tooltip = true;
        CommonMarkViewer::new().show(ui, cache, text);
    });
}

/// Take over the opening of links, which egui would do for any address, a
/// `javascript:` one included, in a way that lets the new page reach this one.
pub fn open_links(ctx: &egui::Context) {
    let mut wanted = Vec::new();
    ctx.output_mut(|output| {
        output.commands.retain(|command| match command {
            OutputCommand::OpenUrl(open) => {
                wanted.push(open.url.clone());
                false
            }
            _ => true,
        });
    });
    for url in wanted {
        let lower = url.to_ascii_lowercase();
        if ["https://", "http://", "mailto:"].iter().any(|scheme| lower.starts_with(scheme))
            && let Some(window) = web_sys::window()
        {
            let _ = window.open_with_url_and_target_and_features(&url, "_blank", "noopener,noreferrer");
        }
    }
}
