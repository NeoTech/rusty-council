//! The list pop-ups as the browser draws them: settings, teams, panels,
//! rewind, invite. Each button is a [`Command`].

use crate::app::{App, plan_name};
use crate::engine::{Engine, Models};
use crate::guests::Access;
use crate::panels::{self, State};
use crate::providers;
use crate::templates;
use protocol::{Button, Command, Dialog, Row, Sheet, Thing, Tone};

fn button(label: impl Into<String>, command: Command) -> Button {
    Button { label: label.into(), command, confirm: None }
}

fn remove(thing: Thing, name: &str) -> Button {
    Button {
        label: "Remove".into(),
        command: Command::Remove(thing, name.to_string()),
        confirm: Some(format!("Remove {name}?")),
    }
}

fn entry(title: &str, detail: String, status: String, buttons: Vec<Button>) -> Row {
    let good = status.starts_with("ready") || status.ends_with("found") || status.contains("found (") || status == "running";
    let tone = if good { Tone::Good } else { Tone::Faint };
    Row::Entry { title: title.to_string(), detail, status, tone, buttons }
}

/// The sheet a dialog stands for, if it is one. Reading it checks the
/// connections, which can take a moment.
pub fn sheet(app: &App, dialog: &Dialog) -> Option<Sheet> {
    let engine = &app.engine;
    let (title, rows) = match dialog {
        Dialog::Settings => ("Settings".to_string(), settings(engine)),
        Dialog::Teams(highlight) => ("Add a team".to_string(), teams(engine, highlight.as_deref())),
        Dialog::Panels => ("Panels".to_string(), panel_list(app)),
        Dialog::Rewind => {
            let mut rows = vec![Row::Text("Removes that message and everything after it.".into(), Tone::Faint)];
            for (seq, text) in engine.rewind_points() {
                let title: String = text.replace('\n', " ").chars().take(90).collect();
                let back = button("Start over from here", Command::Rewind(seq));
                rows.push(Row::Entry { title, detail: String::new(), status: String::new(), tone: Tone::Normal, buttons: vec![back] });
            }
            ("Start over from… (newest first)".to_string(), rows)
        }
        Dialog::Invite { name, link } => {
            let mut rows = vec![
                Row::Text(format!("Send this to {name}. It works once, for 24 hours or until council stops."), Tone::Normal),
                Row::Copy(link.clone()),
            ];
            if engine.public_invites() {
                rows.push(Row::Text("This address is on the public internet. Send the link only to your guest.".into(), Tone::Warn));
            } else if link.starts_with("http://") {
                rows.push(Row::Text("Plain http: only for your own network or an encrypted one (Mesh, Tailscale).".into(), Tone::Warn));
            }
            rows.push(Row::Text("A person can open it in a browser; an agent follows the instructions it returns.".into(), Tone::Faint));
            (format!("Invite {name}"), rows)
        }
        Dialog::Shutdown => (
            "Stop council?".to_string(),
            vec![
                Row::Text("Members, panels and invites end, and this page stops working.".into(), Tone::Normal),
                Row::Buttons(vec![button("Stop council", Command::Shutdown)]),
            ],
        ),
        _ => return None,
    };
    Some(Sheet { title, rows })
}

fn settings(engine: &Engine) -> Vec<Row> {
    let open = |label: &str, dialog| button(label, Command::Open(dialog));
    let mut rows = vec![Row::Heading("Model connections".into())];
    for (name, p) in &engine.room.providers {
        let target = p.base_url.clone().unwrap_or_else(|| format!("{} CLI", p.binary()));
        let buttons = vec![open("Edit", Dialog::Connection(Some(name.clone()))), remove(Thing::Connection, name)];
        rows.push(entry(name, target, providers::status(p), buttons));
    }
    rows.push(Row::Buttons(vec![open("Add a connection", Dialog::Connection(None))]));
    rows.push(Row::Heading("Tools and MCP servers (give them to members in their form)".into()));
    for (name, extra) in &engine.room.extras {
        let buttons = vec![open("Edit", Dialog::Tool(Some(name.clone()))), remove(Thing::Tool, name)];
        rows.push(entry(name, extra.summary(), extra.status(), buttons));
    }
    rows.push(Row::Buttons(vec![open("Add a command-line tool or MCP server", Dialog::Tool(None))]));
    rows.push(Row::Heading("Panels (programs beside the chat)".into()));
    for (name, p) in &engine.room.panels.panels {
        let buttons = vec![open("Edit", Dialog::PanelForm(Some(name.clone()))), remove(Thing::Panel, name)];
        rows.push(entry(name, p.command.clone(), p.status(), buttons));
    }
    rows.push(Row::Buttons(vec![
        open("Add a panel", Dialog::PanelForm(None)),
        button(format!("Terminal panel key: {}", engine.room.panels.key_name()), Command::NextPanelKey),
    ]));
    rows.push(Row::Heading("Guest access".into()));
    rows.push(entry("guests", Access::load().summary(), String::new(), vec![open("Change", Dialog::Access)]));
    rows
}

