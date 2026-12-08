//! `council serve`: the same room with its screen in a browser.
//!
//! Whoever has the key can do everything you can at the terminal, which
//! includes running programs. So it listens on this machine unless told
//! otherwise, always wants the key, and only talks to its own page.
//!
//! One thread owns the room, as in the terminal screen. Each browser has a
//! thread that moves messages between its socket and that one.

use crate::app::{self, App, Effect, Opened};
use crate::engine::{Engine, EntryKind, HUMAN, clock};
use crate::form::Form;
use crate::sheets;
use tui_term::vt100;
use anyhow::{Context, Result, anyhow};
use protocol::{self as wire, Command, Dialog, Kind, Presence, Row, ToBrowser, ToServer, Tone};
use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread;
use std::time::{Duration, Instant};
use tungstenite::protocol::{Role, WebSocketConfig};
use tungstenite::{Message, WebSocket};

const PAGE: &str = r#"<!doctype html><meta charset="utf-8"><title>council</title>
<meta name="viewport" content="width=device-width,initial-scale=1">
<style>html,body{margin:0;height:100%;overflow:hidden;background:#0f1216;color:#d6dce4;font:15px sans-serif}canvas{width:100%;height:100%;display:block}</style>
<canvas id="council"></canvas>
<script type="module">import init from "./web.js"; init();</script>"#;

/// The browser screen, built by `web/build.sh` before this program.
#[cfg(web_bundle)]
const BUNDLE: Option<(&[u8], &[u8])> =
    Some((include_bytes!("../web/dist/web.js"), include_bytes!("../web/dist/web_bg.wasm")));
#[cfg(not(web_bundle))]
const BUNDLE: Option<(&[u8], &[u8])> = None;

/// Chat entries and activity lines a browser is sent.
const CHAT: usize = 400;
const ACTIVITY: usize = 300;
/// The most a request head may be. Browsers send every cookie of a host, from
/// all its ports, so this is generous.
const HEAD: usize = 64 * 1024;

enum Event {
    Joined(u64, Sender<Message>),
    Said(u64, ToServer),
    Left(u64),
}

/// What is open over the chat.
enum Over {
    Dialog(Dialog),
    /// Said once before a program is started where members can change files.
    Warning { panel: String, text: String },
}

struct Client {
    out: Sender<Message>,
    sheet: Option<Over>,
    form: Option<(u64, Form)>,
    watch: Option<String>,
    /// The panel with the keyboard, or the one on show.
    shown: Option<String>,
    tiled: bool,
    typing: bool,
    /// Rows and columns it last asked for, which a new program starts with.
    size: (u16, u16),
    /// What it was last sent of each panel in sight, to send only changes.
    screens: BTreeMap<String, vt100::Screen>,
    state: Option<wire::State>,
    chat: u64,
    activity: u64,
}

impl Client {
    fn new(out: Sender<Message>) -> Client {
        Client {
            out,
            sheet: None,
            form: None,
            watch: None,
            shown: None,
            tiled: false,
            typing: false,
            size: (30, 100),
            screens: BTreeMap::new(),
            state: None,
            chat: 0,
            activity: 0,
        }
    }

    fn tell(&self, message: &ToBrowser) {
        if let Ok(text) = serde_json::to_string(message) {
            let _ = self.out.send(Message::text(text));
        }
    }

    fn show(&mut self, panel: Option<String>) {
        self.shown = panel.clone();
        self.screens.clear();
        self.typing &= panel.is_some();
        self.tell(&ToBrowser::Show(panel));
    }

    fn send_sheet(&self, app: &App, error: &str) {
        let sheet = match &self.sheet {
            Some(Over::Dialog(dialog)) => sheets::sheet(app, dialog),
            Some(Over::Warning { panel, text }) => {
                let start = Command::ShowPanel { name: panel.clone(), confirmed: true };
                let start = wire::Button { label: "Start it".into(), command: start, confirm: None };
                let rows = vec![Row::Text(text.clone(), Tone::Warn), Row::Buttons(vec![start])];
                Some(wire::Sheet { title: format!("Start {panel}?"), rows })
            }
            None => None,
        };
        let sheet = sheet.map(|mut sheet| {
            if !error.is_empty() {
                sheet.rows.push(Row::Text(error.to_string(), Tone::Bad));
            }
            sheet
        });
        self.tell(&ToBrowser::Sheet(sheet));
    }

    fn send_form(&self, error: &str) {
        self.tell(&ToBrowser::Form(self.form.as_ref().map(|(id, form)| form.view(*id, error))));
    }
}

struct Server {
    app: App,
    clients: BTreeMap<u64, Client>,
    forms: u64,
    stop: bool,
}

impl Server {
    /// The panel members are told about: one a browser is looking at.
    fn shown(&self) -> Option<String> {
        self.clients.values().find_map(|c| c.shown.clone())
    }

    fn typing(&self) -> Vec<String> {
        self.clients.values().filter(|c| c.typing).filter_map(|c| c.shown.clone()).collect()
    }

    /// Stop showing panels that no longer run.
    fn drop_panels(&mut self) {
        self.app.forget_removed();
        for client in self.clients.values_mut() {
            if client.shown.as_ref().is_some_and(|n| !self.app.panes.contains_key(n)) {
                client.show(self.app.panes.keys().next().cloned());
            }
        }
    }

    fn open(&mut self, id: u64, dialog: Dialog) {
        let Some(client) = self.clients.get_mut(&id) else { return };
        if matches!(dialog, Dialog::Settings | Dialog::Teams(_) | Dialog::Panels | Dialog::Rewind | Dialog::Invite { .. } | Dialog::Shutdown) {
            client.form = None;
            client.send_form("");
            client.sheet = Some(Over::Dialog(dialog));
            client.send_sheet(&self.app, "");
        } else if let Some(form) = Form::open(&self.app.engine, &dialog) {
            self.forms += 1;
            client.form = Some((self.forms, form));
            client.send_form("");
        }
    }

    fn run(&mut self, id: u64, command: Command) {
        let Some(client) = self.clients.get(&id) else { return };
        let shown = client.shown.clone();
        // These finish what the list was opened for.
        let done = matches!(command, Command::Rewind(_) | Command::AddTeam { .. } | Command::RemoveTeam(_));
        let asked = matches!(command, Command::Line(_));
        let in_pop_up = !asked && (client.sheet.is_some() || client.form.is_some());
        let removed_member = matches!(command, Command::Remove(wire::Thing::Member, _));
        let effect = match self.app.execute(command, shown.as_deref()) {
            Ok(effect) => effect,
            Err(e) => {
                let why = format!("{e:#}");
                match self.clients.get(&id) {
                    Some(client) if in_pop_up && client.form.is_some() => client.send_form(&why),
                    Some(client) if in_pop_up => client.send_sheet(&self.app, &why),
                    _ => self.app.engine.info(why),
                }
                return;
            }
        };
        let Some(client) = self.clients.get_mut(&id) else { return };
        if removed_member {
            client.form = None;
            client.send_form("");
        }
        match effect {
            Effect::None if done => {
                client.sheet = None;
                client.send_sheet(&self.app, "");
            }
            Effect::None => client.send_sheet(&self.app, ""),
            // Typed: ask first. The button that asking shows means it.
            Effect::Quit if asked => self.open(id, Dialog::Shutdown),
            Effect::Quit => self.stop = true,
            Effect::Open(dialog) => self.open(id, dialog),
            Effect::SetInput(text) => {
                client.sheet = None;
                client.send_sheet(&self.app, "");
                client.tell(&ToBrowser::SetInput(text));
            }
            Effect::Watch(Some(name)) if !self.app.engine.members.contains_key(&name) => {
                self.app.engine.info(format!("no member called '{name}'"));
            }
            Effect::Watch(name) => client.tell(&ToBrowser::Watch(name)),
            Effect::ShowPanel { name, confirmed } => {
                let (rows, columns) = client.size;
                match self.app.open_panel(&name, confirmed, rows, columns) {
                    Ok(Opened::Yes) => {
                        client.sheet = None;
                        client.send_sheet(&self.app, "");
                        client.show(Some(name));
                    }
                    Ok(Opened::Warn(text)) => {
                        client.sheet = Some(Over::Warning { panel: name, text });
                        client.send_sheet(&self.app, "");
                    }
                    Err(e) => self.app.engine.info(format!("{e:#}")),
                }
            }
            Effect::HidePanel => client.show(None),
            Effect::SwitchPanel(name) => {
                client.sheet = None;
                client.send_sheet(&self.app, "");
                client.show(Some(name));
            }
            Effect::TilePanels => {
                client.tiled = !client.tiled;
                client.screens.clear();
                client.tell(&ToBrowser::Tiled(client.tiled));
                if client.tiled && self.app.panes.len() < 2 {
                    self.app.engine.info("panels are tiled once two are open");
                }
            }
            Effect::Stopped(_) => client.send_sheet(&self.app, ""),
            Effect::MovePanel | Effect::ZoomPanel if client.shown.is_none() => self.app.engine.info("no panel is shown"),
            Effect::MovePanel => client.tell(&ToBrowser::MovePanel),
            Effect::ZoomPanel => client.tell(&ToBrowser::ZoomPanel),
        }
        self.drop_panels();
    }

    fn hear(&mut self, id: u64, message: ToServer) {
        match message {
            ToServer::Run(command) => self.run(id, command),
            ToServer::Complete(input) => {
                let menu = self.app.menu(&input);
                if let Some(client) = self.clients.get(&id) {
                    client.tell(&ToBrowser::Menu(menu));
                }
            }
            ToServer::Close => {
                let Some(client) = self.clients.get_mut(&id) else { return };
                if client.form.take().is_some() {
                    client.send_form("");
                } else {
                    client.sheet = None;
                }
                client.send_sheet(&self.app, "");
            }
            ToServer::Form { values, action } => {
                let Some(client) = self.clients.get_mut(&id) else { return };
                let Some((_, form)) = &mut client.form else { return };
                match form.apply(&values, action, &mut self.app.engine) {
                    Ok(true) => {
                        client.form = None;
                        client.send_form("");
                        client.send_sheet(&self.app, "");
                    }
                    Ok(false) => client.send_form(""),
                    Err(e) => client.send_form(&format!("{e:#}")),
                }
                self.drop_panels();
            }
            ToServer::Watch(name) => {
                if let Some(client) = self.clients.get_mut(&id) {
                    (client.watch, client.activity) = (name, 0);
                }
            }
            ToServer::Typing(typing) => {
                if let Some(client) = self.clients.get_mut(&id) {
                    client.typing = typing;
                }
            }
            ToServer::Input { panel, text } => {
                let Some(client) = self.clients.get_mut(&id) else { return };
                if let Some(pane) = self.app.panes.get(&panel)
                    && text.len() <= 64 * 1024
                {
                    // Where a human types is where members may not.
                    if client.shown.as_ref() != Some(&panel) {
                        client.show(Some(panel));
                    }
                    pane.send(&text);
                }
            }
            ToServer::Resize { panel, rows, columns } => {
                if let Some(client) = self.clients.get_mut(&id) {
                    client.size = (rows.clamp(2, 300), columns.clamp(10, 500));
                    client.screens.remove(&panel);
                    // The program takes the size of whoever resized last.
                    if let Some(pane) = self.app.panes.get(&panel) {
                        pane.with_screen(client.size.0, client.size.1, |_| {});
                    }
                }
            }
        }
    }

    /// Send every browser what has changed.
    fn refresh(&mut self) {
        let state = self.state();
        let chat = chat_hash(&self.app.engine);
        let mut messages = None;
        for client in self.clients.values_mut() {
            let state = state.clone();
            if client.state.as_ref() != Some(&state) {
                client.state = Some(state.clone());
                client.tell(&ToBrowser::State(state));
            }
            if client.chat != chat {
                client.chat = chat;
                let all = messages.get_or_insert_with(|| messages_of(&self.app.engine));
                client.tell(&ToBrowser::Chat(all.clone()));
            }
            if let Some(name) = &client.watch {
                let lines = activity(&self.app.engine, name);
                let mut hasher = DefaultHasher::new();
                lines.iter().for_each(|(text, _)| text.hash(&mut hasher));
                // Never zero, which means nothing was sent.
                let seen = hasher.finish() | 1;
                if client.activity != seen {
                    client.activity = seen;
                    client.tell(&ToBrowser::Activity { name: name.clone(), lines });
                }
            }
        }
    }

    /// Send panel screens, as often as they change.
    fn screens(&mut self) {
        for client in self.clients.values_mut() {
            let in_sight: Vec<String> = match &client.shown {
                None => vec![],
                Some(_) if client.tiled => self.app.panes.keys().cloned().collect(),
                Some(name) => vec![name.clone()],
            };
            // One that comes back into sight is sent whole.
            client.screens.retain(|name, _| in_sight.contains(name));
            for name in in_sight {
                let Some(pane) = self.app.panes.get(&name) else { continue };
                // Whatever size the program has now; Resize sets it.
                let mut now = None;
                pane.peek(|screen| now = Some(screen.clone()));
                let Some(now) = now else { continue };
                let previous = client.screens.get(&name).filter(|p| p.size() == now.size());
                let bytes = match previous {
                    Some(previous) => now.state_diff(previous),
                    None => now.state_formatted(),
                };
                if bytes.is_empty() {
                    continue;
                }
                let _ = client.out.send(Message::binary(frame(&name, previous.is_none(), now.size(), &bytes)));
                client.screens.insert(name, now);
            }
        }
    }

    fn state(&self) -> wire::State {
        let engine = &self.app.engine;
        let live: BTreeMap<&str, _> = engine.live().into_iter().collect();
        let joining = engine.joining();
        let members = engine.members.keys().cloned().chain(joining.iter().cloned());
        let members = members
            .map(|name| {
                let presence = match () {
                    _ if joining.contains(&name) => Presence::Joining,
                    _ if engine.is_running(&name) => Presence::Working,
                    _ if engine.is_waiting(&name) => Presence::Waiting,
                    _ => Presence::Idle,
                };
                let detail = match engine.members.get(&name) {
                    Some(m) => {
                        let can = if engine.skips(m) {
                            " · edits, runs, no checks"
                        } else if m.tools.iter().any(|t| t == "Bash") {
                            " · edits, runs"
                        } else if crate::backend::writes(&m.tools) {
                            " · edits"
                        } else {
                            ""
                        };
                        format!("{}/{}{can}", m.provider, m.model)
                    }
                    None => "joining…".to_string(),
                };
                let doing = live.get(name.as_str()).map_or_else(String::new, |live| {
                    let (what, since) = match live.open.last() {
                        Some((_, label, since)) => (label.as_str(), *since),
                        None => (live.status.as_str(), live.started),
                    };
                    let what: String = what.chars().take(24).collect();
                    format!("{what} {}", clock(since.elapsed()))
                });
                wire::Member { color: app::color_index(&name), name, detail, presence, doing }
            })
            .collect();
        let working = engine
            .live()
            .into_iter()
            .map(|(name, live)| {
                let (doing, quiet) = app::doing(name, live);
                wire::Working {
                    name: name.to_string(),
                    color: app::color_index(name),
                    time: clock(live.started.elapsed()),
                    doing,
                    quiet,
                }
            })
            .collect();
        let ready = if engine.busy() { "working · Esc stops" } else { "ready · /help" };
        let spent = format!("${:.3} of ${:.2}", engine.spent(), engine.room.settings.room_budget_usd);
        let off = if engine.skip_all { "  PERMISSIONS OFF" } else { "" };
        let folder = engine.room.workspace();
        let folder = folder.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned());
        wire::State {
            members,
            working,
            busy: engine.busy(),
            status: format!("{ready}  {spent}{off}"),
            alarm: engine.skip_all,
            folder: folder.unwrap_or_default(),
            panels: self.app.panes.keys().filter_map(|name| panel(&self.app, name)).collect(),
        }
    }
}

