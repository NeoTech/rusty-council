//! Panels: programs you can open beside the chat, and the pop-up that lists
//! them.
//!
//! They are defined in your own config folder, never in a room, because each
//! one is a command that runs with your rights.

use anyhow::{Context, Result, bail};
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Paragraph};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// Letters that can follow Ctrl as the panel key; council uses the others.
pub const KEYS: [char; 6] = ['g', 'a', 'b', 'p', 't', 'w'];

/// Where a panel sits: a column right of the chat, or a row under it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Place {
    Right,
    Below,
}

/// What members may do with a panel through their tools.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Access {
    #[default]
    Type,
    See,
    Off,
}

pub const ACCESS: [(&str, Access); 3] = [("see and type", Access::Type), ("see only", Access::See), ("off", Access::Off)];

/// Programs where typing means running anything.
pub fn runs_anything(command: &str) -> bool {
    const PROGRAMS: [&str; 15] =
        ["bash", "sh", "zsh", "fish", "pwsh", "cmd", "tmux", "screen", "ssh", "vim", "nvim", "emacs", "python", "python3", "node"];
    let words = crate::extras::split_words(command);
    let name = words.first().and_then(|w| w.rsplit(['/', '\\']).next()).unwrap_or_default();
    // An interpreter given a script runs that script, not what is typed.
    let interpreter = ["python", "python3", "node"].contains(&name);
    PROGRAMS.contains(&name.trim_end_matches(".exe")) && !(interpreter && words.len() > 1)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Def {
    /// Program and arguments. No shell: use `bash -c '...'` for one.
    pub command: String,
    /// What it shows; members are told while it is open.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// Where you moved it; until then it depends on the window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<Place>,
    /// Columns when on the right, rows when below; 0 until you resize it.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub width: u16,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub height: u16,
    #[serde(default, skip_serializing_if = "is_default")]
    pub council: Access,
}

fn is_default(a: &Access) -> bool {
    *a == Access::default()
}

fn is_zero(n: &u16) -> bool {
    *n == 0
}

impl Def {
    pub fn validate(&self) -> Result<()> {
        if crate::extras::split_words(&self.command).is_empty() {
            bail!("enter the command, like `htop` or `python3 dashboard.py`");
        }
        Ok(())
    }

    pub fn status(&self) -> String {
        let program = crate::extras::split_words(&self.command).into_iter().next().unwrap_or_default();
        // A path like ./dash.sh is looked up where the panel runs.
        if program.contains(std::path::is_separator) && !std::path::Path::new(&program).is_absolute() {
            return format!("{program}, from the work folder");
        }
        match crate::os::find(&program) {
            Some(_) => format!("{program} found"),
            None => format!("{program} not on your PATH"),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(default)]
pub struct Panels {
    /// With Ctrl, the key that controls panels.
    pub key: char,
    pub panels: BTreeMap<String, Def>,
}

impl Default for Panels {
    fn default() -> Panels {
        Panels { key: KEYS[0], panels: BTreeMap::new() }
    }
}

impl Panels {
    /// "Ctrl-G".
    pub fn key_name(&self) -> String {
        format!("Ctrl-{}", self.key.to_ascii_uppercase())
    }
}

fn path() -> Result<PathBuf> {
    Ok(crate::config::connections_path()?.with_file_name("panels.toml"))
}

pub fn load() -> Result<Panels> {
    let path = path()?;
    if !path.exists() {
        return Ok(Panels::default());
    }
    let text = std::fs::read_to_string(&path)?;
    let mut found: Panels = toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
    if !KEYS.contains(&found.key) {
        found.key = KEYS[0];
    }
    Ok(found)
}

pub fn save(panels: &Panels) -> Result<()> {
    let path = path()?;
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let header = "# Programs that can be opened beside the chat. Manage with /panel.\n\n";
    let body = toml::to_string(panels)?;
    std::fs::write(&path, format!("{header}{body}")).with_context(|| format!("writing {}", path.display()))
}

#[derive(Clone, Copy, PartialEq)]
pub enum State {
    Off,
    Running,
    Exited,
}

pub struct Row {
    pub name: String,
    pub command: String,
    pub state: State,
    pub council: Access,
}

pub enum Choice {
    Stay,
    Close,
    /// Show this panel, starting it if needed.
    Open(String),
    Stop(String),
    /// Open the form for this panel, or a new one.
    Edit(Option<String>),
    Delete(String),
}

/// The `/panel` pop-up.
#[derive(Default)]
pub struct Chooser {
    selected: usize,
    delete: bool,
    /// Said once before a program is started where members can change files.
    pub warning: Option<(String, String)>,
}

impl Chooser {
    /// Open with this row picked.
    pub fn at(selected: usize) -> Chooser {
        Chooser { selected, ..Chooser::default() }
    }

    pub fn key(&mut self, key: KeyEvent, rows: &[Row]) -> Choice {
        let count = rows.len() + 1;
        self.selected = self.selected.min(count - 1);
        let current = rows.get(self.selected);
        if key.code != KeyCode::Delete {
            self.delete = false;
        }
        if key.code != KeyCode::Enter {
            self.warning = None;
        }
        match (key.code, current) {
            (KeyCode::Esc | KeyCode::Char('q'), _) => return Choice::Close,
            (KeyCode::Up, _) => self.selected = (self.selected + count - 1) % count,
            (KeyCode::Down, _) => self.selected = (self.selected + 1) % count,
            (KeyCode::Enter, Some(row)) => return Choice::Open(row.name.clone()),
            (KeyCode::Enter, None) | (KeyCode::Char('n'), _) => return Choice::Edit(None),
            (KeyCode::Char('e'), Some(row)) => return Choice::Edit(Some(row.name.clone())),
            (KeyCode::Char('x'), Some(row)) if row.state != State::Off => return Choice::Stop(row.name.clone()),
            (KeyCode::Delete, Some(row)) if self.delete => {
                self.delete = false;
                return Choice::Delete(row.name.clone());
            }
            (KeyCode::Delete, Some(_)) => self.delete = true,
            _ => {}
        }
        Choice::Stay
    }

    pub fn draw(&self, f: &mut Frame, screen: Rect, rows: &[Row]) {
        let width = screen.width.saturating_sub(4).min(76);
        let inner = width.saturating_sub(4) as usize;
        let dim = Style::new().fg(Color::DarkGray);
        let mark = |at: usize| {
            if at == self.selected.min(rows.len()) { Style::new().add_modifier(Modifier::REVERSED) } else { Style::new() }
        };
        let mut lines = Vec::new();
        if rows.is_empty() {
            lines.push(Line::styled(" A panel is any terminal program, shown beside the chat.", dim));
        }
        for (at, row) in rows.iter().enumerate() {
            let (dot, color) = match row.state {
                State::Running => ("●", Color::Green),
                State::Exited => ("✗", Color::Red),
                State::Off => ("○", Color::DarkGray),
            };
            let shared = match row.council {
                Access::Type => "",
                Access::See => " (see only)",
                Access::Off => " (not shared)",
            };
            let command: String = row.command.chars().take(inner.saturating_sub(18 + shared.len())).collect();
            lines.push(Line::from(vec![
                Span::styled(format!(" {dot} "), Style::new().fg(color)),
                Span::styled(format!("{:<14}", row.name), mark(at).add_modifier(Modifier::BOLD)),
                Span::styled(format!(" {command}"), dim),
                Span::styled(shared, Style::new().fg(Color::Yellow)),
            ]));
        }
        lines.push(Line::styled(" + add a panel", mark(rows.len())));
        lines.push(Line::default());
        if let Some((_, warning)) = &self.warning {
            for piece in textwrap::wrap(warning, inner) {
                lines.push(Line::styled(format!(" {piece}"), Style::new().fg(Color::Yellow)));
            }
        }
        if self.delete && let Some(row) = rows.get(self.selected) {
            lines.push(Line::styled(format!(" Del again to remove {}", row.name), Style::new().fg(Color::Red)));
        }
        lines.push(Line::styled(" ↑↓ · Enter open · x stop · e edit · n new · Del remove · Esc", dim));
        let height = (lines.len() as u16 + 2).min(screen.height);
        let area = Rect {
            x: screen.x + (screen.width.saturating_sub(width)) / 2,
            y: screen.y + (screen.height.saturating_sub(height)) / 2,
            width,
            height,
        };
        let scroll = (self.selected as u16 + 3).saturating_sub(height.saturating_sub(2));
        f.render_widget(Clear, area);
        f.render_widget(Paragraph::new(lines).scroll((scroll, 0)).block(Block::bordered().title(" Panels ")), area);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saved_form_reads_back() {
        let mut all = Panels::default();
        all.panels.insert("top".into(), Def { command: "htop -d 10".into(), ..Def::default() });
        let text = toml::to_string(&all).unwrap();
        assert!(!text.contains("width"));
        let again: Panels = toml::from_str(&text).unwrap();
        assert_eq!((again.key, again.panels["top"].command.as_str()), ('g', "htop -d 10"));
        assert!(Def::default().validate().is_err());
        assert!(!text.contains("council") && again.panels["top"].council == Access::Type);
        assert!(runs_anything("/bin/bash -l") && runs_anything("vim notes") && runs_anything("python3"));
        assert!(!runs_anything("python3 dash.py") && !runs_anything("htop"));
    }
}
