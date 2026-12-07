//! Tools you add yourself: command-line programs and MCP servers.
//!
//! Defined once in your own config folder, then ticked per member, where they
//! appear in the member's tool list as `cli:<name>` or `mcp:<name>`.

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Cli,
    Mcp,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Extra {
    pub kind: Kind,
    /// cli: the command a member may run, with any fixed first arguments.
    /// mcp: the server program and its arguments.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub command: String,
    /// mcp over http.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub url: String,
    /// NAMES of environment variables: passed to an mcp program, or the first
    /// one sent as a bearer token to an mcp URL. Never the values.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub vars: Vec<String>,
    /// What it is for; members are told.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
}

impl Extra {
    /// How it is written in a member's tool list.
    pub fn id(&self, name: &str) -> String {
        match self.kind {
            Kind::Cli => format!("cli:{name}"),
            Kind::Mcp => format!("mcp:{name}"),
        }
    }

    pub fn summary(&self) -> String {
        match (self.kind, self.url.is_empty()) {
            (Kind::Cli, _) => format!("command `{}`", self.command),
            (Kind::Mcp, true) => format!("MCP: {}", self.command),
            (Kind::Mcp, false) => format!("MCP: {}", self.url),
        }
    }

    pub fn status(&self) -> String {
        if let Some(var) = self.vars.iter().find(|v| std::env::var_os(v).is_none()) {
            return format!("${var} not set");
        }
        if !self.url.is_empty() {
            return "not tested".to_string();
        }
        let program = split_words(&self.command).into_iter().next().unwrap_or_default();
        match crate::providers::which(&program) {
            Some(_) => format!("{program} found"),
            None => format!("{program} not installed"),
        }
    }

    pub fn validate(&self) -> Result<()> {
        match self.kind {
            Kind::Cli => {
                if self.command.trim().is_empty() {
                    bail!("enter the command, like `git log` or `wrangler`");
                }
                // These would change the meaning of the permission rule.
                if self.command.contains([',', '(', ')', '*', ':', ';', '|', '&', '\n']) {
                    bail!("the command may not contain , ( ) * : ; | or &");
                }
            }
            Kind::Mcp if self.url.is_empty() && self.command.trim().is_empty() => {
                bail!("enter the server's command or URL");
            }
            Kind::Mcp if !self.url.is_empty() && !self.url.starts_with("http") => {
                bail!("the URL must start with http:// or https://");
            }
            Kind::Mcp => {}
        }
        // Catch a pasted key before it lands in a file.
        let name = |v: &String| v.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_');
        if !self.vars.iter().all(name) {
            bail!("Env vars are the NAMES of environment variables, like GITHUB_TOKEN, not their values");
        }
        Ok(())
    }

    /// The entry claude's `--mcp-config` wants. `${VAR}` is filled in by claude,
    /// so no secret is written or shown on a command line.
    pub fn mcp_server(&self) -> Result<serde_json::Value> {
        if let Some(var) = self.vars.iter().find(|v| std::env::var_os(v).is_none()) {
            bail!("set ${var} before starting council");
        }
        if !self.url.is_empty() {
            let mut server = serde_json::json!({"type": "http", "url": self.url});
            if let Some(var) = self.vars.first() {
                server["headers"] = serde_json::json!({"Authorization": format!("Bearer ${{{var}}}")});
            }
            return Ok(server);
        }
        let mut words = split_words(&self.command).into_iter();
        let program = words.next().context("empty MCP command")?;
        let env: BTreeMap<&str, String> = self.vars.iter().map(|v| (v.as_str(), format!("${{{v}}}"))).collect();
        Ok(serde_json::json!({"command": program, "args": words.collect::<Vec<_>>(), "env": env}))
    }
}

/// Split a command line, honouring single and double quotes.
pub fn split_words(line: &str) -> Vec<String> {
    let (mut words, mut word, mut quote, mut started) = (Vec::new(), String::new(), None, false);
    for c in line.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => word.push(c),
            None if c == '"' || c == '\'' => (quote, started) = (Some(c), true),
            None if c.is_whitespace() => {
                if started {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            None => {
                word.push(c);
                started = true;
            }
        }
    }
    if started {
        words.push(word);
    }
    words
}

#[derive(Default, Serialize, Deserialize)]
struct File {
    #[serde(default)]
    tools: BTreeMap<String, Extra>,
}

fn path() -> Result<PathBuf> {
    Ok(crate::config::connections_path()?.with_file_name("tools.toml"))
}

pub fn load() -> Result<BTreeMap<String, Extra>> {
    let path = path()?;
    if !path.exists() {
        return Ok(BTreeMap::new());
    }
    let text = std::fs::read_to_string(&path)?;
    let file: File = toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
    Ok(file.tools)
}

pub fn save(tools: &BTreeMap<String, Extra>) -> Result<()> {
    let path = path()?;
    if let Some(folder) = path.parent() {
        std::fs::create_dir_all(folder)?;
    }
    let header = "# Command-line tools and MCP servers members can be given. Manage with Ctrl-S.\n\n";
    let body = toml::to_string(&File { tools: tools.clone() })?;
    std::fs::write(&path, format!("{header}{body}")).with_context(|| format!("writing {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_and_validates() {
        assert_eq!(split_words("npx -y 'a b' \"\" c"), ["npx", "-y", "a b", "", "c"]);
        let mut extra = Extra { kind: Kind::Cli, command: "git log".into(), url: String::new(), vars: vec![], note: String::new() };
        assert!(extra.validate().is_ok());
        for bad in ["git; rm", "a),Bash", "x:*"] {
            extra.command = bad.into();
            assert!(extra.validate().is_err(), "{bad}");
        }
    }
}