/// A piece of one panel's screen: whether it starts over, the size, the name
/// and its length, then terminal output.
fn frame(name: &str, full: bool, (rows, columns): (u16, u16), bytes: &[u8]) -> Vec<u8> {
    let name = &name.as_bytes()[..name.len().min(255)];
    let mut frame = vec![u8::from(full)];
    frame.extend(rows.to_le_bytes());
    frame.extend(columns.to_le_bytes());
    frame.push(name.len() as u8);
    frame.extend(name);
    frame.extend(bytes);
    frame
}

fn panel(app: &App, name: &str) -> Option<wire::Panel> {
    let pane = app.panes.get(name)?;
    let typist = app.typed.get(name).filter(|(_, at)| at.elapsed() < Duration::from_secs(5));
    let (note, tone) = match (pane.exit(), typist) {
        (Some(how), _) => (how, Tone::Bad),
        (None, Some((who, _))) => (format!("{who} is typing"), Tone::Warn),
        (None, None) => (String::new(), Tone::Normal),
    };
    Some(wire::Panel { name: name.to_string(), note, tone })
}

fn chat_hash(engine: &Engine) -> u64 {
    let mut hasher = DefaultHasher::new();
    for e in &engine.entries {
        (e.seq, &e.text, &e.from).hash(&mut hasher);
    }
    hasher.finish() | 1
}

