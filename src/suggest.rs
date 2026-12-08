//! What the popup above the input offers: commands, then what each one expects.

/// Commands in menu order: Enter on a bare `/` takes the first, so it is a harmless one.
pub const COMMANDS: [(&str, &str); 26] = [
    ("/discuss", "talk first, no changes"),
    ("/solve", "work on it until agreed"),
    ("/synth", "one member sums up"),
    ("/new", "add a member"),
    ("/team", "add a ready-made team"),
    ("/edit", "change a member"),
    ("/show", "read a member's definition"),
    ("/remove", "remove a member"),
    ("/model", "change a member's model"),
    ("/tools", "what a member may do"),
    ("/definition", "edit a member's definition"),
    ("/activity", "what a member has been doing"),
    ("/stop", "stop all running turns"),
    ("/models", "list a connection's models"),
    ("/work", "set the work folder"),
    ("/panel", "a program beside the chat"),
    ("/look", "send the panel's screen to the council"),
    ("/settings", "connections, tools, panels, guest access"),
    ("/invite", "link for an outside guest"),
    ("/guests", "who is in; allow or block"),
    ("/revoke", "remove a guest"),
    ("/rewind", "start over from an earlier message"),
    ("/clear", "start the discussion over"),
    ("/update", "is there a newer council?"),
    ("/help", "all commands"),
    ("/quit", "leave"),
];

/// Useless without more: Enter in the menu only fills these in.
const NEEDS_TEXT: [&str; 8] = ["/edit", "/show", "/remove", "/model", "/tools", "/models", "/revoke", "/definition"];
/// Enter fills these in unless the whole name was typed.
const TAKES_TEXT: [&str; 4] = ["/discuss", "/solve", "/invite", "/look"];

const TOOLS: [(&str, &str); 11] = [
    ("Read", "read files"),
    ("Grep", "search inside files"),
    ("Glob", "find files by name"),
    ("Edit", "change files"),
    ("Write", "create files"),
    ("Bash", "run any command"),
    ("WebSearch", "search the web"),
    ("WebFetch", "open web pages"),
    ("Agent", "subagents for background work"),
    ("Skill", "use the shared skills"),
    ("none", "no tools at all"),
];

/// What the room knows that can be offered.
#[derive(Default)]
pub struct Known {
    /// Name, "connection/model", tools.
    pub members: Vec<(String, String, String)>,
    /// Name and its listed models.
    pub connections: Vec<(String, Vec<String>)>,
    /// Team name and what it is for.
    pub teams: Vec<(String, String)>,
    pub guests: Vec<String>,
    /// Panel name and its command.
    pub panels: Vec<(String, String)>,
    /// Your own tools: entry and what it is.
    pub extras: Vec<(String, String)>,
}

pub struct Menu {
    /// What to type here.
    pub usage: String,
    /// Value and explanation.
    pub items: Vec<(String, String)>,
    /// Whether the first item is highlighted before any arrow key.
    pub auto: bool,
    /// Characters at the end of the input that a chosen item replaces.
    word: usize,
    commands: bool,
}

pub enum Enter {
    /// Replace the input with this and wait.
    Fill(String),
    /// Send this.
    Run(String),
}

impl Menu {
    /// The input with the word being typed swapped for item `at`.
    pub fn filled(&self, input: &str, at: usize) -> String {
        let keep = input.chars().count() - self.word;
        let mut out: String = input.chars().take(keep).collect();
        out.push_str(&self.items[at].0);
        if !out.ends_with('/') || self.commands {
            out.push(' ');
        }
        out
    }

    /// What Enter does with item `at` highlighted.
    pub fn enter(&self, input: &str, at: usize) -> Enter {
        let value = self.items[at].0.as_str();
        let word: String = input.chars().skip(input.chars().count() - self.word).collect();
        let exact = word == value;
        if self.commands {
            let fill = NEEDS_TEXT.contains(&value) || (TAKES_TEXT.contains(&value) && !exact);
            return if fill { Enter::Fill(self.filled(input, at)) } else { Enter::Run(value.to_string()) };
        }
        if exact { Enter::Run(input.to_string()) } else { Enter::Fill(self.filled(input, at)) }
    }
}

