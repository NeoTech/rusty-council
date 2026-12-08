//! Everything on disk. Agent folders hold only the persona; provider, model,
//! permissions and session state live outside them, where agents cannot write.

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Claude,
    Codex,
    Gemini,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Provider {
    pub kind: Kind,
    /// Executable to run; defaults to the kind's usual name.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// Anthropic-compatible endpoint (claude kind only).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_url: Option<String>,
    /// NAME of the environment variable holding the key for `base_url`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token_env: Option<String>,
    /// Local server: models are discovered, no key needed.
    #[serde(default)]
    pub local: bool,
    /// Suggested model names. Any other name is accepted too.
    #[serde(default)]
    pub models: Vec<String>,
}

impl Provider {
    /// Claude on its own service, whose members start with every tool and no
    /// permission checks. Other servers and CLIs start with less.
    pub fn full_access(&self) -> bool {
        self.kind == Kind::Claude && self.base_url.is_none()
    }
}

impl Provider {
    pub fn binary(&self) -> &str {
        self.command.as_deref().unwrap_or(match self.kind {
            Kind::Claude => "claude",
            Kind::Codex => "codex",
            Kind::Gemini => "gemini",
        })
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub default_provider: String,
    pub default_model: String,
    /// Who writes `/synth`; empty means the first member.
    pub chair: String,
    /// Shared skills folder, relative to the room or absolute.
    pub skills_dir: String,
    /// Agent-to-agent @mention follow-ups allowed per message from you.
    pub max_hops: u32,
    /// Most discussion rounds `/solve` runs before summing up anyway.
    pub max_rounds: u32,
    pub max_parallel: usize,
    pub turn_budget_usd: f64,
    pub room_budget_usd: f64,
    pub turn_timeout_secs: u64,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            default_provider: "anthropic".into(),
            default_model: "sonnet".into(),
            chair: String::new(),
            skills_dir: "skills".into(),
            max_hops: 2,
            max_rounds: 4,
            max_parallel: 4,
            turn_budget_usd: 0.50,
            room_budget_usd: 10.0,
            turn_timeout_secs: 300,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Member {
    pub provider: String,
    pub model: String,
    /// Claude tool names. Codex and Gemini only distinguish read-only from writing.
    #[serde(default)]
    pub tools: Vec<String>,
    /// Run this member's CLI with all permission checks off.
    #[serde(default)]
    pub skip_permissions: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub session: Option<String>,
    /// Last transcript seq this agent has been shown.
    pub cursor: u64,
    pub spent_usd: f64,
    /// The CLI reports a running total per session; used to get per-turn cost.
    pub session_cost_usd: f64,
}

const CONNECTIONS_HEADER: &str = "\
# Model connections, shared by all your rooms. Manage them in council with Ctrl-S.
# token_env is the NAME of an environment variable. Never put a key in this file.

";

/// What a new installation starts with. Servers are added from the settings screen.
const CONNECTIONS_DEFAULT: &str = r#"
[connections.anthropic]
kind = "claude"
models = ["fable", "opus", "sonnet", "haiku"]

[connections.openai]
kind = "codex"

[connections.gemini]
kind = "gemini"
"#;

/// Outside every room, so neither an agent nor a cloned project can add one.
pub fn connections_path() -> Result<PathBuf> {
    let base = crate::os::config_home().context("no home folder is set")?;
    Ok(base.join("council").join("connections.toml"))
}

const COUNCIL_TOML: &str = r#"default_provider = "anthropic"
default_model = "sonnet"
chair = ""                # who writes /synth; empty = first member
skills_dir = "skills"     # shared by every agent
max_hops = 2              # agent-to-agent @mention follow-ups per message
max_rounds = 4            # discussion rounds /solve may run
max_parallel = 4
turn_budget_usd = 0.50    # claude providers on Anthropic only
room_budget_usd = 10.0
turn_timeout_secs = 300
"#;

#[derive(Serialize, Deserialize)]
struct ConnectionsFile {
    #[serde(default)]
    connections: BTreeMap<String, Provider>,
}

pub struct Room {
    pub root: PathBuf,
    pub settings: Settings,
    pub providers: BTreeMap<String, Provider>,
    /// Your command-line tools and MCP servers.
    pub extras: BTreeMap<String, crate::extras::Extra>,
    /// Programs you can open beside the chat.
    pub panels: crate::panels::Panels,
}

impl Room {
    /// Open a room, creating the folder and default config on first use.
    pub fn open(dir: &Path) -> Result<Room> {
        for sub in ["agents", "members", "state"] {
            fs::create_dir_all(dir.join(sub))?;
        }
        let root = crate::os::canonical(dir)?;
        let file = connections_path()?;
        if let Some(folder) = file.parent() {
            fs::create_dir_all(folder)?;
        }
        write_if_missing(&file, &format!("{CONNECTIONS_HEADER}{}", CONNECTIONS_DEFAULT.trim_start()))?;
        write_if_missing(&root.join("council.toml"), COUNCIL_TOML)?;
        let settings: Settings = read_toml(&root.join("council.toml"))?;
        let providers = read_toml::<ConnectionsFile>(&file)?.connections;
        let room = Room { root, settings, providers, extras: crate::extras::load()?, panels: crate::panels::load()? };
        fs::create_dir_all(room.skills_dir())?;
        Ok(room)
    }

    /// Name who plans and sums up, keeping the rest of council.toml as it is.
    pub fn set_chair(&mut self, name: &str) -> Result<()> {
        let path = self.root.join("council.toml");
        let text = fs::read_to_string(&path)?;
        let line = format!("chair = \"{name}\"");
        let mut lines: Vec<String> = text.lines().map(String::from).collect();
        match lines.iter_mut().find(|l| l.trim_start().starts_with("chair")) {
            Some(found) => *found = line,
            None => lines.insert(0, line),
        }
        fs::write(&path, lines.join("\n") + "\n")?;
        self.settings.chair = name.to_string();
        Ok(())
    }

    pub fn save_connections(&self) -> Result<()> {
        let file = ConnectionsFile { connections: self.providers.clone() };
        let path = connections_path()?;
        fs::write(&path, format!("{CONNECTIONS_HEADER}{}", toml::to_string(&file)?))
            .with_context(|| format!("writing {}", path.display()))
    }

    pub fn skills_dir(&self) -> PathBuf {
        self.root.join(&self.settings.skills_dir)
    }

    pub fn agent_dir(&self, name: &str) -> PathBuf {
        self.root.join("agents").join(name)
    }

    /// Folder the members work on together, if one is set.
    pub fn workspace(&self) -> Option<PathBuf> {
        let text = fs::read_to_string(self.root.join("workspace")).ok()?;
        Some(PathBuf::from(text.trim())).filter(|p| p.is_dir())
    }

    /// Set or clear (empty input) the work folder. Creates it if missing.
    pub fn set_workspace(&self, input: &str) -> Result<Option<PathBuf>> {
        let file = self.root.join("workspace");
        let input = input.trim();
        if input.is_empty() {
            if file.exists() {
                fs::remove_file(file)?;
            }
            return Ok(None);
        }
        let home = crate::os::home().map(|h| h.display().to_string()).unwrap_or_default();
        let path = match input.strip_prefix('~') {
            Some(rest) => PathBuf::from(format!("{home}{rest}")),
            None => PathBuf::from(input),
        };
        fs::create_dir_all(&path).with_context(|| format!("cannot create {}", path.display()))?;
        let path = crate::os::canonical(&path)?;
        if !home.is_empty() && Path::new(&home).starts_with(&path) {
            bail!("pick a project folder, not your home folder or one above it");
        }
        // The room may sit inside the work folder (it is protected from edits),
        // but not the other way round.
        if path.starts_with(&self.root) {
            bail!("the work folder cannot be inside the room");
        }
        fs::write(file, path.display().to_string())?;
        Ok(Some(path))
    }

    /// Where the readable chat log goes: the work folder, else next to the room.
    pub fn history_path(&self) -> PathBuf {
        let folder = self.workspace().or_else(|| self.root.parent().map(Path::to_path_buf));
        folder.unwrap_or_else(|| self.root.clone()).join("council-chat.md")
    }

    pub fn provider(&self, name: &str) -> Result<&Provider> {
        self.providers
            .get(name)
            .with_context(|| format!("no connection called '{name}' (Ctrl-S to manage them)"))
    }

    pub fn members(&self) -> BTreeMap<String, Member> {
        let Ok(dir) = fs::read_dir(self.root.join("members")) else {
            return BTreeMap::new();
        };
        dir.flatten()
            .filter_map(|e| {
                let path = e.path();
                let name = path.file_name()?.to_str()?.strip_suffix(".toml")?.to_string();
                Some((name, read_toml(&path).ok()?))
            })
            .collect()
    }

    pub fn save_member(&self, name: &str, member: &Member) -> Result<()> {
        let path = self.root.join("members").join(format!("{name}.toml"));
        fs::write(path, toml::to_string(member)?)?;
        Ok(())
    }

    pub fn state(&self, name: &str) -> State {
        fs::read_to_string(self.root.join("state").join(format!("{name}.json")))
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save_state(&self, name: &str, state: &State) -> Result<()> {
        let path = self.root.join("state").join(format!("{name}.json"));
        fs::write(path, serde_json::to_string_pretty(state)?)?;
        Ok(())
    }

    /// Create the agent folder and link the shared skills into it.
    pub fn prepare_agent_dir(&self, name: &str) -> Result<PathBuf> {
        let dir = self.agent_dir(name);
        let target = if Path::new(&self.settings.skills_dir) == Path::new("skills") {
            PathBuf::from("../../../skills")
        } else {
            self.skills_dir()
        };
        for sub in [".claude", ".agents"] {
            fs::create_dir_all(dir.join(sub))?;
            let link = dir.join(sub).join("skills");
            if fs::symlink_metadata(&link).is_err() {
                crate::os::link_dir(&target, &link)?;
            }
        }
        Ok(dir)
    }

    /// Retire a member. Nothing is deleted: files move under `removed/`.
    pub fn remove_member(&self, name: &str) -> Result<PathBuf> {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or(Duration::ZERO)
            .as_secs();
        let dest = self.root.join("removed").join(format!("{name}-{stamp}"));
        fs::create_dir_all(&dest)?;
        for (from, to) in [
            (self.agent_dir(name), dest.join("agent")),
            (self.root.join("members").join(format!("{name}.toml")), dest.join("member.toml")),
            (self.root.join("state").join(format!("{name}.json")), dest.join("state.json")),
        ] {
            if from.exists() {
                fs::rename(from, to)?;
            }
        }
        Ok(dest)
    }
}

pub fn validate_name(name: &str) -> Result<()> {
    let ok = !name.is_empty()
        && name.len() <= 24
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_');
    if !ok {
        bail!("name must be 1-24 chars of a-z, 0-9, - or _, starting with a letter");
    }
    if ["all", "you", "human", "system", "council"].contains(&name) {
        bail!("'{name}' is reserved");
    }
    Ok(())
}

fn write_if_missing(path: &Path, content: &str) -> Result<()> {
    if !path.exists() {
        fs::write(path, content)?;
    }
    Ok(())
}

fn read_toml<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let text = fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))
}
