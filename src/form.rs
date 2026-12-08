//! Pop-up forms: members, work folder, connections, tools, panels.

use crate::config::{Kind, Member, Provider};
use crate::engine::Engine;
use crate::extras::{self, Extra};
use crate::guests::{self, Access, Mode as Way};
use crate::panels::ACCESS;
use crate::providers;
use anyhow::{Context, Result, bail};
use protocol::{Button, Command, Dialog, FormAction, Thing, Tone};
use ratatui::Frame;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Paragraph};

const NAME: &str = "Name";
const PROVIDER: &str = "Connect";
const TYPE: &str = "Type";
const URL: &str = "URL";
const KEY: &str = "Key var";
const MODELS: &str = "Models";
const MODEL: &str = "Model";
const BRIEF: &str = "Brief";
const FOLDER: &str = "Folder";
const VIA: &str = "Reach by";
const ADDRESS: &str = "Address";
const PUBLIC: &str = "Public URL";
const TOKEN: &str = "Token var";
const PORT: &str = "Port";
const PROGRAM: &str = "Program";
const PROFILE: &str = "Profile";
const COMMAND: &str = "Command";
const VARS: &str = "Env vars";
const NOTE: &str = "Note";
const COUNCIL: &str = "Council";
const DEFINITION: &str = "Definition";
const CLI_TOOL: &str = "command-line tool";
const MCP_PROGRAM: &str = "MCP server, a local program";
const MCP_URL: &str = "MCP server at a URL";
const WAYS: [(&str, Way); 5] = [
    ("rsrok tunnel", Way::Rsrok),
    ("local network", Way::Lan),
    ("Cloudflare Mesh or other VPN", Way::Private),
    ("Cloudflare quick tunnel", Way::QuickTunnel),
    ("Cloudflare tunnel, own hostname", Way::Tunnel),
];

/// Permission checkboxes: key, what it says, the claude tools it stands for.
const CHECKS: [(&str, &str, &[&str]); 7] = [
    ("read", "read files", &["Read", "Grep", "Glob"]),
    ("edit", "edit files", &["Edit", "Write"]),
    ("run", "run commands", &["Bash"]),
    ("web", "search and read the web", &["WebSearch", "WebFetch"]),
    ("agent", "subagents (background work)", &["Agent"]),
    ("skill", "shared skills", &["Skill"]),
    (SKIP, "everything: all tools, no permission checks", &[]),
];
const SKIP: &str = "skip";
const CONFIRM_DELETE: &str = "Ctrl-D again to delete this member (its files move to room/removed/)";
/// What a new member on a hosted model starts with.
const DEFAULT_CHECKS: [&str; 3] = ["read", "agent", "skill"];

#[derive(PartialEq)]
enum Purpose {
    New,
    Edit(String),
    Folder,
    /// A connection; None while adding one.
    Connection(Option<String>),
    /// How guests reach the room.
    Access,
    /// A command-line tool or MCP server; None while adding one.
    Tool(Option<String>),
    /// A program shown beside the chat; None while adding one.
    Panel(Option<String>),
    /// A member's `agent.md`, edited in the browser.
    Definition(String),
}

const LOCAL_SERVER: &str = "local server, no key";
const KEY_SERVER: &str = "server with API key";
const CLAUDE_LOGIN: &str = "Claude, your login";
const CODEX: &str = "OpenAI via codex CLI";
const GEMINI: &str = "Google via gemini CLI";
const TYPES: [&str; 5] = [LOCAL_SERVER, KEY_SERVER, CLAUDE_LOGIN, CODEX, GEMINI];

struct Field {
    label: &'static str,
    value: String,
    /// Values offered with Left/Right.
    choices: Vec<String>,
    /// Whether any other text may be typed.
    typed: bool,
    /// A checkbox with this text; `value` is "x" when ticked.
    check: Option<String>,
    /// For a checkbox for one of your own tools: its entry in the tool list.
    grant: Option<String>,
}

struct Offer {
    name: String,
    local: bool,
    full: bool,
    models: Vec<String>,
}

pub struct Form {
    purpose: Purpose,
    fields: Vec<Field>,
    focus: usize,
    offers: Vec<Offer>,
    unavailable: Vec<String>,
    custom_tools: Vec<String>,
    error: String,
    notice: String,
    hidden: Vec<&'static str>,
}

pub enum Action {
    Stay,
    Close,
    /// Open this member's definition in the editor.
    EditDefinition(std::path::PathBuf),
}

fn text(label: &'static str, value: &str) -> Field {
    Field { label, value: value.into(), choices: vec![], typed: true, check: None, grant: None }
}