fn teams(engine: &Engine, highlight: Option<&str>) -> Vec<Row> {
    let mut rows = Vec::new();
    for e in templates::all() {
        let saved = e.team.has_models().then_some(Models::Saved);
        let plans = saved.into_iter().chain([Models::Mixed, Models::Default, Models::Cheap]);
        let mut buttons: Vec<Button> = plans
            .map(|plan| {
                let command = Command::AddTeam { name: e.name.clone(), plan: plan_name(plan).into() };
                button(format!("Add ({})", plan_name(plan)), command)
            })
            .collect();
        let here = engine.team_members(&e.name).unwrap_or_default();
        if !here.is_empty() {
            let confirm = Some(format!("Remove from this room: {}?", here.join(", ")));
            buttons.push(Button { label: "Remove from room".into(), command: Command::RemoveTeam(e.name.clone()), confirm });
        }
        if e.yours {
            let mut delete = remove(Thing::SavedTeam, &e.name);
            delete.label = "Delete saved".into();
            buttons.push(delete);
        }
        let seats: Vec<String> = e
            .team
            .members
            .iter()
            .map(|s| {
                let lead = if s.lead { "*" } else { "" };
                let access: Vec<&str> = s.access.iter().map(String::as_str).filter(|a| ["edit", "run", "web"].contains(a)).collect();
                let access = if access.is_empty() { String::new() } else { format!(" [{}]", access.join(",")) };
                format!("{lead}{}{access}", s.name)
            })
            .collect();
        let yours = if e.yours { " (yours)" } else { "" };
        let new = if highlight == Some(e.name.as_str()) { " (new)" } else { "" };
        rows.push(Row::Entry {
            title: format!("{}{new}", e.name),
            detail: format!("{}{yours}", e.team.description),
            status: format!("{} members: {}", e.team.members.len(), seats.join(", ")),
            tone: Tone::Faint,
            buttons,
        });
    }
    rows.push(Row::Text("* plans and sums up. Claude members get every tool; brackets are for other connections.".into(), Tone::Faint));
    rows.push(Row::Text("A member with every tool can change anything you can.".into(), Tone::Warn));
    rows.push(Row::Buttons(vec![button("Design a new team from a description", Command::Prepare("/team design ".into()))]));
    rows
}

fn panel_list(app: &App) -> Vec<Row> {
    let mut rows = Vec::new();
    let known = app.panel_rows();
    if known.is_empty() {
        rows.push(Row::Text("A panel is any terminal program, shown beside the chat.".into(), Tone::Faint));
    }
    for row in known {
        let mut buttons = vec![button("Open", Command::ShowPanel { name: row.name.clone(), confirmed: false })];
        if row.state != State::Off {
            buttons.push(button("Stop", Command::StopPanel(row.name.clone())));
        }
        buttons.push(button("Edit", Command::Open(Dialog::PanelForm(Some(row.name.clone())))));
        buttons.push(remove(Thing::Panel, &row.name));
        let shared = match row.council {
            panels::Access::Type => "",
            panels::Access::See => " (members see only)",
            panels::Access::Off => " (not shared with members)",
        };
        let state = match row.state {
            State::Running => "running",
            State::Exited => "ended",
            State::Off => "off",
        };
        rows.push(entry(&row.name, format!("{}{shared}", row.command), state.into(), buttons));
    }
    rows.push(Row::Buttons(vec![button("Add a panel", Command::Open(Dialog::PanelForm(None)))]));
    rows
}
