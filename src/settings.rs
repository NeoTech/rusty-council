//! The settings screen: model connections, your tools, panels and guest access.

use crate::engine::Engine;
use crate::guests::Access;
use crate::providers;
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Paragraph};

struct Row {
    name: String,
    target: String,
    status: String,
}

#[derive(Clone, PartialEq)]
enum Item {
    Connection(String),
    AddConnection,
    Tool(String),
    AddTool,
    Guests,
    Panel(String),
    AddPanel,
    PanelKey,
}

pub struct Screen {
    panels: Vec<Row>,
    panel_key: String,
    connections: Vec<Row>,
    tools: Vec<Row>,
    selected: usize,
    confirm: bool,
    error: String,
    guests: String,
}

pub enum Choice {
    Stay,
    Close,
    /// Open the form for this connection, or a new one.
    Open(Option<String>),
    /// Likewise for a command-line tool or MCP server.
    OpenTool(Option<String>),
    GuestAccess,
    /// Likewise for a panel.
    OpenPanel(Option<String>),
}

impl Screen {
    pub fn new(engine: &Engine) -> Screen {
        let mut panel = Screen {
            panels: vec![],
            panel_key: String::new(),
            connections: vec![],
            tools: vec![],
            selected: 0,
            confirm: false,
            error: String::new(),
            guests: String::new(),
        };
        panel.refresh(engine);
        panel
    }

    /// Re-read everything and check it.
    pub fn refresh(&mut self, engine: &Engine) {
        self.connections = engine
            .room
            .providers
            .iter()
            .map(|(name, p)| Row {
                name: name.clone(),
                target: p.base_url.clone().unwrap_or_else(|| format!("{} CLI", p.binary())),
                status: providers::status(p),
            })
            .collect();
        self.tools = engine
            .room
            .extras
            .iter()
            .map(|(name, e)| Row { name: name.clone(), target: e.summary(), status: e.status() })
            .collect();
        let panels = engine.room.panels.panels.iter();
        self.panels = panels.map(|(name, p)| Row { name: name.clone(), target: p.command.clone(), status: p.status() }).collect();
        self.panel_key = engine.room.panels.key_name();
        self.selected = self.selected.min(self.items().len() - 1);
        self.guests = Access::load().summary();
    }

    /// Everything that can be selected, top to bottom.
    fn items(&self) -> Vec<Item> {
        let connections = self.connections.iter().map(|r| Item::Connection(r.name.clone()));
        let tools = self.tools.iter().map(|r| Item::Tool(r.name.clone()));
        let panels = self.panels.iter().map(|r| Item::Panel(r.name.clone()));
        let first = connections.chain([Item::AddConnection]).chain(tools).chain([Item::AddTool]);
        first.chain(panels).chain([Item::AddPanel, Item::PanelKey, Item::Guests]).collect()
    }

    pub fn key(&mut self, key: KeyEvent, engine: &mut Engine) -> Choice {
        if key.code != KeyCode::Delete {
            self.confirm = false;
        }
        let items = self.items();
        let count = items.len();
        let current = items[self.selected].clone();
        match key.code {
            KeyCode::Esc | KeyCode::Char('q') => return Choice::Close,
            KeyCode::Up => self.selected = (self.selected + count - 1) % count,
            KeyCode::Down => self.selected = (self.selected + 1) % count,
            KeyCode::Enter => {
                return match current {
                    Item::Connection(name) => Choice::Open(Some(name)),
                    Item::AddConnection => Choice::Open(None),
                    Item::Tool(name) => Choice::OpenTool(Some(name)),
                    Item::AddTool => Choice::OpenTool(None),
                    Item::Guests => Choice::GuestAccess,
                    Item::Panel(name) => Choice::OpenPanel(Some(name)),
                    Item::AddPanel => Choice::OpenPanel(None),
                    Item::PanelKey => {
                        self.next_key(engine, 1);
                        Choice::Stay
                    }
                };
            }
            KeyCode::Right if current == Item::PanelKey => self.next_key(engine, 1),
            KeyCode::Left if current == Item::PanelKey => self.next_key(engine, crate::panels::KEYS.len() - 1),
            KeyCode::Char('n') => return Choice::Open(None),
            KeyCode::Char('t') => return Choice::OpenTool(None),
            KeyCode::Char('r') => self.refresh(engine),
            KeyCode::Delete if matches!(current, Item::Connection(_) | Item::Tool(_) | Item::Panel(_)) => {
                if !self.confirm {
                    self.confirm = true;
                } else {
                    self.confirm = false;
                    let done = match &current {
                        Item::Connection(name) => engine.remove_connection(name),
                        Item::Tool(name) => engine.remove_extra(name),
                        Item::Panel(name) => engine.remove_panel(name),
                        _ => Ok(()),
                    };
                    self.error = done.err().map(|e| e.to_string()).unwrap_or_default();
                    self.refresh(engine);
                }
            }
            _ => {}
        }
        Choice::Stay
    }