/// Connections that can be used right now, the default one first.
fn offers(engine: &Engine) -> (Vec<Offer>, Vec<String>) {
    let (mut ready, mut missing) = (Vec::new(), Vec::new());
    for (name, p) in &engine.room.providers {
        match providers::check(p) {
            Ok(models) => ready.push(Offer { name: name.clone(), local: p.local, full: p.full_access(), models }),
            Err(why) => missing.push(format!("{name}: {why}")),
        }
    }
    ready.sort_by_key(|o| o.name != engine.room.settings.default_provider);
    (ready, missing)
}

impl Form {
    /// Add a connection (`None`) or edit an existing one.
    pub fn connection(engine: &Engine, name: Option<&str>) -> Form {
        let existing = name.and_then(|n| engine.room.providers.get(n));
        let kind = match existing {
            None => LOCAL_SERVER,
            Some(p) => match p.kind {
                Kind::Codex => CODEX,
                Kind::Gemini => GEMINI,
                Kind::Claude if p.base_url.is_none() => CLAUDE_LOGIN,
                Kind::Claude if p.local => LOCAL_SERVER,
                Kind::Claude => KEY_SERVER,
            },
        };
        let url = existing.and_then(|p| p.base_url.clone()).unwrap_or_else(|| "http://localhost:11434".into());
        let key = existing.and_then(|p| p.token_env.clone()).unwrap_or_default();
        let models = existing.map(|p| p.models.join(", ")).unwrap_or_default();
        let choices = TYPES.map(String::from).to_vec();
        let mut form = Form {
            purpose: Purpose::Connection(name.map(String::from)),
            fields: vec![
                text(NAME, name.unwrap_or("")),
                Field { label: TYPE, value: kind.into(), choices, typed: false, check: None, grant: None },
                text(URL, &url),
                text(KEY, &key),
                text(MODELS, &models),
            ],
            focus: 0,
            offers: vec![],
            unavailable: vec![],
            custom_tools: vec![],
            error: String::new(),
            notice: String::new(),
            hidden: vec![],
        };
        form.hidden = form.hidden_fields();
        form
    }

    /// Add a command-line tool or MCP server (`None`), or edit one.
    pub fn tool(engine: &Engine, name: Option<&str>) -> Form {
        let existing = name.and_then(|n| engine.room.extras.get(n));
        let kind = match existing {
            Some(e) if e.kind == extras::Kind::Cli => CLI_TOOL,
            Some(e) if !e.url.is_empty() => MCP_URL,
            Some(_) => MCP_PROGRAM,
            None => CLI_TOOL,
        };
        let get = |f: fn(&Extra) -> String| existing.map(f).unwrap_or_default();
        let choices = [CLI_TOOL, MCP_PROGRAM, MCP_URL].map(String::from).to_vec();
        let mut form = Form {
            purpose: Purpose::Tool(name.map(String::from)),
            fields: vec![
                text(NAME, name.unwrap_or("")),
                Field { label: TYPE, value: kind.into(), choices, typed: false, check: None, grant: None },
                text(COMMAND, &get(|e| e.command.clone())),
                text(URL, &get(|e| e.url.clone())),
                text(VARS, &get(|e| e.vars.join(" "))),
                text(NOTE, &get(|e| e.note.clone())),
            ],
            focus: 0,
            offers: vec![],
            unavailable: vec![],
            custom_tools: vec![],
            error: String::new(),
            notice: String::new(),
            hidden: vec![],
        };
        form.hidden = form.hidden_fields();
        form
    }

    fn extra(&self) -> Extra {
        let kind = self.get(TYPE);
        let vars = self.get(VARS).split([',', ' ']).filter(|v| !v.is_empty());
        Extra {
            kind: if kind == CLI_TOOL { extras::Kind::Cli } else { extras::Kind::Mcp },
            command: if kind == MCP_URL { String::new() } else { self.get(COMMAND).into() },
            url: if kind == MCP_URL { self.get(URL).into() } else { String::new() },
            vars: if kind == CLI_TOOL { vec![] } else { vars.map(|v| v.trim_start_matches('$').into()).collect() },
            note: self.get(NOTE).into(),
        }
    }

