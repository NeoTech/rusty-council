//! The pop-up that adds a whole team.

use crate::engine::{Engine, Models};
use crate::templates::{self, Entry};
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Paragraph};

pub struct Picker {
    teams: Vec<Entry>,
    /// One past the teams is "design a new one".
    selected: usize,
    plan: usize,
    confirm: bool,
    /// `r` was pressed once: take this team out of the room on the next.
    leaving: bool,
    error: String,
}

pub enum Choice {
    Stay,
    Close,
    /// Let the user describe a team for a model to design.
    Design,
}

impl Picker {
    pub fn new(highlight: Option<&str>) -> Picker {
        let teams = templates::all();
        let selected = teams.iter().position(|e| Some(e.name.as_str()) == highlight).unwrap_or(0);
        Picker { teams, selected, plan: 0, confirm: false, leaving: false, error: String::new() }
    }

    /// The model choices that make sense for the highlighted team.
    fn plans(&self) -> Vec<Models> {
        let saved = self.teams.get(self.selected).is_some_and(|e| e.team.has_models());
        let own = saved.then_some(Models::Saved);
        own.into_iter().chain([Models::Mixed, Models::Default, Models::Cheap]).collect()
    }

    pub fn key(&mut self, key: KeyEvent, engine: &mut Engine) -> Choice {
        if key.code != KeyCode::Delete {
            self.confirm = false;
        }
        if key.code != KeyCode::Char('r') {
            self.leaving = false;
        }
        let count = self.teams.len() + 1;
        let plans = self.plans().len();
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => return Choice::Close,
            KeyCode::Up => (self.selected, self.plan, self.error) = ((self.selected + count - 1) % count, 0, String::new()),
            KeyCode::Down => (self.selected, self.plan, self.error) = ((self.selected + 1) % count, 0, String::new()),
            KeyCode::Left => self.plan = (self.plan + plans - 1) % plans,
            KeyCode::Right => self.plan = (self.plan + 1) % plans,
            KeyCode::Enter => {
                let Some(entry) = self.teams.get(self.selected) else { return Choice::Design };
                match engine.add_team(&entry.name, self.plans()[self.plan % plans]) {
                    Ok(()) => return Choice::Close,
                    Err(e) => self.error = format!("{e:#}"),
                }
            }
            KeyCode::Char('r') => {
                let Some(entry) = self.teams.get(self.selected) else { return Choice::Stay };
                let name = entry.name.clone();
                if !self.leaving {
                    match engine.team_members(&name) {
                        Ok(here) if !here.is_empty() => (self.leaving, self.error) = (true, String::new()),
                        _ => self.error = format!("nobody from '{name}' is here"),
                    }
                } else {
                    self.leaving = false;
                    match engine.remove_team(&name) {
                        Ok(()) => return Choice::Close,
                        Err(e) => self.error = format!("{e:#}"),
                    }
                }
            }
            KeyCode::Delete if self.teams.get(self.selected).is_some_and(|e| e.yours) => {
                if !self.confirm {
                    self.confirm = true;
                } else {
                    self.confirm = false;
                    let name = self.teams[self.selected].name.clone();
                    self.error = templates::remove(&name).err().map(|e| e.to_string()).unwrap_or_default();
                    self.teams = templates::all();
                    self.selected = self.selected.min(self.teams.len());
                }
            }
            _ => {}
        }
        Choice::Stay
    }

    pub fn draw(&self, f: &mut Frame, screen: Rect, engine: &Engine) {
        let width = screen.width.saturating_sub(4).min(92);
        let room = width.saturating_sub(4) as usize;
        let dim = Style::new().fg(Color::DarkGray);
        let mark = |on: bool| if on { Style::new().add_modifier(Modifier::REVERSED) } else { Style::new() };
        let short = |text: &str, most: usize| text.chars().take(most).collect::<String>();
        let mut lines = Vec::new();
        for (i, e) in self.teams.iter().enumerate() {
            let yours = if e.yours { " (yours)" } else { "" };
            lines.push(Line::from(vec![
                Span::styled(format!(" {:<12}", e.name), mark(i == self.selected).add_modifier(Modifier::BOLD)),
                Span::raw(format!(" {:>2}  ", e.team.members.len())),
                Span::styled(short(&format!("{}{yours}", e.team.description), room.saturating_sub(20)), dim),
            ]));
        }
        lines.push(Line::styled(" + design a new team from a description", mark(self.selected == self.teams.len())));
        lines.push(Line::default());
        let focus;
        if let Some(entry) = self.teams.get(self.selected) {
            let plans = self.plans();
            let plan = plans[self.plan % plans.len()];
            lines.push(Line::from(vec![
                Span::styled(" Models  ", Style::new().add_modifier(Modifier::BOLD)),
                Span::raw(format!("‹ {} ›", engine.describe_models(plan))),
            ]));
            focus = lines.len();
            for seat in &entry.team.members {
                let model = engine.seat_model(seat, plan);
                let taken = engine.members.contains_key(&seat.name);
                let lead = if seat.lead { "*" } else { " " };
                let what = if taken { "already here, skipped" } else { seat.role.as_str() };
                let access = seat.access.iter().filter(|a| ["edit", "run", "web"].contains(&a.as_str()));
                let access: Vec<&str> = access.map(String::as_str).collect();
                let row = format!(" {lead}{:<13}{:<8}{:<13}{what}", seat.name, short(&model, 7), access.join(","));
                lines.push(Line::styled(short(&row, room), if taken { dim } else { Style::new() }));
            }
            lines.push(Line::styled(" * plans and sums up. All can read; the column shows what else.", dim));
            if entry.team.members.iter().any(|s| s.access.iter().any(|a| a == "run")) {
                lines.push(Line::styled(" Running commands means that member can change anything you can.", Style::new().fg(Color::Yellow)));
            }
            let size = entry.team.members.len();
            if size > engine.room.settings.max_parallel {
                let note = format!(" {size} replies per question, {} at a time.", engine.room.settings.max_parallel);
                lines.push(Line::styled(note, Style::new().fg(Color::Yellow)));
            }
        } else {
            focus = lines.len();
            lines.push(Line::styled(" Describe it in your own words and a model proposes the members.", dim));
        }
        if self.confirm {
            lines.push(Line::styled(" Del again to delete this saved team", Style::new().fg(Color::Red)));
        }
        if self.leaving && let Some(entry) = self.teams.get(self.selected) {
            let here = engine.team_members(&entry.name).unwrap_or_default().join(", ");
            for piece in textwrap::wrap(&format!("r again to remove from this room: {here}"), room) {
                lines.push(Line::styled(format!(" {piece}"), Style::new().fg(Color::Red)));
            }
        }
        for piece in textwrap::wrap(&self.error, room) {
            lines.push(Line::styled(format!(" {piece}"), Style::new().fg(Color::Red)));
        }
        lines.push(Line::default());
        lines.push(Line::styled(" ↑↓ team · ←→ models · Enter add · r remove from room · Del delete yours · Esc", dim));
        let height = (lines.len() as u16 + 2).min(screen.height);
        let area = Rect {
            x: screen.x + (screen.width.saturating_sub(width)) / 2,
            y: screen.y + (screen.height.saturating_sub(height)) / 2,
            width,
            height,
        };
        // In a short window keep the highlighted team's start on screen.
        let scroll = (self.selected.min(focus) as u16).saturating_sub(height.saturating_sub(4));
        f.render_widget(Clear, area);
        f.render_widget(Paragraph::new(lines).scroll((scroll, 0)).block(Block::bordered().title(" Add a team ")), area);
    }
}