/// Model output is untrusted: no control characters reach the screen.
fn plain(text: &str) -> String {
    text.replace('\t', "    ").chars().filter(|c| *c == '\n' || !c.is_control()).collect()
}

fn messages_of(engine: &Engine) -> Vec<wire::Message> {
    let message = |from: &str, kind, text: &str, note: String| wire::Message {
        who: from.to_string(),
        color: app::color_index(from),
        kind,
        text: plain(text),
        note,
    };
    if engine.entries.is_empty() {
        return vec![message("council", Kind::Info, crate::engine::HELP, String::new())];
    }
    let skip = engine.entries.len().saturating_sub(CHAT);
    engine.entries[skip..]
        .iter()
        .map(|e| {
            let kind = match e.kind {
                EntryKind::Say if e.from == HUMAN => Kind::You,
                EntryKind::Say if e.guest => Kind::Guest,
                EntryKind::Say => Kind::Member,
                EntryKind::Synthesis => Kind::Summary,
                EntryKind::Pass => Kind::Passed,
                EntryKind::Error => Kind::Error,
                EntryKind::Info => Kind::Info,
            };
            let note = e.screen.as_ref().map_or_else(String::new, |(panel, _)| format!("(with the screen of {panel})"));
            message(&e.from, kind, &e.text, note)
        })
        .collect()
}

