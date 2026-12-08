//! Council templates: whole teams, built in, saved from a room or designed on request.

use crate::config::validate_name;
use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

const BUILT_IN: [(&str, &str); 4] = [
    ("dev", include_str!("teams/dev.toml")),
    ("marketing", include_str!("teams/marketing.toml")),
    ("research", include_str!("teams/research.toml")),
    ("review", include_str!("teams/review.toml")),
];

/// Checkbox names and the tools they stand for.
const ACCESS: [(&str, &[&str]); 6] = [
    ("read", &["Read", "Grep", "Glob"]),
    ("edit", &["Edit", "Write"]),
    ("run", &["Bash"]),
    ("web", &["WebSearch", "WebFetch"]),
    ("agent", &["Agent"]),
    ("skill", &["Skill"]),
];

/// A designed team is a model's suggestion, so its access list never says run.
/// Members on the Claude login get every tool whatever the list says.
const DESIGNABLE: [&str; 5] = ["read", "edit", "web", "agent", "skill"];
const MOST: usize = 12;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Seat {
    pub name: String,
    pub role: String,
    #[serde(default)]
    pub access: Vec<String>,
    /// Plans the work and sums up.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub lead: bool,
    /// Your own tools, as `cli:name` or `mcp:name`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<String>,
    /// Set in teams saved from a room.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub persona: String,
}

impl Seat {
    /// Claude tool names for the ticked access, plus your own tools.
    pub fn tool_list(&self) -> Vec<String> {
        let ticked = ACCESS.iter().filter(|(a, _)| self.access.iter().any(|x| x == a));
        let builtin = ticked.flat_map(|(_, tools)| tools.iter().map(|t| t.to_string()));
        builtin.chain(self.tools.iter().filter(|t| t.contains(':')).cloned()).collect()
    }
}

/// The access names a tool list amounts to.
pub fn access_of(tools: &[String]) -> Vec<String> {
    let held = ACCESS.iter().filter(|(_, list)| list.iter().any(|t| tools.iter().any(|x| x == t)));
    held.map(|(a, _)| a.to_string()).collect()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Template {
    pub description: String,
    #[serde(rename = "member")]
    pub members: Vec<Seat>,
}

impl Template {
    fn check(&self) -> Result<()> {
        if self.members.is_empty() || self.members.len() > MOST {
            bail!("a team has 1 to {MOST} members");
        }
        for (i, seat) in self.members.iter().enumerate() {
            validate_name(&seat.name)?;
            if self.members[..i].iter().any(|s| s.name == seat.name) {
                bail!("two members are called {}", seat.name);
            }
        }
        Ok(())
    }

    /// Does it come with its own choice of models?
    pub fn has_models(&self) -> bool {
        self.members.iter().any(|s| s.model.is_some())
    }
}

/// Your own teams, outside any room so a cloned project cannot add one.
fn folder() -> Result<PathBuf> {
    Ok(crate::config::connections_path()?.with_file_name("teams"))
}

fn read(text: &str) -> Result<Template> {
    let team: Template = toml::from_str(text)?;
    team.check()?;
    Ok(team)
}

pub struct Entry {
    pub name: String,
    pub team: Template,
    pub yours: bool,
}

/// Built-in teams, then yours; yours replaces a built-in of the same name.
pub fn all() -> Vec<Entry> {
    let mut found: Vec<Entry> = BUILT_IN
        .iter()
        .filter_map(|(name, text)| Some(Entry { name: name.to_string(), team: read(text).ok()?, yours: false }))
        .collect();
    let files = folder().ok().and_then(|f| std::fs::read_dir(f).ok());
    let mut paths: Vec<PathBuf> = files.into_iter().flatten().flatten().map(|e| e.path()).collect();
    paths.sort();
    for path in paths {
        let Some(name) = path.file_name().and_then(|n| n.to_str()?.strip_suffix(".toml")) else { continue };
        let Some(team) = std::fs::read_to_string(&path).ok().and_then(|t| read(&t).ok()) else { continue };
        found.retain(|e| e.name != name);
        found.push(Entry { name: name.to_string(), team, yours: true });
    }
    found
}

pub fn find(name: &str) -> Result<Template> {
    let teams = all();
    let names: Vec<&str> = teams.iter().map(|e| e.name.as_str()).collect();
    let list = names.join(", ");
    teams.into_iter().find(|e| e.name == name).map(|e| e.team).with_context(|| format!("no team '{name}'. There are: {list}"))
}

pub fn save(name: &str, team: &Template) -> Result<PathBuf> {
    validate_name(name)?;
    // These are words of the /team command.
    if ["save", "design", "remove", "delete"].contains(&name) {
        bail!("'{name}' cannot be a team name");
    }
    team.check()?;
    let path = folder()?.join(format!("{name}.toml"));
    std::fs::create_dir_all(folder()?)?;
    std::fs::write(&path, toml::to_string(team)?).with_context(|| format!("writing {}", path.display()))?;
    Ok(path)
}

pub fn remove(name: &str) -> Result<()> {
    validate_name(name)?;
    std::fs::remove_file(folder()?.join(format!("{name}.toml"))).context("only your own teams can be removed")
}

pub fn design_prompt(wanted: &str) -> String {
    format!(
        "Design a council of AI agents that will work together in one chat. The human asked for:\n\
         <request>\n{wanted}\n</request>\n\n\
         Use as many members as the request says, else as few as do the job (at most {MOST}). Give them \
         clearly different responsibilities. Exactly one is the lead, who plans and sums up.\n\
         Reply with one JSON object and nothing else:\n\
         {{\"name\": \"short-slug\", \"description\": \"one line\", \"members\": [\
         {{\"name\": \"one lowercase word\", \"role\": \"one line\", \"lead\": false, \
         \"access\": [\"read\"], \"persona\": \"system prompt in the second person, under 100 words\"}}]}}\n\
         access is any of: read (files), edit (files), web (search), agent (background work), skill (shared skills)."
    )
}

/// A file-friendly name of at most 20 characters, cut between words.
fn short_name(title: &str) -> String {
    let lower = title.to_lowercase();
    let mut name = String::new();
    for word in lower.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()) {
        if name.is_empty() {
            name = word.chars().take(20).collect();
        } else if name.len() + 1 + word.len() <= 20 {
            name = format!("{name}-{word}");
        } else {
            break;
        }
    }
    name
}

