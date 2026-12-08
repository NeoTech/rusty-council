//! Group-chat screen.

use crate::app::{App, Effect, Opened};
use crate::engine::{Engine, EntryKind, HUMAN, clock};
use crate::form::{Action, Form};
use crate::panels::{self, Chooser, Place};
use crate::settings::{self, Choice};
use crate::suggest;
use crate::teams::{self, Picker};
use anyhow::Result;
use ratatui::DefaultTerminal;
use ratatui::Frame;
use ratatui::crossterm::event::{self, DisableBracketedPaste, EnableBracketedPaste, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use ratatui::crossterm::execute;
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use protocol::{Command, Dialog, Thing};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};
use std::time::{Duration, Instant};
use tui_term::widget::{Cursor, PseudoTerminal};
use unicode_width::UnicodeWidthChar;

/// What members and chat keep when a panel is shown with them, and the least a
/// panel gets: columns when it is on the right, rows when it is below.
const CHAT_MIN: u16 = 69;
const PANE_MIN: u16 = 30;
const CHAT_ROWS: u16 = 14;
const PANE_ROWS: u16 = 6;

#[derive(Default)]
struct Ui {
    input: Vec<char>,
    cursor: usize,
    /// Lines scrolled up from the bottom.
    scroll: usize,
    /// Row highlighted in the left panel.
    selected: Option<String>,
    form: Option<Form>,
    /// The settings screen; a form may be open on top of it.
    settings: Option<settings::Screen>,
    /// The panel list.
    chooser: Option<Chooser>,
    /// The panel with the keyboard, or the one on show.
    shown: Option<String>,
    /// All open panels side by side.
    tiled: bool,
    /// Typing goes to the panel.
    focus: bool,
    zoom: bool,
    /// The panel key was pressed; the next key is for council.
    prefix: bool,
    /// Size of the whole screen, and where the panel was last drawn.
    size: (u16, u16),
    drawn: Option<(Place, u16)>,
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

pub fn run(app: &mut App) -> Result<()> {
    let mut terminal = ratatui::init();
    let _ = execute!(std::io::stdout(), EnableBracketedPaste);
    app.engine.serve_panels();
    let result = event_loop(&mut terminal, app);
    let _ = execute!(std::io::stdout(), DisableBracketedPaste);
    ratatui::restore();
    app.engine.shutdown();
    result
}

fn event_loop(terminal: &mut DefaultTerminal, app: &mut App) -> Result<()> {
    let mut ui = Ui::default();
    let mut dirty = true;
    let mut drawn = Instant::now();
    loop {
        if crate::QUIT.load(std::sync::atomic::Ordering::SeqCst) {
            return Ok(());
        }
        dirty |= app.engine.poll();
        let typing: Vec<String> = ui.shown.iter().filter(|_| ui.focus).cloned().collect();
        dirty |= app.answer_panels(ui.shown.as_deref(), &typing);
        for (name, pane) in &app.panes {
            if ui.shown.is_some() && (ui.tiled || ui.shown.as_ref() == Some(name)) {
                dirty |= pane.take_dirty();
            }
        }
        // Offer a designed team, but not on top of something else.
        if ui.form.is_none() && ui.settings.is_none() && !ui.focus && ui.input.is_empty() && let Some(name) = app.engine.new_team.take() {
            ui.teams = Some(Picker::new(Some(&name)));
            dirty = true;
        }
        if let Some((name, link)) = app.engine.new_invite.take() {
            ui.invite = Some((name, link, String::new()));
            dirty = true;
        }
        // Keep timers and spinners moving while anyone works.
        if dirty || (app.engine.busy() && drawn.elapsed() > Duration::from_millis(200)) {
            drawn = Instant::now();
            terminal.draw(|f| draw(f, app, &mut ui))?;
            dirty = false;
        }
        // Echo in a panel should feel immediate.
        if !event::poll(Duration::from_millis(if ui.shown.is_some() { 15 } else { 50 }))? {
            continue;
        }
        dirty = true;
        match event::read()? {
            Event::Paste(text) if ui.form.is_some() => {
                if let Some(form) = &mut ui.form {
                    form.paste(&text);
                }
            }
            Event::Paste(text) if ui.focus && ui.shown.is_some() => {
                if let Some(pane) = ui.shown.as_ref().and_then(|n| app.panes.get(n)) {
                    pane.paste(&text);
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
                    match form.key(key, &mut app.engine) {
                        Action::Stay => {}
                        Action::Close => {
                            ui.form = None;
                            if let Some(screen) = &mut ui.settings {
                                screen.refresh(&app.engine);
                            }
                            forget_removed(&mut ui, app);
                        }
                        Action::EditDefinition(path) => {
                            if let Err(e) = open_editor(terminal, &path) {
                                app.engine.info(format!("{e:#}"));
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
                            dispatch(&mut ui, app, terminal, Command::Rewind(seq));
                        }
                        _ => {}
                    }
                    continue;
                }
                if let Some(picker) = &mut ui.teams {
                    if ctrl && key.code == KeyCode::Char('c') {
                        return Ok(());
                    }
                    match picker.key(key, &mut app.engine) {
                        teams::Choice::Stay => {}
                        teams::Choice::Close => ui.teams = None,
                        teams::Choice::Design => {
                            ui.teams = None;
                            set_input(&mut ui, "/team design ");
                        }
                    }
                    continue;
                }
                if let Some(screen) = &mut ui.settings {
                    if ctrl && key.code == KeyCode::Char('c') {
                        return Ok(());
                    }
                    match screen.key(key, &mut app.engine) {
                        Choice::Stay => {}
                        Choice::Close => ui.settings = None,
                        Choice::OpenPanel(name) => ui.form = Some(Form::panel(&app.engine, name.as_deref())),
                        Choice::Open(name) => ui.form = Some(Form::connection(&app.engine, name.as_deref())),
                        Choice::GuestAccess => ui.form = Some(Form::access()),
                        Choice::OpenTool(name) => ui.form = Some(Form::tool(&app.engine, name.as_deref())),
                    }
                    forget_removed(&mut ui, app);
                    continue;
                }
                if ui.chooser.is_some() {
                    if ctrl && key.code == KeyCode::Char('c') {
                        return Ok(());
                    }
                    chooser_key(&mut ui, app, terminal, key);
                    continue;
                }
                let panel_key = ctrl && key.code == KeyCode::Char(app.engine.room.panels.key);
                if ui.prefix {
                    prefix_key(&mut ui, app, terminal, key, panel_key);
                    continue;
                }
                if panel_key {
                    if ui.shown.is_some() {
                        ui.prefix = true;
                    } else {
                        ui.chooser = Some(Chooser::default());
                    }
                    continue;
                }
                // Everything else is the program's, Ctrl-C and Esc included.
                if ui.focus && let Some(pane) = ui.shown.as_ref().and_then(|n| app.panes.get(n)) {
                    pane.key(key);
                    continue;
                }
                // While the popup lists something, it has the arrows, not the member list.
                if let Some(menu) = popup(&ui, app).filter(|m| !m.items.is_empty()) {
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
                // Keys that are a command by another name.
                let command = match key.code {
                    KeyCode::Char('c') | KeyCode::Char('d') if ctrl => return Ok(()),
                    KeyCode::Char('s') if ctrl => Some(Command::Open(Dialog::Settings)),
                    KeyCode::Char('r') if ctrl => Some(Command::Open(Dialog::Rewind)),
                    KeyCode::Char('n') if ctrl => Some(Command::Open(Dialog::NewMember)),
                    KeyCode::Char('o') if ctrl => Some(Command::Open(Dialog::Folder)),
                    KeyCode::Enter if ui.input.is_empty() && ui.selected.is_some() => match ui.selected.as_deref() {
                        Some(ADD) => Some(Command::Open(Dialog::NewMember)),
                        Some(FOLDER) => Some(Command::Open(Dialog::Folder)),
                        Some(SETTINGS) => Some(Command::Open(Dialog::Settings)),
                        Some(TEAM) => Some(Command::Open(Dialog::Teams(None))),
                        Some(PANELS) => {
                            ui.selected = None;
                            Some(Command::Open(Dialog::Panels))
                        }
                        // Someone still joining has nothing to edit yet.
                        Some(name) if app.engine.members.contains_key(name) => {
                            Some(Command::Open(Dialog::EditMember(name.to_string())))
                        }
                        _ => None,
                    },
                    KeyCode::Delete if ui.input.is_empty() => {
                        let Some(name) = ui.selected.clone().filter(|n| !n.starts_with('+')) else { continue };
                        if ui.confirm.take().as_ref() == Some(&name) {
                            ui.selected = None;
                            Some(Command::Remove(Thing::Member, name))
                        } else {
                            ui.confirm = Some(name);
                            None
                        }
                    }
                    KeyCode::Esc if ui.selected.is_none() => Some(Command::Stop),
                    KeyCode::Enter => {
                        let line: String = ui.input.drain(..).collect();
                        ui.cursor = 0;
                        ui.scroll = 0;
                        Some(Command::Line(line))
                    }
                    _ => None,
                };
                if let Some(command) = command {
                    if dispatch(&mut ui, app, terminal, command) {
                        return Ok(());
                    }
                    continue;
                }
                // The rest is editing the input and moving about.
                match key.code {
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
                    KeyCode::Up => select(&mut ui, &app.engine, -1),
                    KeyCode::Down => select(&mut ui, &app.engine, 1),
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
                    KeyCode::Esc => ui.selected = None,
                    KeyCode::Tab => complete(&mut ui, &app.engine),
                    _ => {}
                }
            }
            _ => {}
        }
    }
}

/// Run a command and do the screen's part of it. True to leave.
fn dispatch(ui: &mut Ui, app: &mut App, terminal: &mut DefaultTerminal, command: Command) -> bool {
    let shown = ui.shown.clone();
    match app.run(command, shown.as_deref()) {
        Effect::None => {}
        Effect::Quit => return true,
        Effect::Open(dialog) => open_dialog(ui, app, terminal, dialog),
        Effect::SetInput(text) => set_input(ui, &text),
        Effect::Watch(Some(name)) if !app.engine.members.contains_key(&name) => {
            app.engine.info(format!("no member called '{name}'"));
        }
        Effect::Watch(name) => ui.selected = name,
        Effect::ShowPanel { name, confirmed } => {
            // The list opens only if there is something to say first.
            let at = app.engine.room.panels.panels.keys().position(|n| *n == name);
            ui.chooser = at.map(Chooser::at);
            open_panel(ui, app, &name, confirmed);
        }
        Effect::HidePanel => show(ui, app, None),
        Effect::SwitchPanel(name) => {
            ui.chooser = None;
            show(ui, app, Some(name));
        }
        Effect::TilePanels => {
            ui.tiled = !ui.tiled;
            if ui.tiled && app.panes.len() < 2 {
                app.engine.info("panels are tiled once two are open");
            }
        }
        Effect::Stopped(name) => {
            if ui.shown.as_ref() == Some(&name) {
                let next = app.panes.keys().next().cloned();
                show(ui, app, next);
            }
        }
        Effect::MovePanel => panel_layout(ui, app, KeyCode::Char('m')),
        Effect::ZoomPanel if ui.shown.is_some() => {
            ui.zoom = !ui.zoom;
            ui.focus |= ui.zoom;
        }
        Effect::ZoomPanel => app.engine.info("no panel is shown"),
    }
    forget_removed(ui, app);
    false
}

fn panel_layout(ui: &mut Ui, app: &mut App, key: KeyCode) {
    match placed_by(ui, app) {
        Some(name) if !ui.zoom => rearrange(ui, &mut app.engine, &name, key),
        Some(_) => {}
        None => app.engine.info("no panel is shown"),
    }
}

fn open_dialog(ui: &mut Ui, app: &mut App, terminal: &mut DefaultTerminal, dialog: Dialog) {
    let engine = &mut app.engine;
    match dialog {
        Dialog::NewMember => ui.form = Some(Form::new_member(engine)),
        Dialog::EditMember(name) => ui.form = Form::edit_member(engine, &name),
        Dialog::Definition(name) => {
            let path = engine.room.agent_dir(&name).join("agent.md");
            if let Err(e) = open_editor(terminal, &path) {
                engine.info(format!("{e:#}"));
            }
        }
        Dialog::Folder => ui.form = Some(Form::folder(engine)),
        Dialog::Teams(highlight) => ui.teams = Some(Picker::new(highlight.as_deref())),
        Dialog::Settings => ui.settings = Some(settings::Screen::new(engine)),
        Dialog::Connection(name) => ui.form = Some(Form::connection(engine, name.as_deref())),
        Dialog::Tool(name) => ui.form = Some(Form::tool(engine, name.as_deref())),
        Dialog::PanelForm(name) => ui.form = Some(Form::panel(engine, name.as_deref())),
        Dialog::Access => ui.form = Some(Form::access()),
        Dialog::Panels => ui.chooser = Some(Chooser::default()),
        Dialog::Rewind => ui.rewind = Some((engine.rewind_points(), 0)),
        Dialog::Invite { name, link } => ui.invite = Some((name, link, String::new())),
        // The terminal quits without asking.
        Dialog::Shutdown => {}
    }
}

const ADD: &str = "+new";
const TEAM: &str = "+team";
const FOLDER: &str = "+folder";
const SETTINGS: &str = "+settings";
const PANELS: &str = "+panels";

/// The left panel: members, those still joining, then the actions.
fn roster(engine: &Engine) -> Vec<String> {
    let actions = [ADD, TEAM, FOLDER, PANELS, SETTINGS].map(String::from);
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

/// Where a panel goes in a window of this size, and its columns or rows there.
/// None when there is no room for both it and the chat.
fn arrange(size: (u16, u16), def: &panels::Def) -> Option<(Place, u16)> {
    let (columns, rows) = size;
    let right = (columns >= CHAT_MIN + PANE_MIN).then(|| {
        // At first: half, but 80 columns inside the border if there is room.
        let wanted = if def.width == 0 { (columns / 2).max(82) } else { def.width };
        (Place::Right, wanted.clamp(PANE_MIN, columns - CHAT_MIN))
    });
    let below = (rows >= CHAT_ROWS + PANE_ROWS).then(|| {
        let wanted = if def.height == 0 { rows / 2 } else { def.height };
        (Place::Below, wanted.clamp(PANE_ROWS, rows - CHAT_ROWS))
    });
    // Unless you moved it: on the right only where 80 columns fit there.
    let place = def.place.unwrap_or(if columns >= CHAT_MIN + 82 { Place::Right } else { Place::Below });
    match place {
        Place::Right => right.or(below),
        Place::Below => below.or(right),
    }
}

fn show(ui: &mut Ui, app: &mut App, name: Option<String>) {
    ui.shown = name;
    ui.focus = ui.shown.is_some();
    ui.zoom &= ui.shown.is_some();
    ui.prefix = false;
    app.note_panel(ui.shown.as_deref());
}

/// Show a panel, starting its program if it is not running.
fn open_panel(ui: &mut Ui, app: &mut App, name: &str, confirmed: bool) {
    let Some(def) = app.engine.room.panels.panels.get(name) else {
        ui.chooser = None;
        return app.engine.info(format!("no panel called '{name}'"));
    };
    let (columns, rows) = ui.size;
    let (rows, columns) = match arrange(ui.size, def) {
        Some((Place::Right, wide)) => (rows.saturating_sub(2), wide.saturating_sub(2)),
        Some((Place::Below, high)) => (high.saturating_sub(1), columns),
        None => (rows.saturating_sub(2), columns),
    };
    match app.open_panel(name, confirmed, rows, columns) {
        Ok(Opened::Yes) => {
            ui.chooser = None;
            show(ui, app, Some(name.to_string()));
        }
        Ok(Opened::Warn(warning)) => {
            ui.chooser.get_or_insert_default().warning = Some((name.to_string(), format!("{warning} Enter again to start it.")));
        }
        Err(e) => {
            ui.chooser = None;
            app.engine.info(format!("{e:#}"));
        }
    }
}

fn chooser_key(ui: &mut Ui, app: &mut App, terminal: &mut DefaultTerminal, key: KeyEvent) {
    let rows = app.panel_rows();
    let Some(chooser) = &mut ui.chooser else { return };
    let warned = chooser.warning.as_ref().map(|(name, _)| name.clone());
    let command = match chooser.key(key, &rows) {
        panels::Choice::Stay => return,
        panels::Choice::Close => {
            ui.chooser = None;
            return;
        }
        panels::Choice::Open(name) => {
            let confirmed = warned.as_ref() == Some(&name);
            return open_panel(ui, app, &name, confirmed);
        }
        panels::Choice::Stop(name) => Command::StopPanel(name),
        panels::Choice::Edit(name) => Command::Open(Dialog::PanelForm(name)),
        panels::Choice::Delete(name) => Command::Remove(Thing::Panel, name),
    };
    dispatch(ui, app, terminal, command);
}

/// The panel whose saved place and size the panel area has. Tiles keep one,
/// so the area does not jump as the keyboard moves between them.
fn placed_by(ui: &Ui, app: &App) -> Option<String> {
    let first = app.panes.keys().next().filter(|_| ui.tiled && ui.shown.is_some());
    first.cloned().or_else(|| ui.shown.clone())
}

/// Stop showing panels that were deleted or renamed.
fn forget_removed(ui: &mut Ui, app: &mut App) {
    let gone = app.forget_removed();
    if ui.shown.as_ref().is_some_and(|name| gone.contains(name)) {
        let next = app.panes.keys().next().cloned();
        show(ui, app, next);
    }
}

fn rearrange(ui: &mut Ui, engine: &mut Engine, name: &str, key: KeyCode) {
    let Some((place, extent)) = ui.drawn else { return };
    let Some(mut def) = engine.room.panels.panels.get(name).cloned() else { return };
    match (key, place) {
        (KeyCode::Char('m'), _) => {
            def.place = Some(if place == Place::Right { Place::Below } else { Place::Right });
            if arrange(ui.size, &def).map(|a| a.0) != def.place {
                return engine.info("the window has no room for the panel there");
            }
        }
        (KeyCode::Left, Place::Right) => def.width = extent.saturating_add(4),
        (KeyCode::Right, Place::Right) => def.width = extent.saturating_sub(4).max(1),
        (KeyCode::Up, Place::Below) => def.height = extent.saturating_add(2),
        (KeyCode::Down, Place::Below) => def.height = extent.saturating_sub(2).max(1),
        _ => return,
    }
    ui.drawn = arrange(ui.size, &def);
    // After an arrow, keep what is really drawn, so the next press starts there.
    match ui.drawn {
        _ if key == KeyCode::Char('m') => {}
        Some((Place::Right, wide)) => def.width = wide,
        Some((Place::Below, high)) => def.height = high,
        None => {}
    }
    engine.room.panels.panels.insert(name.to_string(), def);
    if let Err(e) = panels::save(&engine.room.panels) {
        engine.info(format!("{e:#}"));
    }
}

/// The key after the panel key.
fn prefix_key(ui: &mut Ui, app: &mut App, terminal: &mut DefaultTerminal, key: KeyEvent, again: bool) {
    let Some(name) = ui.shown.clone() else {
        ui.prefix = false;
        return;
    };
    let command = match key.code {
        // The arrows move the divider and `m` the panel; both stay ready for more.
        KeyCode::Left | KeyCode::Right | KeyCode::Up | KeyCode::Down | KeyCode::Char('m') => {
            return panel_layout(ui, app, key.code);
        }
        KeyCode::Char('z') => Some(Command::ZoomPanel),
        KeyCode::Char('n') => Some(Command::NextPanel),
        KeyCode::Char('t') if !again => Some(Command::TilePanels),
        KeyCode::Char(n @ '1'..='9') => {
            let nth = n as usize - '1' as usize;
            app.panes.keys().nth(nth).cloned().map(Command::SwitchPanel)
        }
        KeyCode::Tab => {
            ui.focus = !ui.focus;
            // A zoomed panel hides the chat, so leaving it ends the zoom.
            ui.zoom &= ui.focus;
            None
        }
        KeyCode::Char('p') if !again => {
            let at = app.engine.room.panels.panels.keys().position(|n| *n == name);
            ui.chooser = Some(Chooser::at(at.unwrap_or(0)));
            None
        }
        KeyCode::Char('s') => {
            (ui.focus, ui.zoom) = (false, false);
            ui.selected = None;
            set_input(ui, "/look ");
            None
        }
        KeyCode::Char('x') => Some(Command::StopPanel(name)),
        // Twice sends the key itself to the program.
        _ if again => {
            if let Some(pane) = app.panes.get(&name) {
                pane.key(key);
            }
            None
        }
        _ => None,
    };
    ui.prefix = false;
    if let Some(command) = command {
        dispatch(ui, app, terminal, command);
    }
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

fn set_input(ui: &mut Ui, text: &str) {
    ui.input = text.chars().collect();
    ui.cursor = ui.input.len();
    ui.menu = None;
}

fn popup(ui: &Ui, app: &App) -> Option<suggest::Menu> {
    let input: String = ui.input.iter().collect();
    if input.is_empty() || ui.cursor != ui.input.len() || input == ui.dismissed {
        return None;
    }
    suggest::menu(&input, &app.known(&input))
}

fn highlighted(ui: &Ui, menu: &suggest::Menu) -> Option<usize> {
    match ui.menu {
        Some(i) => Some(i.min(menu.items.len().saturating_sub(1))),
        None => menu.auto.then_some(0),
    }
    .filter(|_| !menu.items.is_empty())
}

fn command_menu(f: &mut Frame, ui: &Ui, app: &App, above: Rect) {
    let Some(menu) = popup(ui, app) else { return };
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
        let (doing, quiet) = crate::app::doing(name, live);
        let head = format!("{} {name:<10} {:>6} ", spinner(live.started), clock(live.started.elapsed()));
        let room = width.saturating_sub(head.chars().count() + quiet.chars().count());
        let doing: String = doing.chars().take(room).collect();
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
    COLORS[usize::from(crate::app::color_index(name))]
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
            EntryKind::Say if e.from == HUMAN => {
                message(&mut lines, HUMAN, bold(Color::White), &e.text, Style::new(), width);
                if let Some((panel, _)) = &e.screen {
                    message(&mut lines, "", dim, &format!("(with the screen of {panel})"), dim, width);
                }
            }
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

fn draw(f: &mut Frame, app: &App, ui: &mut Ui) {
    let engine = &app.engine;
    let full = f.area();
    ui.size = (full.width, full.height);
    let shown = ui.shown.clone();
    let def = placed_by(ui, app).and_then(|n| engine.room.panels.panels.get(&n));
    ui.drawn = def.and_then(|def| arrange(ui.size, def)).filter(|_| !ui.zoom);
    match shown {
        None => draw_chat(f, full, app, ui),
        Some(name) => match ui.drawn {
            Some((Place::Right, wide)) => {
                let [chat, pane] = Layout::horizontal([Constraint::Min(0), Constraint::Length(wide)]).areas(full);
                draw_chat(f, chat, app, ui);
                draw_panels(f, pane, ui, app, &name, Borders::ALL);
            }
            // A row of its own, using the full width.
            Some((Place::Below, high)) => {
                let [chat, pane] = Layout::vertical([Constraint::Min(0), Constraint::Length(high)]).areas(full);
                draw_chat(f, chat, app, ui);
                draw_panels(f, pane, ui, app, &name, Borders::TOP);
            }
            // Zoomed, or too small for both: whichever has the typing.
            None if ui.focus => {
                let [pane, status] = Layout::vertical([Constraint::Min(2), Constraint::Length(1)]).areas(full);
                draw_panels(f, pane, ui, app, &name, Borders::TOP);
                draw_status(f, status, engine, ui);
            }
            None => draw_chat(f, full, app, ui),
        },
    }
    if let Some(picker) = &ui.teams {
        picker.draw(f, full, engine);
    }
    if let Some((name, link, note)) = &ui.invite {
        draw_invite(f, name, link, note, engine.public_invites());
    }
    if let Some((points, at)) = &ui.rewind {
        draw_rewind(f, points, *at);
    }
    if let Some(screen) = &ui.settings {
        screen.draw(f, full);
    }
    if let Some(chooser) = &ui.chooser {
        chooser.draw(f, full, &app.panel_rows());
    }
    if let Some(form) = &ui.form {
        form.draw(f, full);
    }
}

/// The panel area: the panel with the keyboard, or all open ones when tiled.
fn draw_panels(f: &mut Frame, area: Rect, ui: &Ui, app: &App, shown: &str, borders: Borders) {
    let open = app.panes.len();
    if ui.tiled && open > 1 {
        let tiles = protocol::tiles(open, area.width.into(), area.height.into(), (80, 24));
        // Too small to read side by side: one at a time after all.
        if tiles.iter().all(|t| t[2] >= 20 && t[3] >= 5) {
            for ((name, [x, y, wide, high]), number) in app.panes.keys().zip(tiles).zip(1..) {
                let tile = Rect::new(area.x + x as u16, area.y + y as u16, wide as u16, high as u16);
                let tabs = vec![Span::raw(format!(" {number}"))];
                draw_pane(f, tile, ui, app, name, name == shown, tabs, Borders::ALL);
            }
            return;
        }
    }
    // The other open panels, by the number that picks them.
    let mut tabs = Vec::new();
    if open > 1 {
        for (name, number) in app.panes.keys().zip(1..) {
            let style = if name == shown { Style::new().add_modifier(Modifier::REVERSED) } else { Style::new() };
            tabs.push(Span::raw(" "));
            tabs.push(Span::styled(format!("{number} {name}"), style));
        }
        tabs.push(Span::raw(" │"));
    }
    draw_pane(f, area, ui, app, shown, true, tabs, borders);
}

#[allow(clippy::too_many_arguments)]
fn draw_pane<'a>(f: &mut Frame, area: Rect, ui: &Ui, app: &App, name: &'a str, current: bool, mut title: Vec<Span<'a>>, borders: Borders) {
    let Some(pane) = app.panes.get(name) else { return };
    let key = app.engine.room.panels.key_name();
    let typist = app.typed.get(name).filter(|(_, at)| at.elapsed() < Duration::from_secs(5));
    let focus = ui.focus && current;
    let (text, color) = match pane.exit() {
        None if typist.is_some() && !focus => {
            let who = typist.map_or("", |(who, _)| who);
            (format!(" {name} · {who} is typing · {key} Tab to take over "), Color::Yellow)
        }
        Some(how) => (format!(" {name}: {how} · {key} x closes · {key} p restarts "), Color::Red),
        None if focus => (format!(" {name} · typing goes here · {key} for chat "), Color::Cyan),
        None if current => (format!(" {name} · {key} Tab to type here "), Color::DarkGray),
        None => (format!(" {name} "), Color::DarkGray),
    };
    title.push(Span::raw(text));
    let block = Block::new().borders(borders).title(Line::from(title)).border_style(Style::new().fg(color));
    let inside = block.inner(area);
    let typing = focus && pane.exit().is_none() && ui.form.is_none() && ui.chooser.is_none();
    pane.with_screen(inside.height, inside.width, |screen| {
        let cursor = Cursor::default().visibility(typing);
        f.render_widget(PseudoTerminal::new(screen).cursor(cursor).block(block), area);
    });
}

fn draw_status(f: &mut Frame, area: Rect, engine: &Engine, ui: &Ui) {
    let mut style = Style::new().add_modifier(Modifier::REVERSED);
    let text = if ui.prefix {
        style = style.fg(Color::Cyan);
        let arrows = match ui.drawn {
            Some((Place::Below, _)) => "↑↓",
            _ => "←→",
        };
        format!(" PANEL {arrows} size  n next  t tile  m move  z zoom  Tab chat  p list  s send  x close")
    } else {
        let state = if engine.busy() { "working · Esc stops" } else { "ready · /help" };
        let text = format!(
            " #council  {state}  ${:.3} of ${:.2}{}",
            engine.spent(),
            engine.room.settings.room_budget_usd,
            if ui.scroll > 0 { "  [scrolled]" } else { "" }
        );
        if engine.skip_all {
            style = style.fg(Color::Red);
            format!("{text}  PERMISSIONS OFF")
        } else {
            text
        }
    };
    f.render_widget(Paragraph::new(text).style(style), area);
}

/// Members, chat, status and input.
fn draw_chat(f: &mut Frame, area: Rect, app: &App, ui: &mut Ui) {
    let engine = &app.engine;
    let busy = (engine.live().len() as u16).min(6);
    let [main, strip, status, input] = Layout::vertical([
        Constraint::Min(3),
        Constraint::Length(busy),
        Constraint::Length(1),
        Constraint::Length(3),
    ])
    .areas(area);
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
        if name == PANELS {
            list.push(Line::from(Span::styled("▣ panels", mark(Style::new()))));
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

    draw_status(f, status, engine, ui);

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
    if !(ui.focus && ui.shown.is_some()) {
        f.set_cursor_position(Position::new(x, input.y + 1));
        command_menu(f, ui, app, input);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panels_go_where_there_is_room() {
        let mut def = panels::Def::default();
        assert_eq!(arrange((170, 40), &def), Some((Place::Right, 85)));
        assert_eq!(arrange((120, 40), &def), Some((Place::Below, 20)));
        assert_eq!(arrange((120, 18), &def), Some((Place::Right, 51)));
        assert_eq!(arrange((80, 18), &def), None);
        (def.place, def.width) = (Some(Place::Right), 500);
        assert_eq!(arrange((170, 40), &def), Some((Place::Right, 101)));
        assert_eq!(arrange((80, 40), &def), Some((Place::Below, 20)));
        (def.place, def.height) = (Some(Place::Below), 3);
        assert_eq!(arrange((170, 40), &def), Some((Place::Below, 6)));
    }
}