/// Everything one member has been doing.
fn activity(engine: &Engine, name: &str) -> Vec<(String, Tone)> {
    let log = engine.activity.get(name).map(Vec::as_slice).unwrap_or_default();
    let mut lines: Vec<(String, Tone)> = log[log.len().saturating_sub(ACTIVITY)..]
        .iter()
        .map(|entry| {
            let tone = match entry.chars().next() {
                Some('✗') => Tone::Bad,
                Some('—') => Tone::Faint,
                _ => Tone::Normal,
            };
            (plain(entry), tone)
        })
        .collect();
    if lines.is_empty() {
        lines.push(("nothing yet in this session".into(), Tone::Faint));
    }
    if let Some((_, live)) = engine.live().into_iter().find(|(n, _)| *n == name) {
        lines.extend(live.background.iter().map(|task| (format!("in background: {task}"), Tone::Good)));
        let text = plain(live.text.trim());
        if !text.is_empty() {
            lines.push((text, Tone::Faint));
        }
    }
    lines
}

pub fn run(app: App, listen: &str, port: u16) -> Result<()> {
    if BUNDLE.is_none() {
        return Err(anyhow!("this council was built without the browser screen. Run web/build.sh, then cargo build again"));
    }
    let listener = TcpListener::bind((listen, port)).with_context(|| format!("cannot listen on {listen}:{port}"))?;
    let address = listener.local_addr()?;
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|e| anyhow!("no random source for the key: {e}"))?;
    let key: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let (events, incoming) = channel();
    announce(address, &key);
    thread::spawn(move || {
        for (id, stream) in (1u64..).zip(listener.incoming().flatten()) {
            let (key, events) = (key.clone(), events.clone());
            thread::spawn(move || connection(stream, id, &key, &events));
        }
    });
    let mut server = Server { app, clients: BTreeMap::new(), forms: 0, stop: false };
    server.app.engine.serve_panels();
    server.serve(&incoming);
    server.app.engine.shutdown();
    server.app.panes.clear();
    println!("council stopped");
    Ok(())
}