/// Read a designed team from a model's reply. Returns its name and the team.
pub fn from_design(reply: &str) -> Result<(String, Template)> {
    #[derive(Deserialize)]
    struct Design {
        name: String,
        description: String,
        members: Vec<Seat>,
    }
    let (start, end) = (reply.find('{'), reply.rfind('}'));
    let json = match (start, end) {
        (Some(a), Some(b)) if a < b => &reply[a..=b],
        _ => bail!("the reply was not a team"),
    };
    let mut design: Design = serde_json::from_str(json).context("the reply was not a team")?;
    for seat in &mut design.members {
        seat.name = seat.name.trim().to_lowercase();
        seat.access.retain(|a| DESIGNABLE.contains(&a.as_str()));
        (seat.tools, seat.provider, seat.model) = (vec![], None, None);
    }
    let slug = short_name(&design.name);
    let slug = slug.as_str();
    let slug = if validate_name(slug).is_ok() { slug.to_string() } else { "team".to_string() };
    let team = Template { description: design.description, members: design.members };
    team.check()?;
    // Never overwrite a team that is already there.
    let taken: Vec<String> = all().into_iter().map(|e| e.name).collect();
    let name = std::iter::once(slug.clone())
        .chain((2..).map(|i| format!("{slug}-{i}")))
        .find(|n| !taken.contains(n))
        .context("no free name")?;
    Ok((name, team))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn built_in_teams_are_sound() {
        let sizes: Vec<usize> = BUILT_IN.iter().map(|(_, text)| read(text).unwrap().members.len()).collect();
        assert_eq!(sizes, [5, 4, 10, 3]);
        for (name, text) in BUILT_IN {
            let team = read(text).unwrap();
            assert_eq!(team.members.iter().filter(|s| s.lead).count(), 1, "{name} needs one lead");
        }
    }

    #[test]
    fn a_designed_team_cannot_run_commands() {
        let reply = r#"Here: {"name":"My Shop!","description":"d","members":[
            {"name":"Boss","role":"r","lead":true,"access":["read","run","nonsense"],"tools":["cli:x"],"persona":"p"}]}"#;
        let (name, team) = from_design(reply).unwrap();
        assert!(name.starts_with("my-shop"));
        assert_eq!(team.members[0].name, "boss");
        assert_eq!(team.members[0].tool_list(), ["Read", "Grep", "Glob"]);
        assert!(from_design("no json here").is_err());
        assert_eq!(short_name("Neighbourhood Food Festival"), "neighbourhood-food");
    }
}