    fn next_key(&mut self, engine: &mut Engine, step: usize) {
        let keys = crate::panels::KEYS;
        let at = keys.iter().position(|k| *k == engine.room.panels.key).unwrap_or(0);
        engine.room.panels.key = keys[(at + step) % keys.len()];
        self.error = crate::panels::save(&engine.room.panels).err().map(|e| e.to_string()).unwrap_or_default();
        self.panel_key = engine.room.panels.key_name();
    }

    pub fn draw(&self, f: &mut Frame, screen: Rect) {
        let width = screen.width.saturating_sub(4).min(86);
        let dim = Style::new().fg(Color::DarkGray);
        let head = Style::new().fg(Color::Cyan);
        let items = self.items();
        let current = &items[self.selected];
        let mark = |item: &Item| {
            if item == current { Style::new().add_modifier(Modifier::REVERSED) } else { Style::new() }
        };
        let mut lines = vec![Line::styled(" Model connections", head)];
        let mut focus = 0;
        let row = |lines: &mut Vec<Line>, focus: &mut usize, item: Item, r: &Row| {
            if item == *current {
                *focus = lines.len();
            }
            let good = r.status.starts_with("ready") || r.status.ends_with("found") || r.status.contains("found (");
            let color = if good { Color::Green } else { Color::DarkGray };
            let target: String = r.target.chars().take(width.saturating_sub(20) as usize).collect();
            lines.push(Line::from(vec![
                Span::styled(format!(" {:<14}", r.name), mark(&item).add_modifier(Modifier::BOLD)),
                Span::raw(format!(" {target}")),
            ]));
            let status: String = r.status.chars().take(width.saturating_sub(20) as usize).collect();
            lines.push(Line::styled(format!("                {status}"), Style::new().fg(color)));
        };
        let button = |lines: &mut Vec<Line>, focus: &mut usize, item: Item, text: String| {
            if item == *current {
                *focus = lines.len();
            }
            lines.push(Line::styled(text, mark(&item)));
        };
        for r in &self.connections {
            row(&mut lines, &mut focus, Item::Connection(r.name.clone()), r);
        }
        button(&mut lines, &mut focus, Item::AddConnection, " + add a connection".into());
        lines.push(Line::default());
        lines.push(Line::styled(" Tools and MCP servers (give them to members in their form)", head));
        for r in &self.tools {
            row(&mut lines, &mut focus, Item::Tool(r.name.clone()), r);
        }
        button(&mut lines, &mut focus, Item::AddTool, " + add a command-line tool or MCP server".into());
        lines.push(Line::default());
        lines.push(Line::styled(" Panels (programs beside the chat, opened with /panel)", head));
        for r in &self.panels {
            row(&mut lines, &mut focus, Item::Panel(r.name.clone()), r);
        }
        button(&mut lines, &mut focus, Item::AddPanel, " + add a panel".into());
        button(&mut lines, &mut focus, Item::PanelKey, format!(" Panel key      ‹ {} ›", self.panel_key));
        lines.push(Line::default());
        button(&mut lines, &mut focus, Item::Guests, format!(" Guest access   {}", self.guests));
        lines.push(Line::default());
        if self.confirm {
            let name = match current {
                Item::Connection(name) | Item::Tool(name) | Item::Panel(name) => name.as_str(),
                _ => "",
            };
            lines.push(Line::styled(format!(" Del again to remove {name}"), Style::new().fg(Color::Red)));
        }
        for piece in textwrap::wrap(&self.error, width.saturating_sub(4) as usize) {
            lines.push(Line::styled(format!(" {piece}"), Style::new().fg(Color::Red)));
        }
        lines.push(Line::styled(" ↑↓ · Enter edit · n connection · t tool · Del remove · r recheck · Esc", dim));
        let height = (lines.len() as u16 + 2).min(screen.height);
        let area = Rect {
            x: screen.x + (screen.width.saturating_sub(width)) / 2,
            y: screen.y + (screen.height.saturating_sub(height)) / 2,
            width,
            height,
        };
        // Keep the selected entry on screen in a short window.
        let scroll = (focus as u16 + 3).saturating_sub(height.saturating_sub(2));
        f.render_widget(Clear, area);
        let block = Block::bordered().title(" Settings ");
        f.render_widget(Paragraph::new(lines).block(block).scroll((scroll, 0)), area);
    }
}