fn announce(address: SocketAddr, key: &str) {
    let port = address.port();
    if address.ip().is_unspecified() {
        println!("council is at   http://127.0.0.1:{port}/#{key}");
        // Which address others would use; nothing is sent.
        let own = UdpSocket::bind("0.0.0.0:0").and_then(|s| s.connect("192.0.2.1:9").and_then(|_| s.local_addr()));
        if let Ok(own) = own {
            println!("on your network http://{}:{port}/#{key}", own.ip());
        }
    } else {
        println!("council is at http://{address}/#{key}");
    }
    println!("key: {key}");
    println!("Open the whole address, or open the page without #… and type the key. It is new at each start.");
    if !address.ip().is_loopback() {
        println!(
            "WARNING: this is plain http. Anyone who can see the traffic, or gets the key, can do all you can,\n\
             running programs included. Use it only on a network you trust, or put https or a VPN in front."
        );
    }
    println!("Ctrl-C stops council.");
}

impl Server {
    fn serve(&mut self, incoming: &Receiver<Event>) {
        let mut refreshed = Instant::now();
        while !self.stop && !crate::QUIT.load(std::sync::atomic::Ordering::SeqCst) {
            let event = match incoming.recv_timeout(Duration::from_millis(20)) {
                Ok(event) => Some(event),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            };
            let before = self.shown();
            let mut changed = event.is_some();
            match event {
                Some(Event::Joined(id, out)) => {
                    self.clients.insert(id, Client::new(out));
                }
                Some(Event::Said(id, message)) => self.hear(id, message),
                Some(Event::Left(id)) => {
                    self.clients.remove(&id);
                }
                None => {}
            }
            changed |= self.app.engine.poll();
            let (shown, typing) = (self.shown(), self.typing());
            changed |= self.app.answer_panels(shown.as_deref(), &typing);
            if shown != before {
                self.app.note_panel(shown.as_deref());
            }
            if let Some(name) = self.app.engine.new_team.take() {
                let ids: Vec<u64> = self.clients.iter().filter(|(_, c)| c.form.is_none()).map(|(id, _)| *id).collect();
                ids.into_iter().for_each(|id| self.open(id, Dialog::Teams(Some(name.clone()))));
            }
            if !self.clients.is_empty()
                && let Some((name, link)) = self.app.engine.new_invite.take()
            {
                let ids: Vec<u64> = self.clients.keys().copied().collect();
                let dialog = Dialog::Invite { name, link };
                ids.into_iter().for_each(|id| self.open(id, dialog.clone()));
            }
            self.screens();
            // Timers move while anyone works.
            if changed || refreshed.elapsed() > Duration::from_millis(200) {
                refreshed = Instant::now();
                self.refresh();
            }
        }
    }
}

