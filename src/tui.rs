//! Group-chat screen.

use crate::engine::{Engine, EntryKind, HUMAN, clock};
use crate::form::{Action, Form};
use crate::settings::{Choice, Panel};
use crate::suggest;
use crate::teams::{self, Picker};
use anyhow::Result;
use ratatui::DefaultTerminal;
use ratatui::Frame;
use ratatui::crossterm::event::{self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::crossterm::execute;
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};
use std::time::{Duration, Instant};
use unicode_width::UnicodeWidthChar;

#[derive(Default)]
struct Ui {
    input: Vec<char>,
    cursor: usize,
    /// Lines scrolled up from the bottom.
    scroll: usize,
    /// Row highlighted in the left panel.
    selected: Option<String>,
    form: Option<Form>,
    /// The connections screen; a form may be open on top of it.
    panel: Option<Panel>,
    teams: Option<Picker>,
    /// Row of the popup picked with the arrows.
    menu: Option<usize>,
    /// Input at which Esc closed the popup.
    dismissed: String,
    /// The invite window: guest, link, and what happened on copy.
    invite: Option<(String, String, String)>,
    /// The rewind list: your messages, and which is highlighted.
    rewind: Option<(Vec<(u64, String)>, usize)>,
    /// Del was pressed once on this member.
    confirm: Option<String>,
}

pub fn run(engine: &mut Engine) -> Result<()> {
    let mut terminal = ratatui::init();
    let _ = execute!(std::io::stdout(), EnableBracketedPaste);
    let result = event_loop(&mut terminal, engine);
    let _ = execute!(std::io::stdout(), DisableBracketedPaste);
    ratatui::restore();
    engine.shutdown();
    result
}