fn matching(options: Vec<(String, String)>, word: &str) -> Vec<(String, String)> {
    let low = word.to_lowercase();
    let mut found: Vec<(String, String)> = options.into_iter().filter(|(v, _)| v.to_lowercase().starts_with(&low)).collect();
    // A word typed in full comes first, so Enter sends it.
    found.sort_by_key(|(v, _)| v != word);
    found
}

fn folders(word: &str) -> Vec<(String, String)> {
    let (parent, _) = word.rsplit_once('/').map_or(("", word), |(p, n)| (&word[..p.len() + 1], n));
    let home = crate::os::home().map(|h| h.display().to_string()).unwrap_or_default();
    let real = match parent.strip_prefix('~') {
        Some(rest) => format!("{home}{rest}"),
        None if parent.is_empty() => ".".to_string(),
        None => parent.to_string(),
    };
    let Ok(dir) = std::fs::read_dir(real) else { return vec![] };
    let mut names: Vec<String> = dir
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| !n.starts_with('.') && !n.contains(' '))
        .collect();
    names.sort();
    names.into_iter().take(200).map(|n| (format!("{parent}{n}/"), String::new())).collect()
}

/// The popup for the input as it stands, with the cursor at its end.
pub fn menu(input: &str, known: &Known) -> Option<Menu> {
    let word = input.rsplit(char::is_whitespace).next().unwrap_or("");
    let at_names = || {
        let everyone = std::iter::once(("@all".to_string(), "everyone".to_string()));
        let members = known.members.iter().map(|(n, model, _)| (format!("@{n}"), model.clone()));
        members.chain(everyone).collect::<Vec<_>>()
    };
    let make = |usage: &str, items: Vec<(String, String)>, word: &str, auto: bool| {
        Some(Menu { usage: usage.to_string(), items, auto, word: word.chars().count(), commands: false })
    };

    if !input.starts_with('/') {
        let found = matching(at_names(), word);
        return if word.starts_with('@') && !found.is_empty() { make("who to ask", found, word, true) } else { None };
    }
    let Some((command, rest)) = input.split_once(char::is_whitespace) else {
        let options = COMMANDS.iter().map(|(c, what)| (c.to_string(), what.to_string())).collect();
        let found: Vec<(String, String)> = matching(options, input);
        let usage = "↑↓ choose · Enter · Tab fills · Esc";
        return (!found.is_empty())
            .then(|| Menu { usage: usage.to_string(), items: found, auto: true, word: input.chars().count(), commands: true });
    };

    // Words already finished, before the one being typed.
    let done: Vec<&str> = rest[..rest.len() - word.len()].split_whitespace().collect();
    let members = |note: fn(&(String, String, String)) -> String| {
        known.members.iter().map(|m| (m.0.clone(), note(m))).collect::<Vec<_>>()
    };
    // A list to pick from: highlighted at once when something has to be picked.
    let pick = |usage: &str, options: Vec<(String, String)>, required: bool| {
        make(usage, matching(options, word), word, required || !word.is_empty())
    };
    // Free text: only names starting with @ are offered.
    let text = |usage: &str| {
        let found = if word.starts_with('@') { matching(at_names(), word) } else { vec![] };
        make(usage, found, word, true)
    };

    match (command, done.len()) {
        ("/tools", 0) => pick("/tools <member>: whose?", members(|m| m.2.clone()), true),
        ("/tools", _) => {
            // Tools may be separated by commas as well as spaces.
            let word = word.rsplit(',').next().unwrap_or("");
            let chosen: Vec<&str> = rest.split([' ', ',']).collect();
            let builtin = TOOLS.iter().map(|(t, d)| (t.to_string(), d.to_string()));
            let all = (done.len() == 1).then(|| ("all".to_string(), "every tool, no permission checks".to_string()));
            let options = all.into_iter().chain(builtin).chain(known.extras.iter().cloned());
            let options = options.filter(|(t, _)| !chosen.contains(&t.as_str()) || t == word).collect();
            let usage = match done.len() {
                1 if word.is_empty() => "Enter: tick boxes · ↓ or type: list tools",
                _ => "more tools, or Enter to set exactly these",
            };
            make(usage, matching(options, word), word, !word.is_empty())
        }
        ("/model", 0) => pick("/model <member>: whose?", members(|m| m.1.clone()), true),
        ("/model", 1) => {
            let options = known.connections.iter().flat_map(|(c, models)| {
                let all = models.iter().map(move |m| (format!("{c}/{m}"), String::new()));
                std::iter::once((c.clone(), "its default model".to_string())).chain(all)
            });
            pick("connection/model, any model name, or Enter", options.collect(), false)
        }
        ("/edit", 0) => pick("/edit <member>", members(|m| m.1.clone()), true),
        ("/show", 0) => pick("/show <member>", members(|m| m.1.clone()), true),
        ("/remove", 0) => pick("/remove <member>", members(|m| m.1.clone()), true),
        ("/models", 0) => {
            let options = known.connections.iter().map(|(c, _)| (c.clone(), String::new())).collect();
            pick("/models <connection>", options, true)
        }
        ("/revoke", 0) => {
            let options = known.guests.iter().map(|g| (g.clone(), "guest".to_string())).collect();
            let usage = if known.guests.is_empty() { "there are no guests" } else { "/revoke <guest>" };
            pick(usage, options, true)
        }
        ("/guests", 0) => {
            let options = [("allow", "members that can act read guests too"), ("block", "the safe default")];
            let options = options.map(|(v, d)| (v.to_string(), d.to_string())).to_vec();
            pick("Enter lists guests · or choose", options, false)
        }
        ("/team", 0) => {
            let own = [
                ("save", "keep these members as a team"),
                ("design", "describe one to be made"),
                ("remove", "take a team out of this room"),
                ("delete", "delete a team you saved"),
            ];
            let own = own.map(|(v, d)| (v.to_string(), d.to_string()));
            pick("Enter: browse teams · or choose", known.teams.iter().cloned().chain(own).collect(), false)
        }
        ("/team", 1) if rest.starts_with("save") => make("a name for the team", vec![], word, false),
        ("/team", 1) if rest.starts_with("remove") => {
            let everyone = std::iter::once(("all".to_string(), "every member".to_string()));
            pick("whose members leave", everyone.chain(known.teams.iter().cloned()).collect(), true)
        }
        ("/team", 1) if rest.starts_with("delete") => pick("which saved team", known.teams.clone(), true),
        ("/team", _) if rest.starts_with("design") => make("who should be in it, and what for", vec![], word, false),
        ("/invite", 0) => make("a name for the guest, then Enter", vec![], word, false),
        ("/panel", 0) => {
            let own = [
                ("next", "the next open panel"),
                ("tile", "all open panels side by side, and back"),
                ("hide", "leave it running, out of sight"),
                ("close", "end the program"),
                ("move", "right of the chat, or below it"),
                ("zoom", "the whole screen, and back"),
                ("new", "add a panel"),
                ("edit", "change a panel"),
                ("remove", "delete a panel"),
            ];
            let own = own.map(|(v, d)| (v.to_string(), d.to_string()));
            pick("Enter: list panels · or choose", known.panels.iter().cloned().chain(own).collect(), false)
        }
        ("/panel", 1) if matches!(done[0], "edit" | "remove" | "close") => {
            pick("which panel", known.panels.clone(), done[0] != "close")
        }
        ("/activity", 0) => pick("whose · Enter alone: back to the chat", members(|m| m.1.clone()), false),
        ("/definition", 0) => pick("/definition <member>", members(|m| m.1.clone()), true),
        ("/folder", 0) => make("folder · Tab completes · empty clears", folders(word), word, false),
        ("/settings", 0) => {
            let all = [
                ("connection", "a way to reach models"),
                ("tool", "a command-line tool or MCP server"),
                ("panel", "a program beside the chat"),
                ("guests", "how outside guests reach the room"),
                ("panelkey", "change the key that controls panels"),
            ];
            let all = all.map(|(v, d)| (v.to_string(), d.to_string())).to_vec();
            pick("Enter: the settings screen · or choose", all, false)
        }
        ("/settings", 1) if matches!(done[0], "connection" | "tool" | "panel") => {
            let all = [("new", "add one"), ("edit", "change one"), ("remove", "delete one")];
            pick("do what", all.map(|(v, d)| (v.to_string(), d.to_string())).to_vec(), true)
        }
        ("/settings", 2) if matches!(done[1], "edit" | "remove") => {
            let named = |name: &String| (name.clone(), String::new());
            let all: Vec<(String, String)> = match done[0] {
                "connection" => known.connections.iter().map(|c| named(&c.0)).collect(),
                // Entries are `kind:name`.
                "tool" => known.extras.iter().map(|(id, what)| (id.split(':').next_back().unwrap_or(id).to_string(), what.clone())).collect(),
                _ => known.panels.clone(),
            };
            pick("which one", all, true)
        }
        ("/look", _) => text("what to ask about what the panel shows"),
        ("/synth", 0) => pick("Enter, or choose who sums up", at_names(), false),
        ("/discuss", _) => text("type the topic · @name first picks who"),
        ("/solve", _) => text("[rounds] what to solve · @name picks who"),
        ("/new", _) => text("name [connection/model] what it should be"),
        ("/work", 0) => make("folder · Tab completes · empty clears", folders(word), word, false),
        ("/rewind", 0) => make("how many of your messages to go back", vec![], word, false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn known() -> Known {
        Known {
            members: vec![
                ("alex".into(), "anthropic/sonnet".into(), "Read".into()),
                ("jake".into(), "anthropic/opus".into(), "Bash".into()),
            ],
            connections: vec![("anthropic".into(), vec!["sonnet".into()])],
            guests: vec![],
            panels: vec![],
            teams: vec![],
            extras: vec![("cli:wr".into(), "command `wr`".into())],
        }
    }

    fn values(input: &str) -> Vec<String> {
        menu(input, &known()).map(|m| m.items.into_iter().map(|i| i.0).collect()).unwrap_or_default()
    }

    fn enter(input: &str) -> (bool, String) {
        match menu(input, &known()).unwrap().enter(input, 0) {
            Enter::Fill(s) => (false, s),
            Enter::Run(s) => (true, s),
        }
    }

    #[test]
    fn leads_through_tools() {
        assert_eq!(enter("/tool"), (false, "/tools ".into()));
        assert_eq!(values("/tools "), ["alex", "jake"]);
        assert_eq!(enter("/tools j"), (false, "/tools jake ".into()));
        assert!(!menu("/tools jake ", &known()).unwrap().auto, "Enter must open the form");
        assert_eq!(enter("/tools jake ba"), (false, "/tools jake Bash ".into()));
        assert_eq!(enter("/tools jake Read,Gr"), (false, "/tools jake Read,Grep ".into()));
        assert!(!values("/tools jake Read ").contains(&"Read".to_string()));
    }

    #[test]
    fn sends_what_is_complete() {
        assert_eq!(enter("/show alex"), (true, "/show alex".into()));
        assert_eq!(enter("/solve"), (true, "/solve".into()));
        assert_eq!(enter("/new"), (true, "/new".into()));
        assert_eq!(enter("hi @ja"), (false, "hi @jake ".into()));
        assert_eq!(enter("hi @jake"), (true, "hi @jake".into()));
        assert!(menu("plain words", &known()).is_none());
        assert!(values("/solve fix the ").is_empty());
        assert_eq!(values("/settings tool edit "), ["wr"]);
        assert_eq!(values("/settings connection remove "), ["anthropic"]);
        assert!(values("/panel ").contains(&"zoom".to_string()));
    }
}