/// The request line and headers, however many reads they take.
fn read_head(stream: &mut TcpStream) -> Option<(String, Vec<u8>)> {
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut data = Vec::new();
    let mut buffer = [0u8; 4096];
    loop {
        if let Some(end) = data.windows(4).position(|w| w == b"\r\n\r\n") {
            let rest = data.split_off(end + 4);
            return Some((String::from_utf8_lossy(&data).into_owned(), rest));
        }
        if data.len() > HEAD || Instant::now() > deadline {
            return None;
        }
        match stream.read(&mut buffer) {
            Ok(0) | Err(_) => return None,
            Ok(n) => data.extend_from_slice(&buffer[..n]),
        }
    }
}

fn header<'a>(head: &'a str, wanted: &str) -> &'a str {
    let found = head.lines().skip(1).filter_map(|l| l.split_once(':')).find(|(name, _)| name.eq_ignore_ascii_case(wanted));
    found.map_or("", |(_, value)| value.trim())
}

fn respond(stream: &mut TcpStream, status: &str, kind: &str, body: &[u8]) {
    let head = format!(
        "HTTP/1.1 {status}\r\ncontent-type: {kind}\r\ncontent-length: {}\r\ncache-control: no-store\r\n\
         x-content-type-options: nosniff\r\nx-frame-options: DENY\r\nreferrer-policy: no-referrer\r\nconnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes()).and_then(|_| stream.write_all(body));
}

/// Why a browser may not open the socket, if so.
fn refusal(head: &str, query: &str, key: &str) -> Option<&'static str> {
    // Any web page can open a socket to this machine, so both are checked.
    let host = header(head, "host");
    let origin = header(head, "origin");
    if origin != format!("http://{host}") && origin != format!("https://{host}") {
        return Some("its page is not from this server");
    }
    let given = query.split('&').find_map(|p| p.strip_prefix("key=")).unwrap_or_default();
    // Compare all of it, so that timing says nothing.
    let same = given.len() == key.len() && given.bytes().zip(key.bytes()).fold(0, |d, (a, b)| d | (a ^ b)) == 0;
    (!same).then_some("wrong or missing key")
}