    /// Fields that mean nothing for the chosen connection type.
    fn hidden_fields(&self) -> Vec<&'static str> {
        if self.purpose == Purpose::Access {
            return match self.way() {
                Way::Lan | Way::QuickTunnel => vec![ADDRESS, PUBLIC, TOKEN, PROGRAM, PROFILE],
                Way::Private => vec![PUBLIC, TOKEN, PROGRAM, PROFILE],
                Way::Tunnel => vec![ADDRESS, PROGRAM, PROFILE],
                // Ask only for what cannot be found.
                Way::Rsrok => {
                    let found = self.get(PROGRAM) == "rsrok" && crate::os::find("rsrok").is_some();
                    let one = guests::rsrok_profiles().len() < 2 && self.get(PROFILE).is_empty();
                    [ADDRESS, PUBLIC, TOKEN]
                        .into_iter()
                        .chain(found.then_some(PROGRAM))
                        .chain(one.then_some(PROFILE))
                        .collect()
                }
            };
        }
        if matches!(self.purpose, Purpose::Tool(_)) {
            return match self.get(TYPE) {
                CLI_TOOL => vec![URL, VARS],
                MCP_PROGRAM => vec![URL],
                _ => vec![COMMAND],
            };
        }
        if !matches!(self.purpose, Purpose::Connection(_)) {
            return vec![];
        }
        match self.get(TYPE) {
            LOCAL_SERVER => vec![KEY, MODELS],
            KEY_SERVER => vec![],
            _ => vec![URL, KEY],
        }
    }

    /// The connection described by the form.
    fn provider(&self, engine: &Engine) -> Result<Provider> {
        let kind = self.get(TYPE);
        let server = kind == LOCAL_SERVER || kind == KEY_SERVER;
        let url = self.get(URL).trim_end_matches('/').trim_end_matches("/v1").to_string();
        if server && !(url.starts_with("http://") || url.starts_with("https://")) {
            bail!("the URL must start with http:// or https://");
        }
        let key = self.get(KEY).trim_start_matches('$').to_string();
        if kind == KEY_SERVER {
            // Catch a pasted key before it lands in a file.
            let looks_like_name = key.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
            if key.is_empty() || !looks_like_name {
                bail!("Key var is the NAME of an environment variable, like MY_API_KEY, not the key");
            }
        }
        let command = match &self.purpose {
            Purpose::Connection(Some(old)) => engine.room.providers.get(old).and_then(|p| p.command.clone()),
            _ => None,
        };
        Ok(Provider {
            kind: match kind {
                CODEX => Kind::Codex,
                GEMINI => Kind::Gemini,
                _ => Kind::Claude,
            },
            command,
            base_url: server.then_some(url),
            token_env: (kind == KEY_SERVER).then_some(key),
            local: kind == LOCAL_SERVER,
            models: if kind == LOCAL_SERVER {
                vec![]
            } else {
                self.get(MODELS).split([',', ' ']).filter(|m| !m.is_empty()).map(String::from).collect()
            },
        })
    }

    pub fn access() -> Form {
        let access = Access::load();
        let way = WAYS.iter().find(|(_, w)| *w == access.mode).map_or("local network", |(label, _)| label);
        let address = if access.address.is_empty() {
            guests::private_addresses().first().cloned().unwrap_or_default()
        } else {
            access.address.clone()
        };
        let choices = WAYS.iter().map(|(label, _)| label.to_string()).collect();
        let mut form = Form {
            purpose: Purpose::Access,
            fields: vec![
                Field { label: VIA, value: way.into(), choices, typed: false, check: None, grant: None },
                text(ADDRESS, &address),
                text(PUBLIC, &access.url),
                text(TOKEN, &access.token_env),
                text(PROGRAM, if access.program.is_empty() { "rsrok" } else { &access.program }),
                Field {
                    choices: guests::rsrok_profiles().into_iter().map(|p| p.name).filter(|n| !n.is_empty()).collect(),
                    ..text(PROFILE, &access.profile)
                },
                text(PORT, &access.port.to_string()),
            ],
            focus: 0,
            offers: vec![],
            unavailable: vec![],
            custom_tools: vec![],
            error: String::new(),
            notice: String::new(),
            hidden: vec![],
        };
        form.hidden = form.hidden_fields();
        form
    }

    fn way(&self) -> Way {
        WAYS.iter().find(|(label, _)| *label == self.get(VIA)).map_or(Way::Lan, |(_, way)| *way)
    }

    fn access_settings(&self) -> Result<Access> {
        let way = self.way();
        let port = self.get(PORT).parse::<u16>().ok().filter(|p| *p > 0);
        let url = self.get(PUBLIC).trim_end_matches('/').to_string();
        let token_env = self.get(TOKEN).trim_start_matches('$').to_string();
        if way == Way::Private && self.get(ADDRESS).parse::<std::net::IpAddr>().is_err() {
            bail!("Address is this machine's IP on that network, like 100.96.0.12");
        }
        if way == Way::Tunnel && !url.starts_with("https://") {
            bail!("Public URL is the tunnel's hostname, like https://council.example.com");
        }
        // A token is long and mixed case; a variable name is neither.
        if !token_env.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_') {
            bail!("Token var is the NAME of an environment variable, not the token");
        }
        Ok(Access {
            mode: way,
            port: port.context("Port must be 1 to 65535")?,
            address: self.get(ADDRESS).to_string(),
            url,
            token_env,
            program: self.get(PROGRAM).to_string(),
            profile: self.get(PROFILE).to_string(),
        })
    }

    /// Add a panel (`None`), or edit one.
    pub fn panel(engine: &Engine, name: Option<&str>) -> Form {
        let existing = name.and_then(|n| engine.room.panels.panels.get(n));
        let get = |f: fn(&crate::panels::Def) -> &str| existing.map_or("", f);
        Form {
            purpose: Purpose::Panel(name.map(String::from)),
            fields: vec![
                text(NAME, name.unwrap_or("")),
                text(COMMAND, get(|p| &p.command)),
                text(NOTE, get(|p| &p.note)),
                Field {
                    label: COUNCIL,
                    value: ACCESS.iter().find(|(_, a)| *a == existing.map_or(Default::default(), |p| p.council)).map_or("", |a| a.0).into(),
                    choices: ACCESS.iter().map(|(label, _)| label.to_string()).collect(),
                    typed: false,
                    check: None,
                    grant: None,
                },
            ],
            focus: 0,
            offers: vec![],
            unavailable: vec![],
            custom_tools: vec![],
            error: String::new(),
            notice: String::new(),
            hidden: vec![],
        }
    }

    fn panel_def(&self) -> crate::panels::Def {
        let council = ACCESS.iter().find(|(label, _)| *label == self.get(COUNCIL)).map_or(Default::default(), |a| a.1);
        crate::panels::Def { command: self.get(COMMAND).into(), note: self.get(NOTE).into(), council, ..Default::default() }
    }

    fn definition(engine: &Engine, name: &str) -> Option<Form> {
        engine.members.get(name)?;
        let current = std::fs::read_to_string(engine.room.agent_dir(name).join("agent.md")).ok()?;
        let mut form = Form::folder(engine);
        form.purpose = Purpose::Definition(name.to_string());
        form.fields = vec![text(DEFINITION, &current)];
        Some(form)
    }

    /// The form a dialog stands for, if it is one.
    pub fn open(engine: &Engine, dialog: &Dialog) -> Option<Form> {
        Some(match dialog {
            Dialog::NewMember => Form::new_member(engine),
            Dialog::EditMember(name) => return Form::edit_member(engine, name),
            Dialog::Definition(name) => return Form::definition(engine, name),
            Dialog::Folder => Form::folder(engine),
            Dialog::Connection(name) => Form::connection(engine, name.as_deref()),
            Dialog::Tool(name) => Form::tool(engine, name.as_deref()),
            Dialog::PanelForm(name) => Form::panel(engine, name.as_deref()),
            Dialog::Access => Form::access(),
            _ => return None,
        })
    }

    /// This form as the browser draws it.
    pub fn view(&self, id: u64, error: &str) -> protocol::Form {
        let fields = self.fields.iter().enumerate().filter(|(_, f)| !self.hidden.contains(&f.label));
        let fields = fields
            .map(|(index, f)| {
                let first_own = f.grant.is_some() && self.fields[index - 1].grant.is_none();
                protocol::Field {
                    index,
                    label: f.label.to_string(),
                    value: f.value.clone(),
                    choices: f.choices.clone(),
                    typed: f.typed,
                    check: f.check.clone(),
                    heading: match () {
                        _ if f.label == CHECKS[0].0 => "Access".to_string(),
                        _ if first_own => "Tools".to_string(),
                        _ => String::new(),
                    },
                    multiline: f.label == DEFINITION,
                }
            })
            .collect();
        let mut notes = vec![(self.hint(), Tone::Warn), (self.notice.clone(), Tone::Good)];
        if !self.unavailable.is_empty() {
            notes.push((format!("Not available: {}", self.unavailable.join("; ")), Tone::Faint));
        }
        notes.push((error.to_string(), Tone::Bad));
        notes.retain(|(text, _)| !text.is_empty());
        let mut buttons = Vec::new();
        if let Purpose::Edit(name) = &self.purpose {
            let definition = Command::Open(Dialog::Definition(name.clone()));
            buttons.push(Button { label: "Edit definition".into(), command: definition, confirm: None });
            let remove = Command::Remove(Thing::Member, name.clone());
            let confirm = Some(format!("Delete {name}? Its files move to room/removed/."));
            buttons.push(Button { label: "Delete member".into(), command: remove, confirm });
        }
        protocol::Form {
            title: self.title().trim().to_string(),
            id,
            values: self.fields.iter().map(|f| f.value.clone()).collect(),
            fields,
            notes,
            save: if self.purpose == Purpose::New { "Create" } else { "Save" }.to_string(),
            test: matches!(self.purpose, Purpose::Tool(_) | Purpose::Panel(_) | Purpose::Connection(_)),
            buttons,
        }
    }

    /// Take what the browser sent. True when the form is done with.
    pub fn apply(&mut self, values: &[String], action: FormAction, engine: &mut Engine) -> Result<bool> {
        for (field, value) in self.fields.iter_mut().zip(values) {
            let valid = match &field.check {
                Some(_) => value.is_empty() || value == "x",
                None => field.typed || field.choices.contains(value),
            };
            if valid {
                field.value = value.clone();
            }
        }
        self.notice.clear();
        match action {
            FormAction::Changed(index) => {
                if self.fields.get(index).is_some_and(|f| f.label == PROVIDER) {
                    self.provider_changed(engine);
                }
                self.hidden = self.hidden_fields();
            }
            FormAction::Test => self.notice = self.test(engine)?,
            FormAction::Save => {
                self.submit(engine)?;
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Check what the form describes, without saving it.
    fn test(&self, engine: &Engine) -> Result<String> {
        Ok(match self.purpose {
            Purpose::Tool(_) => {
                let extra = self.extra();
                extra.validate()?;
                extra.status()
            }
            Purpose::Panel(_) => {
                let panel = self.panel_def();
                panel.validate()?;
                panel.status()
            }
            Purpose::Connection(_) => providers::status(&self.provider(engine)?),
            _ => String::new(),
        })
    }

    pub fn folder(engine: &Engine) -> Form {
        let current = engine.room.workspace().map(|p| p.display().to_string()).unwrap_or_default();
        Form {
            purpose: Purpose::Folder,
            fields: vec![text(FOLDER, &current)],
            focus: 0,
            offers: vec![],
            unavailable: vec![],
            custom_tools: vec![],
            error: String::new(),
            notice: String::new(),
            hidden: vec![],
        }
    }

    pub fn new_member(engine: &Engine) -> Form {
        let mut form = Form::member(engine, Purpose::New);
        form.fields.insert(0, text(NAME, ""));
        form.fields.push(text(BRIEF, ""));
        form.provider_changed(engine);
        form
    }

    pub fn edit_member(engine: &Engine, name: &str) -> Option<Form> {
        let member = engine.members.get(name)?;
        let mut form = Form::member(engine, Purpose::Edit(name.to_string()));
        // Keep the current provider selectable even if it is unreachable now.
        if !form.offers.iter().any(|o| o.name == member.provider) {
            form.offers.push(Offer { name: member.provider.clone(), local: false, full: false, models: vec![] });
            form.fields[0].choices.push(member.provider.clone());
        }
        form.fields[0].value = member.provider.clone();
        form.provider_changed(engine);
        form.set(MODEL, &member.model);
        for (key, _, tools) in CHECKS {
            let on = match key {
                SKIP => member.skip_permissions,
                _ => tools.iter().any(|t| member.tools.iter().any(|m| m == t)),
            };
            form.set(key, if on { "x" } else { "" });
        }
        for field in &mut form.fields {
            if field.grant.as_ref().is_some_and(|g| member.tools.contains(g)) {
                field.value = "x".into();
            }
        }
        // Tools added by hand with /tools are kept.
        let known = |t: &String| {
            CHECKS.iter().any(|(_, _, tools)| tools.contains(&t.as_str()))
                || form.fields.iter().any(|f| f.grant.as_ref() == Some(t))
        };
        form.custom_tools = member.tools.iter().filter(|t| !known(t)).cloned().collect();
        Some(form)
    }

    fn member(engine: &Engine, purpose: Purpose) -> Form {
        let (offers, unavailable) = offers(engine);
        let names: Vec<String> = offers.iter().map(|o| o.name.clone()).collect();
        let mut fields = vec![
            Field { label: PROVIDER, value: names.first().cloned().unwrap_or_default(), choices: names, typed: false, check: None, grant: None },
            Field { label: MODEL, value: String::new(), choices: vec![], typed: true, check: None, grant: None },
        ];
        for (key, shown, _) in CHECKS {
            let check = Some(shown.to_string());
            fields.push(Field { label: key, value: String::new(), choices: vec![], typed: false, check, grant: None });
        }
        for (name, extra) in &engine.room.extras {
            let check = Some(format!("{name}: {}", extra.summary()));
            let grant = Some(extra.id(name));
            fields.push(Field { label: "", value: String::new(), choices: vec![], typed: false, check, grant });
        }
        Form {
            purpose,
            fields,
            focus: 0,
            offers,
            unavailable,
            custom_tools: vec![],
            error: String::new(),
            notice: String::new(),
            hidden: vec![],
        }
    }

    fn get(&self, label: &str) -> &str {
        self.fields.iter().find(|f| f.label == label).map_or("", |f| f.value.trim())
    }

    fn set(&mut self, label: &str, value: &str) {
        if let Some(f) = self.fields.iter_mut().find(|f| f.label == label) {
            f.value = value.into();
        }
    }

    /// Offer that provider's models and a sensible access level.
    fn provider_changed(&mut self, engine: &Engine) {
        let provider = self.get(PROVIDER).to_string();
        let Some(offer) = self.offers.iter().find(|o| o.name == provider) else { return };
        let (models, local, full) = (offer.models.clone(), offer.local, offer.full);
        let default = &engine.room.settings.default_model;
        let model = models.iter().find(|m| *m == default).or(models.first()).cloned().unwrap_or_default();
        if let Some(f) = self.fields.iter_mut().find(|f| f.label == MODEL) {
            f.choices = models;
            f.value = model;
        }
        for (key, _, _) in CHECKS {
            let on = !local && DEFAULT_CHECKS.contains(&key) || full && key == SKIP;
            self.set(key, if on { "x" } else { "" });
        }
    }

    fn ticked(&self, key: &str) -> bool {
        self.get(key) == "x"
    }

    fn tools(&self) -> Vec<String> {
        let picked = CHECKS.iter().filter(|(key, _, _)| self.ticked(key)).flat_map(|(_, _, tools)| tools.iter());
        let own = self.fields.iter().filter(|f| f.value == "x").filter_map(|f| f.grant.clone());
        picked.map(|t| t.to_string()).chain(own).chain(self.custom_tools.iter().cloned()).collect()
    }

    fn submit(&self, engine: &mut Engine) -> Result<()> {
        let member = || Member {
            provider: self.get(PROVIDER).into(),
            model: self.get(MODEL).into(),
            tools: self.tools(),
            skip_permissions: self.ticked(SKIP),
        };
        match &self.purpose {
            Purpose::New => engine.create_member(&self.get(NAME).to_lowercase(), member(), self.get(BRIEF)),
            Purpose::Edit(name) => engine.update_member(name, member()),
            Purpose::Folder => engine.set_workspace(self.get(FOLDER)),
            Purpose::Access => engine.save_access(&self.access_settings()?),
            Purpose::Tool(old) => engine.save_extra(old.as_deref(), &self.get(NAME).to_lowercase(), self.extra()),
            Purpose::Panel(old) => engine.save_panel(old.as_deref(), &self.get(NAME).to_lowercase(), self.panel_def()),
            Purpose::Definition(name) => {
                let text = self.fields.first().map_or("", |f| f.value.as_str());
                if text.trim().is_empty() {
                    bail!("a definition cannot be empty");
                }
                Ok(std::fs::write(engine.room.agent_dir(name).join("agent.md"), text)?)
            }
            Purpose::Connection(old) => {
                let connection = self.provider(engine)?;
                engine.save_connection(old.as_deref(), &self.get(NAME).to_lowercase(), connection)
            }
        }
    }

    pub fn paste(&mut self, pasted: &str) {
        let f = &mut self.fields[self.focus];
        if f.typed {
            f.value.extend(pasted.chars().map(|c| if c.is_control() { ' ' } else { c }));
        }
    }

    pub fn key(&mut self, key: KeyEvent, engine: &mut Engine) -> Action {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && key.code == KeyCode::Char('d') && let Purpose::Edit(name) = &self.purpose {
            // Asked twice, like Del in the member list.
            if self.notice != CONFIRM_DELETE {
                self.notice = CONFIRM_DELETE.to_string();
                return Action::Stay;
            }
            return match engine.remove(name) {
                Ok(()) => Action::Close,
                Err(e) => {
                    self.error = format!("{e:#}");
                    Action::Stay
                }
            };
        }
        if self.notice == CONFIRM_DELETE {
            self.notice.clear();
        }
        if ctrl && key.code == KeyCode::Char('t') && matches!(self.purpose, Purpose::Tool(_) | Purpose::Panel(_) | Purpose::Connection(_)) {
            (self.notice, self.error) = match self.test(engine) {
                Ok(found) => (found, String::new()),
                Err(e) => (String::new(), e.to_string()),
            };
            return Action::Stay;
        }
        let count = self.fields.len();
        let step = |mut at: usize, by: usize, form: &Form| loop {
            at = (at + by) % count;
            if !form.hidden.contains(&form.fields[at].label) {
                break at;
            }
        };
        match key.code {
            KeyCode::Down | KeyCode::Tab => {
                self.focus = step(self.focus, 1, self);
                return Action::Stay;
            }
            KeyCode::Up | KeyCode::BackTab => {
                self.focus = step(self.focus, count - 1, self);
                return Action::Stay;
            }
            _ => {}
        }
        let field = &mut self.fields[self.focus];
        if field.check.is_some() && matches!(key.code, KeyCode::Char(' ') | KeyCode::Left | KeyCode::Right) {
            field.value = if field.value == "x" { String::new() } else { "x".into() };
            return Action::Stay;
        }
        match key.code {
            KeyCode::Esc => return Action::Close,
            KeyCode::Enter => match self.submit(engine) {
                Ok(()) => return Action::Close,
                Err(e) => self.error = format!("{e:#}"),
            },
            KeyCode::Left | KeyCode::Right if !field.choices.is_empty() => {
                let len = field.choices.len();
                let at = field.choices.iter().position(|c| *c == field.value);
                let next = match (at, key.code) {
                    (Some(i), KeyCode::Right) => (i + 1) % len,
                    (Some(i), _) => (i + len - 1) % len,
                    (None, _) => 0,
                };
                field.value = field.choices[next].clone();
                if field.label == PROVIDER {
                    self.provider_changed(engine);
                }
                self.hidden = self.hidden_fields();
            }
            KeyCode::Char('e') if ctrl => {
                if let Purpose::Edit(name) = &self.purpose {
                    return Action::EditDefinition(engine.room.agent_dir(name).join("agent.md"));
                }
            }
            KeyCode::Char('u') if ctrl && field.typed => field.value.clear(),
            KeyCode::Char(c) if !ctrl && field.typed => field.value.push(c),
            KeyCode::Backspace if field.typed => {
                field.value.pop();
            }
            _ => {}
        }
        Action::Stay
    }

    /// What to know about the choices made.
    fn hint(&self) -> String {
        if self.purpose == Purpose::Access && self.way() == Way::Rsrok {
            return self.rsrok_hint();
        }
        let hint = match self.purpose {
            Purpose::Folder => "Where members build code. Empty = none.",
            Purpose::Definition(_) => "Who this member is. It reads this at the start of each turn.",
            Purpose::Access => match self.way() {
                // Said by `rsrok_hint`, which knows what is set up.
                Way::Rsrok => "",
                Way::Lan => "Guests on your own network. Plain http.",
                Way::Private => "Guests enrolled in your Cloudflare Mesh (WARP) or Tailscale network. Address: this machine's IP there.",
                Way::QuickTunnel => "A temporary public https address, new each time. Needs cloudflared. Cloudflare offers it for testing only.",
                Way::Tunnel => "Point the tunnel at http://localhost:PORT. With a token var council runs cloudflared; empty if it already runs. Add Cloudflare Access to limit who gets in.",
            },
            Purpose::Connection(_) => match self.get(TYPE) {
                LOCAL_SERVER => "Server with an Anthropic-style API. Models are listed by the server.",
                KEY_SERVER => "Export the key in your shell before starting council.",
                _ => "Models: names to offer, separated by commas.",
            },
            Purpose::Tool(_) => match self.get(TYPE) {
                CLI_TOOL => "A member given this may run commands starting with it, and no other. Not a sandbox: some programs can start others. Note: what it is for.",
                MCP_PROGRAM => "Command that starts the server, e.g. npx -y @some/mcp-server. Env vars: NAMES of variables it needs.",
                _ => "Env vars: NAME of the variable holding the token, if the server needs one.",
            },
            Purpose::Panel(_) if self.get(COUNCIL) == ACCESS[0].0 && crate::panels::runs_anything(self.get(COMMAND)) => {
                "Warning: with this program, a member that types can run anything as you, whatever its own access. Consider see only."
            }
            Purpose::Panel(_) => "Any terminal program; it runs with your rights, in the work folder if set. Note: what it shows. Council: members that type can do whatever the program can.",
            _ if self.ticked(SKIP) => "Warning: no permission checks at all. It can do anything you can.",
            _ if self.ticked("run") => "Warning: running commands means it can change anything you can.",
            _ if self.tools().iter().any(|t| t.contains(':')) => {
                "Your tools run without asking and can do whatever they are able to. Claude connections only. A member that also edits files may use basic file commands."
            }
            _ if self.ticked("edit") => "Edits the work folder.",
            _ => "",
        };
        hint.to_string()
    }

    /// What was found of rsrok, or how to set it up.
    fn rsrok_hint(&self) -> String {
        let profiles = guests::rsrok_profiles();
        let wanted = self.get(PROFILE);
        let found = profiles.iter().find(|p| wanted.is_empty() || p.name == wanted);
        let program = self.get(PROGRAM);
        if crate::os::find(program).is_none() {
            return format!("`{program}` is not installed. Get it from github.com/NeoTech/rsrok, or give its full path.");
        }
        match found {
            Some(p) => format!("Found in {}: profile {:?}, {}", guests::RSROK_SETTINGS, p.name, p.endpoint),
            None if profiles.is_empty() => guests::rsrok_setup(),
            None => format!("No profile called {wanted:?} in {}.", guests::RSROK_SETTINGS),
        }
    }

    fn title(&self) -> String {
        match &self.purpose {
            Purpose::New => " New member ".to_string(),
            Purpose::Edit(name) => format!(" Edit {name} "),
            Purpose::Folder => " Work folder ".to_string(),
            Purpose::Definition(name) => format!(" Definition of {name} "),
            Purpose::Access => " Guest access ".to_string(),
            Purpose::Tool(None) => " New tool ".to_string(),
            Purpose::Tool(Some(name)) => format!(" Tool {name} "),
            Purpose::Connection(None) => " New connection ".to_string(),
            Purpose::Panel(None) => " New panel ".to_string(),
            Purpose::Panel(Some(name)) => format!(" Panel {name} "),
            Purpose::Connection(Some(name)) => format!(" Connection {name} "),
        }
    }

    pub fn draw(&self, f: &mut Frame, screen: Rect) {
        let width = screen.width.saturating_sub(4).min(74);
        let value_width = width.saturating_sub(15).max(10) as usize;
        let dim = Style::new().fg(Color::DarkGray);
        let mut lines = vec![Line::default()];
        let mut cursor = None;
        let mut focus_line = 0;
        for (i, field) in self.fields.iter().enumerate().filter(|(_, f)| !self.hidden.contains(&f.label)) {
            let focused = i == self.focus;
            let label = Style::new().add_modifier(if focused { Modifier::BOLD | Modifier::REVERSED } else { Modifier::BOLD });
            if focused {
                focus_line = lines.len() as u16;
            }
            if let Some(shown) = &field.check {
                let first_own = field.grant.is_some() && self.fields[i - 1].grant.is_none();
                let head = match () {
                    _ if field.label == CHECKS[0].0 => " Access    ",
                    _ if first_own => " Tools     ",
                    _ => "           ",
                };
                let mark = if field.value == "x" { "x" } else { " " };
                let style = Style::new().add_modifier(if focused { Modifier::REVERSED } else { Modifier::empty() });
                lines.push(Line::from(vec![
                    Span::styled(head, Style::new().add_modifier(Modifier::BOLD)),
                    Span::raw("  "),
                    Span::styled(format!("[{mark}] {shown}"), style),
                ]));
                continue;
            }
            let shown = if !field.choices.is_empty() && focused {
                format!("‹ {} ›", field.value)
            } else {
                field.value.clone()
            };
            let mut pieces: Vec<String> = textwrap::wrap(&shown, value_width).iter().map(|c| c.to_string()).collect();
            if pieces.is_empty() {
                pieces.push(String::new());
            }
            // wrap() drops trailing spaces; keep the cursor where the typing is.
            if focused && field.typed && shown.ends_with(' ') && let Some(last) = pieces.last_mut() {
                last.push(' ');
            }
            for (n, piece) in pieces.iter().enumerate() {
                let head = if n == 0 { format!(" {:<10}", field.label) } else { " ".repeat(11) };
                let head_style = if n == 0 { label } else { Style::new() };
                lines.push(Line::from(vec![Span::styled(head, head_style), Span::raw("  "), Span::raw(piece.clone())]));
            }
            if focused && field.typed {
                let last = pieces.last().map_or(0, |p| Line::raw(p.as_str()).width());
                cursor = Some((14 + last as u16, lines.len() as u16));
            }
        }
        lines.push(Line::default());
        let hint = self.hint();
        for piece in textwrap::wrap(&hint, width as usize - 4) {
            lines.push(Line::styled(format!(" {piece}"), Style::new().fg(Color::Yellow)));
        }
        for piece in textwrap::wrap(&self.notice, width as usize - 4) {
            lines.push(Line::styled(format!(" {piece}"), Style::new().fg(Color::Green)));
        }
        if !self.unavailable.is_empty() {
            for piece in textwrap::wrap(&format!("Not available: {}", self.unavailable.join("; ")), width as usize - 4) {
                lines.push(Line::styled(format!(" {piece}"), dim));
            }
        }
        for piece in textwrap::wrap(&self.error, width as usize - 4) {
            lines.push(Line::styled(format!(" {piece}"), Style::new().fg(Color::Red)));
        }
        let keys = match self.purpose {
            Purpose::Edit(_) => " ↑↓ · ←→ · Space · ^E definition · ^D delete · Enter save · Esc",
            Purpose::New => " ↑↓ field · ←→ choose · Space tick · Enter create · Esc",
            Purpose::Folder | Purpose::Definition(_) => " Enter save · Ctrl-U clear · Esc cancel",
            Purpose::Access => " ↑↓ field · ←→ choose · Enter save · Esc cancel",
            Purpose::Tool(_) => " ↑↓ field · ←→ type · Ctrl-T test · Enter save · Esc",
            Purpose::Connection(_) => " ↑↓ field · ←→ type · Ctrl-T test · Enter save · Esc",
            Purpose::Panel(_) => " ↑↓ field · ←→ choose · Ctrl-T test · Enter save · Esc",
        };
        lines.push(Line::styled(keys, dim));
        let title = self.title();
        let height = (lines.len() as u16 + 2).min(screen.height);
        let area = Rect {
            x: screen.x + (screen.width.saturating_sub(width)) / 2,
            y: screen.y + (screen.height.saturating_sub(height)) / 2,
            width,
            height,
        };
        // In a short window, scroll so the field in focus stays visible.
        let scroll = focus_line.saturating_sub(height.saturating_sub(4));
        f.render_widget(Clear, area);
        f.render_widget(Paragraph::new(lines).scroll((scroll, 0)).block(Block::bordered().title(title)), area);
        if let Some((x, y)) = cursor {
            let y = y.saturating_sub(scroll).min(height.saturating_sub(2));
            f.set_cursor_position((area.x + x.min(width - 2), area.y + y));
        }
    }
}