fn event_loop(terminal: &mut DefaultTerminal, engine: &mut Engine) -> Result<()> {
    let mut ui = Ui::default();
    let mut dirty = true;
    let mut drawn = Instant::now();
    loop {
        if crate::QUIT.load(std::sync::atomic::Ordering::SeqCst) {
            return Ok(());
        }
        dirty |= engine.poll();
        // Offer a designed team, but not on top of something else.
        if ui.form.is_none() && ui.panel.is_none() && ui.input.is_empty() && let Some(name) = engine.new_team.take() {
            ui.teams = Some(Picker::new(Some(&name)));
            dirty = true;
        }
        if let Some((name, link)) = engine.new_invite.take() {
            ui.invite = Some((name, link, String::new()));
            dirty = true;
        }
        // Keep timers and spinners moving while anyone works.
        if dirty || (engine.busy() && drawn.elapsed() > Duration::from_millis(200)) {
            drawn = Instant::now();
            terminal.draw(|f| draw(f, engine, &mut ui))?;
            dirty = false;
        }
        if !event::poll(Duration::from_millis(50))? {
            continue;
        }
        dirty = true;
        match event::read()? {
            Event::Paste(text) if ui.form.is_some() => {
                if let Some(form) = &mut ui.form {
                    form.paste(&text);
                }
            }
            Event::Paste(text) => {
                for c in text.replace("\r\n", "\n").chars() {
                    ui.input.insert(ui.cursor, if c.is_control() { ' ' } else { c });
                    ui.cursor += 1;
                }
            }
            Event::Key(key) if key.kind != KeyEventKind::Release => {
                let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
                // An open form takes the keys.
                if let Some(form) = &mut ui.form {
                    if ctrl && key.code == KeyCode::Char('c') {
                        return Ok(());
                    }
                    match form.key(key, engine) {
                        Action::Stay => {}
                        Action::Close => {
                            ui.form = None;
                            if let Some(panel) = &mut ui.panel {
                                panel.refresh(engine);
                            }
                        }
                        Action::EditDefinition(path) => {
                            if let Err(e) = open_editor(terminal, &path) {
                                engine.info(format!("{e:#}"));
                                ui.form = None;
                            }
                        }
                    }
                    continue;
                }
                // Any other key withdraws a pending removal.
                if key.code != KeyCode::Delete {
                    ui.confirm = None;
                }
                if let Some((_, link, note)) = &mut ui.invite {
                    match key.code {
                        KeyCode::Char('c') if ctrl => return Ok(()),
                        KeyCode::Char('c') | KeyCode::Enter => *note = copy(link),
                        KeyCode::Esc | KeyCode::Char('q') => ui.invite = None,
                        _ => {}
                    }
                    continue;
                }
                if let Some((points, at)) = &mut ui.rewind {
                    match key.code {
                        KeyCode::Char('c') if ctrl => return Ok(()),
                        KeyCode::Esc => ui.rewind = None,
                        KeyCode::Up => *at = at.saturating_sub(1),
                        KeyCode::Down => *at = (*at + 1).min(points.len() - 1),
                        KeyCode::Enter => {
                            let seq = points[*at].0;
                            ui.rewind = None;
                            ui.scroll = 0;
                            match engine.rewind(seq) {
                                // Offer the message again, to change and resend.
                                Ok(text) => {
                                    ui.input = text.chars().collect();
                                    ui.cursor = ui.input.len();
                                }
                                Err(e) => engine.info(format!("{e:#}")),
                            }
                        }
                        _ => {}
                    }
                    continue;
                }
                if let Some(picker) = &mut ui.teams {
                    if ctrl && key.code == KeyCode::Char('c') {
                        return Ok(());
                    }
                    match picker.key(key, engine) {
                        teams::Choice::Stay => {}
                        teams::Choice::Close => ui.teams = None,
                        teams::Choice::Design => {
                            ui.teams = None;
                            set_input(&mut ui, "/team design ");
                        }
                    }
                    continue;
                }
                if let Some(panel) = &mut ui.panel {
                    if ctrl && key.code == KeyCode::Char('c') {
                        return Ok(());
                    }
                    match panel.key(key, engine) {
                        Choice::Stay => {}
                        Choice::Close => ui.panel = None,
                        Choice::Open(name) => ui.form = Some(Form::connection(engine, name.as_deref())),
                        Choice::GuestAccess => ui.form = Some(Form::access()),
                        Choice::OpenTool(name) => ui.form = Some(Form::tool(engine, name.as_deref())),
                    }
                    continue;
                }
                // While the popup lists something, it has the arrows, not the member list.
                if let Some(menu) = popup(&ui, engine).filter(|m| !m.items.is_empty()) {
                    let input: String = ui.input.iter().collect();
                    let last = menu.items.len() - 1;
                    let at = highlighted(&ui, &menu);
                    match key.code {
                        KeyCode::Up => {
                            ui.menu = Some(at.filter(|i| *i > 0).map_or(last, |i| i - 1));
                            continue;
                        }
                        KeyCode::Down => {
                            ui.menu = Some(at.filter(|i| *i < last).map_or(0, |i| i + 1));
                            continue;
                        }
                        KeyCode::Esc => {
                            // A half-typed command goes; a message or argument stays.
                            if input.starts_with('/') && !input.contains(' ') {
                                ui.input.clear();
                                ui.cursor = 0;
                            }
                            ui.dismissed = ui.input.iter().collect();
                            ui.menu = None;
                            continue;
                        }
                        KeyCode::Tab => {
                            set_input(&mut ui, &menu.filled(&input, at.unwrap_or(0)));
                            continue;
                        }
                        KeyCode::Enter => match at.map(|at| menu.enter(&input, at)) {
                            Some(suggest::Enter::Fill(text)) => {
                                set_input(&mut ui, &text);
                                continue;
                            }
                            // Sent by the normal handling below.
                            Some(suggest::Enter::Run(text)) => set_input(&mut ui, &text),
                            None => {}
                        },
                        _ => {}
                    }
                }
                ui.menu = None;
                match key.code {
                    KeyCode::Char('c') | KeyCode::Char('d') if ctrl => return Ok(()),
                    KeyCode::Char('s') if ctrl => ui.panel = Some(Panel::new(engine)),
                    KeyCode::Char('r') if ctrl => open_rewind(&mut ui, engine),
                    KeyCode::Char('n') if ctrl => ui.form = Some(Form::new_member(engine)),
                    KeyCode::Char('o') if ctrl => ui.form = Some(Form::folder(engine)),
                    KeyCode::Enter if ui.input.is_empty() && ui.selected.as_deref() == Some(SETTINGS) => {
                        ui.panel = Some(Panel::new(engine));
                    }
                    KeyCode::Enter if ui.input.is_empty() && ui.selected.is_some() => {
                        ui.form = match ui.selected.as_deref() {
                            Some(ADD) => Some(Form::new_member(engine)),
                            Some(FOLDER) => Some(Form::folder(engine)),
                            Some(TEAM) => {
                                ui.teams = Some(Picker::new(None));
                                None
                            }
                            Some(name) => Form::edit_member(engine, name),
                            None => None,
                        };
                    }
                    KeyCode::Char('u') if ctrl => {
                        ui.input.clear();
                        ui.cursor = 0;
                    }
                    KeyCode::Char(c) if !ctrl => {
                        ui.input.insert(ui.cursor, c);
                        ui.cursor += 1;
                    }
                    KeyCode::Backspace if ui.cursor > 0 => {
                        ui.cursor -= 1;
                        ui.input.remove(ui.cursor);
                    }
                    KeyCode::Up => select(&mut ui, engine, -1),
                    KeyCode::Down => select(&mut ui, engine, 1),
                    KeyCode::Delete if ui.input.is_empty() => {
                        let Some(name) = ui.selected.clone().filter(|n| !n.starts_with('+')) else { continue };
                        if ui.confirm.take().as_ref() == Some(&name) {
                            ui.selected = None;
                            if let Err(e) = engine.remove(&name) {
                                engine.info(format!("{e:#}"));
                            }
                        } else {
                            ui.confirm = Some(name);
                        }
                    }
                    KeyCode::Delete if ui.cursor < ui.input.len() => {
                        ui.input.remove(ui.cursor);
                    }
                    KeyCode::Left => ui.cursor = ui.cursor.saturating_sub(1),
                    KeyCode::Right => ui.cursor = (ui.cursor + 1).min(ui.input.len()),
                    KeyCode::Home => ui.cursor = 0,
                    KeyCode::End => {
                        ui.cursor = ui.input.len();
                        ui.scroll = 0;
                    }
                    KeyCode::PageUp => ui.scroll += 10,
                    KeyCode::PageDown => ui.scroll = ui.scroll.saturating_sub(10),
                    KeyCode::Esc if ui.selected.is_some() => ui.selected = None,
                    KeyCode::Esc => engine.stop(),
                    KeyCode::Tab => complete(&mut ui, engine),
                    KeyCode::Enter => {
                        let line: String = ui.input.drain(..).collect();
                        ui.cursor = 0;
                        ui.scroll = 0;
                        match line.trim() {
                            "/quit" | "/exit" | "/q" | "quit" | "exit" | "q" | ":q" => return Ok(()),
                            "/new" => ui.form = Some(Form::new_member(engine)),
                            "/team" => ui.teams = Some(Picker::new(None)),
                            "/work" => ui.form = Some(Form::folder(engine)),
                            "/connections" | "/settings" => ui.panel = Some(Panel::new(engine)),
                            "/rewind" => open_rewind(&mut ui, engine),
                            other => match form_for(other) {
                                Some(name) => match Form::edit_member(engine, name) {
                                    Some(form) => ui.form = Some(form),
                                    None => engine.info(format!("no member called '{name}'")),
                                },
                                None => engine.input(&line),
                            },
                        }
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

const ADD: &str = "+new";
const TEAM: &str = "+team";
const FOLDER: &str = "+folder";
const SETTINGS: &str = "+settings";

/// The left panel: members, those still joining, then the actions.
fn roster(engine: &Engine) -> Vec<String> {
    let actions = [ADD, TEAM, FOLDER, SETTINGS].map(String::from);
    engine.members.keys().cloned().chain(engine.joining()).chain(actions).collect()
}

/// Run $EDITOR on a file, handing it the terminal.
fn open_editor(terminal: &mut DefaultTerminal, path: &std::path::Path) -> Result<()> {
    let fallback = if cfg!(windows) { "notepad" } else { "nano" };
    let editor = std::env::var("VISUAL").or_else(|_| std::env::var("EDITOR")).unwrap_or_else(|_| fallback.into());
    let mut words = editor.split_whitespace();
    let program = words.next().unwrap_or(fallback);
    let _ = execute!(std::io::stdout(), DisableBracketedPaste);
    ratatui::restore();
    let status = crate::os::command(program).args(words).arg(path).status();
    *terminal = ratatui::init();
    let _ = execute!(std::io::stdout(), EnableBracketedPaste);
    status.map_err(|e| anyhow::anyhow!("could not run {program}: {e}"))?;
    Ok(())
}

fn select(ui: &mut Ui, engine: &Engine, step: isize) {
    let names = roster(engine);
    let len = names.len() as isize;
    let current = ui.selected.as_ref().and_then(|s| names.iter().position(|n| n == s));
    let next = match current {
        Some(i) => (i as isize + step).rem_euclid(len.max(1)),
        None if step > 0 => 0,
        None => len - 1,
    };
    ui.selected = names.get(next.max(0) as usize).cloned();
}

fn open_rewind(ui: &mut Ui, engine: &mut Engine) {
    let points = engine.rewind_points();
    if points.is_empty() {
        engine.info("nothing to rewind yet");
    } else {
        ui.rewind = Some((points, 0));
    }
}

fn draw_rewind(f: &mut Frame, points: &[(u64, String)], at: usize) {
    let screen = f.area();
    let width = screen.width.saturating_sub(4).min(80);
    let rows = (points.len() as u16).min(screen.height.saturating_sub(6)).max(1);
    let first = at.saturating_sub(rows as usize - 1);
    let mut lines: Vec<Line> = points
        .iter()
        .enumerate()
        .skip(first)
        .take(rows as usize)
        .map(|(i, (_, text))| {
            let one: String = text.replace('\n', " ").chars().take(width.saturating_sub(4) as usize).collect();
            let style = if i == at { Style::new().add_modifier(Modifier::REVERSED) } else { Style::new() };
            Line::styled(format!(" {one}"), style)
        })
        .collect();
    lines.push(Line::default());
    lines.push(Line::styled(" Enter removes this message and all after it · Esc", Style::new().fg(Color::DarkGray)));
    let height = rows + 4;
    let area = Rect {
        x: screen.x + (screen.width.saturating_sub(width)) / 2,
        y: screen.y + (screen.height.saturating_sub(height)) / 2,
        width,
        height: height.min(screen.height),
    };
    f.render_widget(Clear, area);
    f.render_widget(Paragraph::new(lines).block(Block::bordered().title(" Start over from… (newest first) ")), area);
}

fn base64(data: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
        for i in 0..4 {
            out.push(if i <= chunk.len() { ABC[(n >> (18 - 6 * i) & 63) as usize] as char } else { '=' });
        }
    }
    out
}

/// Put text on the clipboard with a desktop tool, else ask the terminal to.
fn copy(text: &str) -> String {
    use std::io::Write;
    use std::process::{Command, Stdio};
    let tools: [(&str, &[&str], &str); 4] = [
        ("clip", &[], "SystemRoot"),
        ("wl-copy", &[], "WAYLAND_DISPLAY"),
        ("xclip", &["-selection", "clipboard"], "DISPLAY"),
        ("pbcopy", &[], "HOME"),
    ];
    for (tool, args, needs) in tools {
        if std::env::var_os(needs).is_none() || crate::providers::which(tool).is_none() {
            continue;
        }
        let child = Command::new(tool).args(args).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn();
        let Ok(mut child) = child else { continue };
        let wrote = child.stdin.take().is_some_and(|mut pipe| pipe.write_all(text.as_bytes()).is_ok());
        if wrote && child.wait().is_ok_and(|s| s.success()) {
            return "copied to the clipboard".to_string();
        }
    }
    // OSC 52: also works over SSH, in terminals that allow it.
    let mut out = std::io::stdout();
    let _ = write!(out, "\x1b]52;c;{}\x07", base64(text.as_bytes())).and_then(|_| out.flush());
    "asked your terminal to copy it; if pasting fails, select the link with the mouse".to_string()
}

/// No side borders, so selecting the link with the mouse picks up nothing else.
fn draw_invite(f: &mut Frame, name: &str, link: &str, note: &str, public: bool) {
    let screen = f.area();
    let width = screen.width.max(20);
    let dim = Style::new().fg(Color::DarkGray);
    let mut lines = vec![Line::raw(format!("Send this to {name}. It works once, for 24 hours or until you quit.")), Line::default()];
    let chars: Vec<char> = link.chars().collect();
    lines.extend(chars.chunks(width as usize).map(|c| Line::styled(c.iter().collect::<String>(), Style::new().fg(Color::Cyan))));
    lines.push(Line::default());
    let warning = match () {
        _ if public => Some("This address is on the public internet. Send the link only to your guest."),
        _ if link.starts_with("http://") => Some("Plain http: only for your own network or an encrypted one (Mesh, Tailscale)."),
        _ => None,
    };
    lines.extend(warning.map(|w| Line::styled(w, Style::new().fg(Color::Yellow))));
    lines.push(Line::raw("A person can open it in a browser; an agent follows the instructions it returns."));
    lines.push(Line::styled(note.to_string(), Style::new().fg(Color::Green)));
    lines.push(Line::styled("c or Enter copy · Esc back to chat", dim));
    let height = (lines.len() as u16 + 3).min(screen.height);
    let area = Rect { x: screen.x, y: screen.y + (screen.height.saturating_sub(height)) / 2, width, height };
    f.render_widget(Clear, area);
    let block = Block::new().borders(Borders::TOP | Borders::BOTTOM).title(format!(" Invite {name} "));
    f.render_widget(Paragraph::new(lines).wrap(ratatui::widgets::Wrap { trim: false }).block(block), area);
}

/// The member whose form a command opens, if that is what it does.
fn form_for(line: &str) -> Option<&str> {
    let mut words = line.split_whitespace();
    let command = words.next()?;
    let name = words.next()?.trim_start_matches('@');
    let opens = command == "/edit" || (["/tools", "/model"].contains(&command) && words.next().is_none());
    opens.then_some(name)
}

fn set_input(ui: &mut Ui, text: &str) {
    ui.input = text.chars().collect();
    ui.cursor = ui.input.len();
    ui.menu = None;
}

fn popup(ui: &Ui, engine: &Engine) -> Option<suggest::Menu> {
    let input: String = ui.input.iter().collect();
    if input.is_empty() || ui.cursor != ui.input.len() || input == ui.dismissed {
        return None;
    }
    let members = engine
        .members
        .iter()
        .map(|(name, m)| (name.clone(), format!("{}/{}", m.provider, m.model), m.tools.join(",")));
    // Only read the team files when they are being typed about.
    let teams = if input.starts_with("/team ") { crate::templates::all() } else { vec![] };
    let known = suggest::Known {
        teams: teams.into_iter().map(|e| (e.name, e.team.description)).collect(),
        members: members.collect(),
        connections: engine.room.providers.iter().map(|(n, p)| (n.clone(), p.models.clone())).collect(),
        guests: engine.guests.iter().map(|g| g.name.clone()).collect(),
        extras: engine.room.extras.iter().map(|(n, e)| (e.id(n), e.summary())).collect(),
    };
    suggest::menu(&input, &known)
}

fn highlighted(ui: &Ui, menu: &suggest::Menu) -> Option<usize> {
    match ui.menu {
        Some(i) => Some(i.min(menu.items.len().saturating_sub(1))),
        None => menu.auto.then_some(0),
    }
    .filter(|_| !menu.items.is_empty())
}

fn command_menu(f: &mut Frame, ui: &Ui, engine: &Engine, above: Rect) {
    let Some(menu) = popup(ui, engine) else { return };
    let at = highlighted(ui, &menu);
    let dim = Style::new().fg(Color::DarkGray);
    let wide = menu.items.iter().map(|(v, _)| v.chars().count()).max().unwrap_or(0).max(11);
    let mut lines: Vec<Line> = menu
        .items
        .iter()
        .enumerate()
        .map(|(i, (value, what))| {
            let line = Line::from(vec![Span::raw(format!(" {value:<wide$} ")), Span::styled(what.clone(), dim)]);
            if Some(i) == at { line.style(Style::new().add_modifier(Modifier::REVERSED)) } else { line }
        })
        .collect();
    let title = format!(" {} ", menu.usage);
    // With nothing to pick, the hint is the content.
    let title = if lines.is_empty() {
        lines.push(Line::styled(title, dim));
        String::new()
    } else {
        title
    };
    let height = (lines.len() as u16 + 2).min(above.y);
    let area = Rect { x: above.x, y: above.y - height, width: 62.min(above.width), height };
    // Keep the highlighted row visible when not all of them fit.
    let scroll = at.unwrap_or(0).saturating_sub(height.saturating_sub(3) as usize) as u16;
    f.render_widget(Clear, area);
    let block = Block::bordered().title(title);
    f.render_widget(Paragraph::new(lines).scroll((scroll, 0)).block(block), area);
}

/// With no popup open, Tab completes a member or connection name.
fn complete(ui: &mut Ui, engine: &Engine) {
    let start = ui.input[..ui.cursor].iter().rposition(|c| *c == ' ').map_or(0, |i| i + 1);
    let word: String = ui.input[start..ui.cursor].iter().collect();
    if word.is_empty() {
        return;
    }
    let options: Vec<String> = if word.starts_with('@') {
        engine.members.keys().map(|n| format!("@{n}")).chain(["@all".into()]).collect()
    } else {
        engine.members.keys().chain(engine.room.providers.keys()).cloned().collect()
    };
    if let Some(found) = options.iter().find(|o| o.starts_with(&word)) {
        let rest: Vec<char> = found.chars().skip(word.chars().count()).chain([' ']).collect();
        let added = rest.len();
        ui.input.splice(ui.cursor..ui.cursor, rest);
        ui.cursor += added;
    }
}

fn spinner(since: Instant) -> char {
    const FRAMES: [char; 10] = ['⠋', '⠙', '⠹', '⠸', '⠼', '⠴', '⠦', '⠧', '⠇', '⠏'];
    FRAMES[(since.elapsed().as_millis() / 200) as usize % FRAMES.len()]
}

/// Everything one member has been doing.
fn activity(engine: &Engine, name: &str, width: usize) -> Vec<Line<'static>> {
    let dim = Style::new().fg(Color::DarkGray);
    let mut lines = vec![Line::styled(
        format!("Activity of {name}  (Esc: back to chat · Enter: edit member)"),
        Style::new().fg(color(name)).add_modifier(Modifier::BOLD),
    )];
    let log = engine.activity.get(name).map(Vec::as_slice).unwrap_or_default();
    if log.is_empty() {
        lines.push(Line::styled("nothing yet in this session", dim));
    }
    for entry in log {
        let style = match entry.chars().next() {
            Some('✗') => Style::new().fg(Color::Red),
            Some('—') => dim,
            _ => Style::new(),
        };
        for piece in textwrap::wrap(entry, width.max(10)) {
            lines.push(Line::styled(piece.into_owned(), style));
        }
    }
    if let Some((_, live)) = engine.live().into_iter().find(|(n, _)| *n == name) {
        for task in &live.background {
            lines.push(Line::styled(format!("in background: {task}"), Style::new().fg(color(name))));
        }
        let text: String = live.text.chars().filter(|c| *c == '\n' || !c.is_control()).collect();
        for piece in textwrap::wrap(text.trim(), width.max(10)) {
            lines.push(Line::styled(piece.into_owned(), dim));
        }
    }
    lines
}

/// One line per working member: what it is doing and for how long.
fn working(engine: &Engine, width: usize) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    for (name, live) in engine.live() {
        let doing = match (live.open.last(), live.background.first()) {
            (Some((_, label, since)), _) => format!("{label} ({})", clock(since.elapsed())),
            (None, Some(task)) => format!("in background: {task} · you can talk to {name}"),
            _ if !live.text.trim().is_empty() && live.status == "writing" => {
                format!("writing: {}", live.text.split_whitespace().rev().take(12).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join(" "))
            }
            _ => live.status.clone(),
        };
        let quiet = live.heard.elapsed();
        let quiet = if quiet.as_secs() >= 15 { format!(" · quiet {}", clock(quiet)) } else { String::new() };
        let head = format!("{} {name:<10} {:>6} ", spinner(live.started), clock(live.started.elapsed()));
        let room = width.saturating_sub(head.chars().count() + quiet.chars().count());
        let doing: String = doing.chars().filter(|c| !c.is_control()).take(room).collect();
        lines.push(Line::from(vec![
            Span::styled(head, Style::new().fg(color(name))),
            Span::raw(doing),
            Span::styled(quiet, Style::new().fg(Color::DarkGray)),
        ]));
    }
    lines
}

fn color(name: &str) -> Color {
    const COLORS: [Color; 6] = [Color::Cyan, Color::Magenta, Color::Yellow, Color::Green, Color::Blue, Color::LightRed];
    let sum: usize = name.bytes().map(usize::from).sum();
    COLORS[sum % COLORS.len()]
}

/// A speaker's message, wrapped with a hanging indent.
fn message(lines: &mut Vec<Line<'static>>, who: &str, head: Style, text: &str, body: Style, width: usize) {
    let indent = 13;
    let room = width.saturating_sub(indent).max(10);
    let mut first = true;
    // Model output is untrusted: drop control characters before drawing it.
    let text: String = text.replace('\t', "    ").chars().filter(|c| *c == '\n' || !c.is_control()).collect();
    for paragraph in text.split('\n') {
        for piece in textwrap::wrap(paragraph, room) {
            let label = if first {
                let short: String = who.chars().take(indent - 1).collect();
                format!("{short:<indent$}")
            } else {
                " ".repeat(indent)
            };
            first = false;
            lines.push(Line::from(vec![Span::styled(label, head), Span::styled(piece.into_owned(), body)]));
        }
    }
}

fn chat(engine: &Engine, width: usize) -> Vec<Line<'static>> {
    let dim = Style::new().fg(Color::DarkGray);
    let bold = |c: Color| Style::new().fg(c).add_modifier(Modifier::BOLD);
    let mut lines = Vec::new();
    if engine.entries.is_empty() {
        message(&mut lines, "council", dim, crate::engine::HELP, dim, width);
    }
    for e in &engine.entries {
        match e.kind {
            EntryKind::Say if e.from == HUMAN => message(&mut lines, HUMAN, bold(Color::White), &e.text, Style::new(), width),
            EntryKind::Say if e.guest => {
                message(&mut lines, &format!("{}·guest", e.from), bold(Color::LightYellow), &e.text, Style::new(), width)
            }
            EntryKind::Say => message(&mut lines, &e.from, bold(color(&e.from)), &e.text, Style::new(), width),
            EntryKind::Synthesis => {
                message(&mut lines, &e.from, bold(color(&e.from)), &format!("SUMMARY\n{}", e.text), Style::new(), width)
            }
            EntryKind::Pass => message(&mut lines, &e.from, dim, "(passed)", dim, width),
            EntryKind::Error => message(&mut lines, &e.from, bold(Color::Red), &e.text, Style::new().fg(Color::Red), width),
            EntryKind::Info => message(&mut lines, "·", dim, &e.text, dim, width),
        }
        lines.push(Line::default());
    }
    lines
}

fn draw(f: &mut Frame, engine: &Engine, ui: &mut Ui) {
    let busy = (engine.live().len() as u16).min(6);
    let [main, strip, status, input] = Layout::vertical([
        Constraint::Min(3),
        Constraint::Length(busy),
        Constraint::Length(1),
        Constraint::Length(3),
    ])
    .areas(f.area());
    f.render_widget(Paragraph::new(working(engine, strip.width as usize)), strip);
    let side_width = if main.width > 60 { 28 } else { 0 };
    let [side, left] = Layout::horizontal([Constraint::Length(side_width), Constraint::Min(20)]).spacing(1).areas(main);

    let width = left.width.saturating_sub(1) as usize;
    let lines = match ui.selected.as_deref().filter(|n| !n.starts_with('+')) {
        Some(name) => activity(engine, name, width),
        None => chat(engine, width),
    };
    let height = left.height as usize;
    let max_scroll = lines.len().saturating_sub(height);
    ui.scroll = ui.scroll.min(max_scroll);
    let top = max_scroll - ui.scroll;
    let visible: Vec<Line> = lines.into_iter().skip(top).take(height).collect();
    f.render_widget(Paragraph::new(visible), left);

    let dim = Style::new().fg(Color::DarkGray);
    let mut list = Vec::new();
    for name in roster(engine) {
        let chosen = ui.selected.as_ref() == Some(&name);
        let mark = |mut style: Style| {
            if chosen {
                style = style.add_modifier(Modifier::REVERSED);
            }
            style
        };
        if name == ADD {
            list.push(Line::default());
            list.push(Line::from(Span::styled("+ new member", mark(Style::new()))));
            continue;
        }
        if name == TEAM {
            list.push(Line::from(Span::styled("⚑ add a team", mark(Style::new()))));
            continue;
        }
        if name == SETTINGS {
            list.push(Line::from(Span::styled("⚙ settings", mark(Style::new()))));
            continue;
        }
        if name == FOLDER {
            let folder = engine.room.workspace();
            let short = folder.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned());
            let label = format!("⌂ {}", short.unwrap_or_else(|| "set work folder".into()));
            list.push(Line::from(Span::styled(label, mark(Style::new()))));
            continue;
        }
        let busy = match () {
            _ if engine.is_running(&name) => "◐",
            _ if engine.is_waiting(&name) => "◌",
            _ => "○",
        };
        list.push(Line::from(Span::styled(format!("{busy} {name}"), mark(Style::new().fg(color(&name))))));
        let detail = match engine.members.get(&name) {
            Some(m) => {
                let can = if engine.skips(m) {
                    " ✎$!"
                } else if m.tools.iter().any(|t| t == "Bash") {
                    " ✎$"
                } else if crate::backend::writes(&m.tools) {
                    " ✎"
                } else {
                    ""
                };
                format!("  {}/{}{can}", m.provider, m.model)
            }
            None => "  joining…".to_string(),
        };
        list.push(Line::from(Span::styled(detail, dim)));
        if let Some((_, live)) = engine.live().into_iter().find(|(n, _)| *n == name) {
            let (what, since) = match live.open.last() {
                Some((_, label, since)) => (label.as_str(), *since),
                None => (live.status.as_str(), live.started),
            };
            let what: String = what.chars().take(17).collect();
            let line = format!("  {what} {}", clock(since.elapsed()));
            list.push(Line::from(Span::styled(line, Style::new().fg(color(&name)))));
        }
    }
    list.push(Line::default());
    match &ui.confirm {
        Some(name) => list.push(Line::from(Span::styled(format!("Del again: remove {name}"), Style::new().fg(Color::Red)))),
        None => {
            for hint in ["↑↓ pick · Enter open", "Del remove · ^N new", "^O folder · ^S setup", "^R rewind · q quits"] {
                list.push(Line::from(Span::styled(hint, dim)));
            }
        }
    }
    f.render_widget(Paragraph::new(list).block(Block::new().borders(Borders::RIGHT).title("members")), side);

    let state = if engine.busy() { "working · Esc stops" } else { "ready · /help" };
    let text = format!(
        " #council  {state}  ${:.3} of ${:.2}{}",
        engine.spent(),
        engine.room.settings.room_budget_usd,
        if ui.scroll > 0 { "  [scrolled]" } else { "" }
    );
    let mut style = Style::new().add_modifier(Modifier::REVERSED);
    let text = if engine.skip_all {
        style = style.fg(Color::Red);
        format!("{text}  PERMISSIONS OFF")
    } else {
        text
    };
    f.render_widget(Paragraph::new(text).style(style), status);

    // Keep the cursor visible in a long input line.
    let inner = input.width.saturating_sub(4) as usize;
    let width = |c: &char| c.width().unwrap_or(0);
    let mut start = 0;
    while ui.input[start..ui.cursor].iter().map(width).sum::<usize>() >= inner.max(1) {
        start += 1;
    }
    let shown: String = ui.input[start..].iter().collect();
    f.render_widget(Paragraph::new(format!("> {shown}")).block(Block::bordered()), input);
    let x = input.x + 3 + ui.input[start..ui.cursor].iter().map(width).sum::<usize>() as u16;
    f.set_cursor_position(Position::new(x, input.y + 1));
    command_menu(f, ui, engine, input);
    if let Some(picker) = &ui.teams {
        picker.draw(f, f.area(), engine);
    }
    if let Some((name, link, note)) = &ui.invite {
        draw_invite(f, name, link, note, engine.public_invites());
    }
    if let Some((points, at)) = &ui.rewind {
        draw_rewind(f, points, *at);
    }
    if let Some(panel) = &ui.panel {
        panel.draw(f, f.area());
    }
    if let Some(form) = &ui.form {
        form.draw(f, f.area());
    }
}