fn connection(mut stream: TcpStream, id: u64, key: &str, events: &Sender<Event>) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(20)));
    let Some((head, rest)) = read_head(&mut stream) else { return };
    let mut words = head.split_whitespace();
    let (method, target) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    if method != "GET" {
        return respond(&mut stream, "405 Method Not Allowed", "text/plain", b"GET only\n");
    }
    if path != "/ws" {
        let (script, binary) = BUNDLE.unwrap_or_default();
        return match path {
            "/" => respond(&mut stream, "200 OK", "text/html; charset=utf-8", PAGE.as_bytes()),
            "/web.js" => respond(&mut stream, "200 OK", "text/javascript", script),
            "/web_bg.wasm" => respond(&mut stream, "200 OK", "application/wasm", binary),
            _ => respond(&mut stream, "404 Not Found", "text/plain", b"not here\n"),
        };
    }
    if let Some(why) = refusal(&head, query, key) {
        eprintln!("refused a browser: {why}");
        return respond(&mut stream, "403 Forbidden", "text/plain", b"refused\n");
    }
    let offered = header(&head, "sec-websocket-key");
    if !header(&head, "upgrade").eq_ignore_ascii_case("websocket") || offered.is_empty() {
        return respond(&mut stream, "400 Bad Request", "text/plain", b"a websocket, please\n");
    }
    let accept = tungstenite::handshake::derive_accept_key(offered.as_bytes());
    let reply = format!(
        "HTTP/1.1 101 Switching Protocols\r\nupgrade: websocket\r\nconnection: Upgrade\r\nsec-websocket-accept: {accept}\r\n\r\n"
    );
    if stream.write_all(reply.as_bytes()).is_err() || stream.set_read_timeout(Some(Duration::from_millis(15))).is_err() {
        return;
    }
    let limits = WebSocketConfig::default().max_message_size(Some(1 << 20)).max_frame_size(Some(1 << 20));
    let socket = WebSocket::from_partially_read(stream, rest, Role::Server, Some(limits));
    let (out, outgoing) = channel();
    if events.send(Event::Joined(id, out)).is_err() {
        return;
    }
    relay(socket, id, events, &outgoing);
    let _ = events.send(Event::Left(id));
}

fn relay(mut socket: WebSocket<TcpStream>, id: u64, events: &Sender<Event>, outgoing: &Receiver<Message>) {
    loop {
        match socket.read() {
            Ok(Message::Text(text)) => {
                if let Ok(message) = serde_json::from_str(&text)
                    && events.send(Event::Said(id, message)).is_err()
                {
                    return;
                }
            }
            Ok(Message::Close(_)) => return,
            Ok(_) => {}
            Err(tungstenite::Error::Io(e)) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {}
            Err(_) => return,
        }
        loop {
            match outgoing.try_recv() {
                Ok(message) => {
                    if socket.send(message).is_err() {
                        return;
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                // The room is gone.
                Err(std::sync::mpsc::TryRecvError::Disconnected) => return,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_our_page_with_the_key_gets_in() {
        let head = |origin: &str, host: &str| format!("GET /ws HTTP/1.1\r\nHost: {host}\r\nOrigin: {origin}\r\n\r\n");
        let ours = head("http://box:8080", "box:8080");
        assert_eq!(refusal(&ours, "key=abcd", "abcd"), None);
        assert_eq!(refusal(&head("https://c.example", "c.example"), "key=abcd", "abcd"), None);
        assert!(refusal(&ours, "key=abce", "abcd").is_some());
        assert!(refusal(&ours, "key=abc", "abcd").is_some());
        assert!(refusal(&ours, "", "abcd").is_some());
        assert!(refusal(&head("http://evil.example", "box:8080"), "key=abcd", "abcd").is_some());
        assert!(refusal(&head("http://box:8080.evil.example", "box:8080"), "key=abcd", "abcd").is_some());
    }
}
