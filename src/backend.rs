//! One CLI process per turn: build the command, then normalise its JSON lines.

use crate::config::{Kind, Provider};
use crate::extras::{self, Extra};
use anyhow::{Context, Result, bail};
use serde_json::Value;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::thread;
use std::time::{Duration, Instant};

/// Process groups of running turns, for the last-resort exit path.
static LIVE: Mutex<Vec<u32>> = Mutex::new(Vec::new());

pub fn kill_all() {
    let mut victims = Vec::new();
    for pid in LIVE.lock().unwrap_or_else(|e| e.into_inner()).iter() {
        victims.extend(tree(*pid));
        signal(&[-(*pid as i32)], libc::SIGINT);
    }
    if !victims.is_empty() {
        thread::sleep(Duration::from_millis(500));
        signal(&victims, libc::SIGKILL);
    }
}

/// A process and all its descendants. The CLIs start commands in process groups
/// of their own, so signalling the CLI's group alone would leave those running.
fn tree(root: u32) -> Vec<i32> {
    let mut parents = Vec::new();
    for entry in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse::<i32>().ok()) else { continue };
        let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else { continue };
        // "pid (name) state ppid ..." where the name may contain spaces.
        let ppid = stat.rsplit_once(')').and_then(|(_, rest)| rest.split_whitespace().nth(1)?.parse::<i32>().ok());
        if let Some(ppid) = ppid {
            parents.push((pid, ppid));
        }
    }
    let mut found = vec![root as i32];
    let mut next = 0;
    while next < found.len() {
        let parent = found[next];
        found.extend(parents.iter().filter(|(_, p)| *p == parent).map(|(c, _)| *c));
        next += 1;
    }
    // Without /proc this at least reaches the group.
    found.push(-(root as i32));
    found
}

fn signal(pids: &[i32], sig: libc::c_int) {
    for pid in pids {
        // SAFETY: plain signals to processes descended from our own children.
        unsafe { libc::kill(*pid, sig) };
    }
}

pub struct Turn {
    /// Your own tools granted for this turn, by name.
    pub extras: Vec<(String, Extra)>,
    pub name: String,
    pub provider: Provider,
    pub model: String,
    pub tools: Vec<String>,
    pub dir: PathBuf,
    pub skills_dir: PathBuf,
    pub workspace: Option<PathBuf>,
    pub room_dir: PathBuf,
    /// All tools, no permission checks.
    pub skip_permissions: bool,
    /// Private config dir for endpoint overrides, so no saved login is visible.
    pub config_dir: PathBuf,
    pub session: Option<String>,
    /// One-shot call whose session is not kept.
    pub ephemeral: bool,
    pub prompt: String,
    /// Keep input open while the member has work running, so it can be messaged.
    pub interactive: bool,
    pub budget_usd: f64,
    pub timeout: Duration,
}

#[derive(Debug, Default, Clone)]
pub struct Outcome {
    pub text: String,
    pub session: Option<String>,
    /// Running total for the session, when the CLI reports it.
    pub total_cost_usd: Option<f64>,
    pub error: Option<String>,
}

/// Lets the UI stop a running turn.
#[derive(Clone, Default)]
pub struct Cancel {
    pid: Arc<AtomicU32>,
    asked: Arc<AtomicBool>,
    input: Arc<Mutex<Option<ChildStdin>>>,
}

impl Cancel {
    pub fn cancel(&self) {
        self.asked.store(true, Ordering::SeqCst);
    }
    pub fn cancelled(&self) -> bool {
        self.asked.load(Ordering::SeqCst)
    }
    /// Hand a running turn another message. False if it no longer takes input.
    pub fn send(&self, text: &str) -> bool {
        let mut input = self.input.lock().unwrap_or_else(|e| e.into_inner());
        input.as_mut().is_some_and(|pipe| writeln!(pipe, "{}", user_line(text)).is_ok())
    }
    fn close_input(&self) {
        self.input.lock().unwrap_or_else(|e| e.into_inner()).take();
    }
    pub fn running(&self) -> bool {
        self.pid.load(Ordering::SeqCst) != 0
    }
}

/// One message in claude's stream-json input format.
fn user_line(text: &str) -> String {
    serde_json::json!({"type": "user", "message": {"role": "user", "content": text}}).to_string()
}

pub fn writes(tools: &[String]) -> bool {
    tools.iter().any(|t| ["Edit", "Write", "NotebookEdit", "Bash"].contains(&t.as_str()))
}

/// Instructions file each backend reads from the agent folder.
pub fn write_definition(kind: Kind, dir: &Path, name: &str, description: &str, body: &str) -> Result<()> {
    match kind {
        Kind::Claude => {
            let folder = dir.join(".claude/agents");
            std::fs::create_dir_all(&folder)?;
            // A JSON string is also a valid YAML scalar.
            let description = serde_json::to_string(description)?;
            let text = format!("---\nname: {name}\ndescription: {description}\n---\n\n{body}\n");
            std::fs::write(folder.join(format!("{name}.md")), text)?;
        }
        Kind::Codex => std::fs::write(dir.join("AGENTS.md"), format!("{body}\n"))?,
        Kind::Gemini => std::fs::write(dir.join("GEMINI.md"), format!("{body}\n"))?,
    }
    Ok(())
}

fn command(t: &Turn, new_session: &str) -> Result<Command> {
    let p = &t.provider;
    // Their sandboxes cannot exclude a subfolder from what they may write.
    let exposed = t.workspace.as_ref().is_some_and(|ws| t.room_dir.starts_with(ws));
    if p.kind != Kind::Claude && exposed && (writes(&t.tools) || t.skip_permissions) {
        bail!("{} cannot edit a work folder that contains the room; move the room (--dir)", p.binary());
    }
    let mut c = Command::new(p.binary());
    c.current_dir(&t.dir);
    match p.kind {
        Kind::Claude => {
            // A settings file in the agent folder could redirect traffic or add hooks.
            for f in [".claude/settings.json", ".claude/settings.local.json", ".mcp.json"] {
                if t.dir.join(f).exists() {
                    bail!("refusing to run: {} exists in the agent folder", f);
                }
            }
            claude_env(&mut c, t)?;
            c.args(["-p", "--output-format", "stream-json", "--verbose", "--include-partial-messages"]);
            c.args(["--input-format", "stream-json"]);
            c.args(["--model", &t.model]);
            c.args(["--setting-sources", "project", "--strict-mcp-config"]);
            c.args(["--system-prompt-snapshot", "off"]);
            // `cli:x` and `mcp:x` are your own tools, not claude's.
            let builtin: Vec<String> = t.tools.iter().filter(|x| !x.contains(':')).cloned().collect();
            let servers: serde_json::Map<String, Value> = t
                .extras
                .iter()
                .filter(|(_, e)| e.kind == extras::Kind::Mcp)
                .map(|(n, e)| Ok((n.clone(), e.mcp_server().with_context(|| format!("MCP server {n}"))?)))
                .collect::<Result<_>>()?;
            if !servers.is_empty() {
                c.arg("--mcp-config").arg(serde_json::json!({"mcpServers": servers}).to_string());
            }
            if t.skip_permissions {
                c.args(["--tools", "default", "--dangerously-skip-permissions"]);
            } else {
                // A granted command needs Bash present, but only it is approved,
                // unless the member may run anything.
                let commands: Vec<&Extra> = t.extras.iter().map(|(_, e)| e).filter(|e| e.kind == extras::Kind::Cli).collect();
                let full_bash = builtin.iter().any(|x| x == "Bash");
                let mut offered = builtin.clone();
                if !commands.is_empty() && !full_bash {
                    offered.push("Bash".into());
                }
                c.args(["--tools", &offered.join(",")]);
                // Reads inside the working folders need no approval. Pre-approving
                // Read would open the whole disk, so only other tools are listed.
                let mut allowed: Vec<String> = builtin
                    .iter()
                    .filter(|x| !["Read", "Grep", "Glob", "Edit", "Write"].contains(&x.as_str()))
                    .cloned()
                    .collect();
                if !full_bash {
                    allowed.extend(commands.iter().map(|e| format!("Bash({}:*)", e.command.trim())));
                }
                allowed.extend(servers.keys().map(|n| format!("mcp__{n}")));
                if !allowed.is_empty() {
                    c.args(["--allowedTools", &allowed.join(",")]);
                }
                let mode = if writes(&t.tools) { "acceptEdits" } else { "dontAsk" };
                c.args(["--permission-mode", mode, "--permission-prompts", "none"]);
            }
            let skills = t.skills_dir.display();
            let own = t.dir.display();
            let mut deny = format!(
                "Edit(/{skills}/**),Edit(/{own}/.claude/**),Edit(/{own}/.agents/**),Edit(/{own}/agent.md)"
            );
            c.arg("--add-dir").arg(&t.skills_dir);
            if let Some(ws) = &t.workspace {
                // Hooks and git config run code later, outside this agent.
                let ws_path = ws.display();
                deny.push_str(&format!(",Edit(/{ws_path}/.git/**),Edit(/{ws_path}/.claude/**)"));
                // Member settings live in the room, which may be inside the work folder.
                deny.push_str(&format!(",Edit(/{}/**)", t.room_dir.display()));
                c.arg("--add-dir").arg(ws);
            }
            c.arg("--disallowedTools").arg(deny);
            if p.base_url.is_none() {
                c.args(["--max-budget-usd", &t.budget_usd.to_string()]);
            }
            if t.ephemeral {
                c.arg("--no-session-persistence");
            } else {
                c.args(["--agent", &t.name]);
                match &t.session {
                    Some(id) => c.args(["--resume", id]),
                    None => c.args(["--session-id", new_session]),
                };
            }
        }
        Kind::Codex => {
            let sandbox = if writes(&t.tools) { "workspace-write" } else { "read-only" };
            c.args(["exec", "--json", "--skip-git-repo-check"]);
            if t.skip_permissions {
                c.arg("--dangerously-bypass-approvals-and-sandbox");
            } else {
                c.args(["--sandbox", sandbox]);
            }
            c.args(["--model", &t.model]);
            if let (Some(ws), true) = (&t.workspace, writes(&t.tools)) {
                c.arg("--add-dir").arg(ws);
            }
            if let (Some(id), false) = (&t.session, t.ephemeral) {
                c.args(["resume", id]);
            }
            c.arg("-"); // prompt on stdin
        }
        Kind::Gemini => {
            c.args(["--output-format", "stream-json", "--model", &t.model]);
            let mode = if t.skip_permissions {
                "yolo"
            } else if writes(&t.tools) {
                "auto_edit"
            } else {
                "default"
            };
            c.args(["--approval-mode", mode]);
            if let Some(ws) = &t.workspace {
                c.arg("--include-directories").arg(ws);
            }
            if let (Some(id), false) = (&t.session, t.ephemeral) {
                c.args(["--resume", id]);
            }
            // With a non-TTY stdin gemini runs headless and reads the prompt there.
        }
    }
    c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    c.process_group(0);
    #[cfg(target_os = "linux")]
    // SAFETY: prctl is async-signal-safe. The spawning thread outlives the child.
    unsafe {
        c.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
            Ok(())
        });
    }
    Ok(c)
}

fn claude_env(c: &mut Command, t: &Turn) -> Result<()> {
    let p = &t.provider;
    // Never inherit redirects from the parent shell.
    for (key, _) in std::env::vars_os() {
        let k = key.to_string_lossy();
        let redirect = k.starts_with("ANTHROPIC_") || k.starts_with("CLAUDE_CODE_USE_");
        // Without an override, a plain API key is a legitimate way to log in.
        if redirect && !(p.base_url.is_none() && k == "ANTHROPIC_API_KEY") {
            c.env_remove(&key);
        }
    }
    c.env_remove("CLAUDECODE");
    c.env("CLAUDE_CODE_DISABLE_AUTO_MEMORY", "1");
    let Some(url) = &p.base_url else { return Ok(()) };

    // With a base URL and no token, claude sends your claude.ai login token to
    // that URL. So a token is always set.
    let token = match &p.token_env {
        Some(var) => std::env::var(var)
            .ok()
            .filter(|v| !v.is_empty())
            .with_context(|| format!("set ${var} to use this provider"))?,
        None if p.local => "local".to_string(),
        None => bail!("a remote base_url needs token_env in providers.toml"),
    };
    std::fs::create_dir_all(&t.config_dir)?;
    c.env("CLAUDE_CONFIG_DIR", &t.config_dir)
        .env("ANTHROPIC_BASE_URL", url)
        .env("ANTHROPIC_AUTH_TOKEN", token)
        .env("ANTHROPIC_API_KEY", "")
        .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1")
        .env("CLAUDE_CODE_DISABLE_EXPERIMENTAL_BETAS", "1");
    for var in [
        "ANTHROPIC_MODEL",
        "ANTHROPIC_DEFAULT_HAIKU_MODEL",
        "ANTHROPIC_DEFAULT_SONNET_MODEL",
        "ANTHROPIC_DEFAULT_OPUS_MODEL",
        "ANTHROPIC_DEFAULT_FABLE_MODEL",
        "CLAUDE_CODE_SUBAGENT_MODEL",
    ] {
        c.env(var, &t.model);
    }
    Ok(())
}

/// What a running turn is doing, for the screen.
#[derive(Debug, PartialEq)]
pub enum Event {
    /// Reply text as it streams.
    Text(String),
    /// A tool call began.
    Started { id: String, label: String, sub: bool },
    Finished { id: String, error: Option<String> },
    /// Passing state, such as thinking.
    Status(String),
    /// A finished answer. A process that stays open can give several.
    Reply { text: String, session: Option<String>, total_cost_usd: Option<f64> },
    /// What is now running in the background.
    Background(Vec<String>),
    /// Something worth keeping in the activity log.
    Note(String),
}

/// One short line describing a tool call.
fn describe(tool: &str, input: &Value) -> String {
    const KEYS: [&str; 8] =
        ["command", "file_path", "path", "pattern", "query", "url", "description", "skill"];
    // A subagent's task reads better than its prompt.
    let detail = match tool {
        "Agent" | "Task" => input["description"].as_str(),
        _ => KEYS.iter().find_map(|k| input[*k].as_str()),
    };
    one_line(&format!("{tool} {}", detail.unwrap_or("")))
}

fn one_line(text: &str) -> String {
    let flat: String = text.split_whitespace().collect::<Vec<_>>().join(" ");
    flat.chars().filter(|c| !c.is_control()).take(200).collect()
}

/// Feed one output line into the outcome and say what happened.
pub fn parse_line(kind: Kind, line: &str, out: &mut Outcome) -> Vec<Event> {
    let mut events = Vec::new();
    let Ok(v) = serde_json::from_str::<Value>(line) else { return events };
    let s = |v: &Value| v.as_str().map(str::to_string);
    let id = |v: &Value| v.as_str().unwrap_or_default().to_string();
    let Some(ty) = v["type"].as_str() else { return events };
    let sub = !v["parent_tool_use_id"].is_null();
    match (kind, ty) {
        (Kind::Claude, "stream_event") if !sub => match v["event"]["type"].as_str() {
            Some("content_block_delta") => events.extend(s(&v["event"]["delta"]["text"]).map(Event::Text)),
            Some("content_block_start") if v["event"]["content_block"]["type"] == "text" => {
                events.push(Event::Text("\n".into()));
            }
            _ => {}
        },
        (Kind::Claude, "assistant") => {
            for block in v["message"]["content"].as_array().into_iter().flatten() {
                if block["type"] == "tool_use" {
                    let label = describe(block["name"].as_str().unwrap_or("tool"), &block["input"]);
                    events.push(Event::Started { id: id(&block["id"]), label, sub });
                }
            }
        }
        (Kind::Claude, "user") => {
            for block in v["message"]["content"].as_array().into_iter().flatten() {
                if block["type"] == "tool_result" {
                    let error = (block["is_error"].as_bool() == Some(true)).then(|| {
                        let text = block["content"].as_str().map(str::to_string);
                        one_line(&text.unwrap_or_else(|| block["content"].to_string()))
                    });
                    events.push(Event::Finished { id: id(&block["tool_use_id"]), error });
                }
            }
        }
        (Kind::Claude, "system") => match v["subtype"].as_str() {
            Some("init") => {
                for server in v["mcp_servers"].as_array().into_iter().flatten() {
                    let status = server["status"].as_str().unwrap_or("");
                    if !["connected", "pending"].contains(&status) {
                        let name = server["name"].as_str().unwrap_or("?");
                        events.push(Event::Note(format!("MCP server {name}: {status}")));
                    }
                }
            }
            Some("background_tasks_changed") => {
                let tasks = v["tasks"].as_array().into_iter().flatten();
                events.push(Event::Background(
                    tasks.map(|t| one_line(t["description"].as_str().unwrap_or("task"))).collect(),
                ));
            }
            Some("status") if v["status"] == "requesting" => events.push(Event::Status("waiting for the model".into())),
            Some("thinking_tokens") => {
                let n = v["estimated_tokens"].as_u64().unwrap_or(0);
                events.push(Event::Status(format!("thinking (~{n} tokens)")));
            }
            Some("api_retry") => events.push(Event::Note(format!(
                "API error, retry {} of {}",
                v["attempt"], v["max_retries"]
            ))),
            Some("task_notification") => events.push(Event::Note(format!(
                "background task {}: {}",
                v["status"].as_str().unwrap_or("done"),
                one_line(v["summary"].as_str().unwrap_or(""))
            ))),
            Some("permission_denied") => {
                events.push(Event::Note(format!("denied: {}", v["tool_name"].as_str().unwrap_or("a tool"))));
            }
            _ => {}
        },
        (Kind::Claude, "result") => {
            out.session = s(&v["session_id"]);
            out.total_cost_usd = v["total_cost_usd"].as_f64();
            let text = s(&v["result"]).unwrap_or_default();
            // API failures still exit 0, so is_error is what counts.
            if v["is_error"].as_bool() == Some(true) || v["subtype"] != "success" {
                let why = if text.is_empty() { s(&v["subtype"]).unwrap_or_default() } else { text };
                out.error = Some(why);
                return events;
            }
            events.push(Event::Reply {
                text: text.clone(),
                session: out.session.clone(),
                total_cost_usd: out.total_cost_usd,
            });
            if !out.text.is_empty() && !text.is_empty() && out.text != text {
                // A background subagent reporting back produces a second result.
                out.text = format!("{}\n\n{text}", out.text);
            } else if !text.is_empty() {
                out.text = text;
            }
        }
        (Kind::Codex, "thread.started") => out.session = s(&v["thread_id"]),
        (Kind::Codex, "item.started") if v["item"]["type"] == "command_execution" => {
            let label = describe("Bash", &v["item"]);
            events.push(Event::Started { id: id(&v["item"]["id"]), label, sub: false });
        }
        (Kind::Codex, "item.completed") => match v["item"]["type"].as_str() {
            Some("agent_message") => {
                if let Some(text) = s(&v["item"]["text"]) {
                    out.text = text.clone();
                    events.push(Event::Text(text));
                }
            }
            Some("command_execution") => events.push(Event::Finished {
                id: id(&v["item"]["id"]),
                error: v["item"]["exit_code"].as_i64().filter(|c| *c != 0).map(|c| format!("exit {c}")),
            }),
            Some("file_change") => {
                for change in v["item"]["changes"].as_array().into_iter().flatten() {
                    events.push(Event::Note(describe("Edit", change)));
                }
            }
            _ => {}
        },
        (Kind::Codex, "turn.failed") => out.error = s(&v["error"]["message"]).or(Some("turn failed".into())),
        (Kind::Gemini, "init") => out.session = s(&v["session_id"]),
        (Kind::Gemini, "message") if v["role"] == "assistant" => {
            if let Some(text) = s(&v["content"]) {
                out.text.push_str(&text);
                events.push(Event::Text(text));
            }
        }
        (Kind::Gemini, "tool_use") => {
            let label = describe(v["tool_name"].as_str().unwrap_or("tool"), &v["parameters"]);
            events.push(Event::Started { id: id(&v["tool_id"]), label, sub: false });
        }
        (Kind::Gemini, "tool_result") => events.push(Event::Finished {
            id: id(&v["tool_id"]),
            error: (v["status"] == "error").then(|| one_line(v["output"].as_str().unwrap_or("failed"))),
        }),
        (Kind::Gemini, "result") if v["status"] == "error" => {
            out.error = s(&v["error"]["message"]).or(Some("turn failed".into()))
        }
        _ => {}
    }
    events
}

/// Run a turn to completion. Blocks; call from a worker thread.
pub fn run(turn: &Turn, cancel: &Cancel, mut on_event: impl FnMut(Event)) -> Outcome {
    match try_run(turn, cancel, &mut on_event) {
        Ok(o) => o,
        Err(e) => Outcome { error: Some(format!("{e:#}")), ..Default::default() },
    }
}

fn try_run(turn: &Turn, cancel: &Cancel, on_event: &mut impl FnMut(Event)) -> Result<Outcome> {
    let new_session = uuid::Uuid::new_v4().to_string();
    let bin = turn.provider.binary();
    let mut child = command(turn, &new_session)?
        .spawn()
        .with_context(|| format!("could not start '{bin}'"))?;
    let pid = child.id();
    cancel.pid.store(pid, Ordering::SeqCst);
    LIVE.lock().unwrap_or_else(|e| e.into_inner()).push(pid);

    let mut stdin = child.stdin.take().context("no stdin")?;
    let (prompt, slot) = (turn.prompt.clone(), cancel.clone());
    let (claude, interactive) = (turn.provider.kind == Kind::Claude, turn.interactive);
    thread::spawn(move || {
        let sent = if claude { writeln!(stdin, "{}", user_line(&prompt)) } else { stdin.write_all(prompt.as_bytes()) };
        // Dropping the pipe tells the CLI there is nothing more to come.
        if claude && interactive && sent.is_ok() {
            *slot.input.lock().unwrap_or_else(|e| e.into_inner()) = Some(stdin);
        }
    });
    let mut stderr = child.stderr.take().context("no stderr")?;
    let errors = thread::spawn(move || {
        let mut text = String::new();
        let _ = stderr.read_to_string(&mut text);
        text
    });

    let done = Arc::new(AtomicBool::new(false));
    let heard = Arc::new(Mutex::new(Instant::now()));
    let timed_out = Arc::new(AtomicBool::new(false));
    let watchdog = {
        let (done, timed_out, cancel, timeout) = (done.clone(), timed_out.clone(), cancel.clone(), turn.timeout);
        let (heard, interactive) = (heard.clone(), turn.interactive);
        thread::spawn(move || {
            let start = Instant::now();
            // Set once stopping: when, and everything that has to go.
            let mut stopping: Option<(Instant, Vec<i32>)> = None;
            while !done.load(Ordering::SeqCst) {
                let since = if interactive { *heard.lock().unwrap_or_else(|e| e.into_inner()) } else { start };
                let late = since.elapsed() > timeout;
                if late {
                    timed_out.store(true, Ordering::SeqCst);
                }
                match &stopping {
                    None if late || cancel.cancelled() => {
                        // Listed first: orphans cannot be traced back later.
                        let victims = tree(pid);
                        signal(&[-(pid as i32)], libc::SIGINT);
                        stopping = Some((Instant::now(), victims));
                    }
                    Some((at, victims)) if at.elapsed() > Duration::from_secs(2) => signal(victims, libc::SIGKILL),
                    _ => {}
                }
                thread::sleep(Duration::from_millis(50));
            }
            if let Some((_, victims)) = stopping {
                signal(&victims, libc::SIGKILL);
            }
        })
    };

    let mut out = Outcome::default();
    let stdout = child.stdout.take().context("no stdout")?;
    // Input stays open only while there is background work to talk past.
    let (mut background, mut answered) = (0, false);
    for line in BufReader::new(stdout).lines() {
        let Ok(line) = line else { break };
        *heard.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
        for event in parse_line(turn.provider.kind, &line, &mut out) {
            match &event {
                Event::Background(tasks) => background = tasks.len(),
                Event::Reply { .. } => answered = true,
                _ => {}
            }
            on_event(event);
        }
        if out.error.is_some() || (answered && background == 0) {
            cancel.close_input();
        }
    }
    cancel.close_input();
    done.store(true, Ordering::SeqCst);
    let _ = watchdog.join();
    let status = child.wait()?;
    cancel.pid.store(0, Ordering::SeqCst);
    LIVE.lock().unwrap_or_else(|e| e.into_inner()).retain(|p| *p != pid);
    let stderr = errors.join().unwrap_or_default();

    if cancel.cancelled() {
        out.error = Some("stopped".into());
    } else if timed_out.load(Ordering::SeqCst) {
        out.error = Some("timed out".into());
    } else if out.error.is_none() && !answered && (!status.success() || out.text.trim().is_empty()) {
        let tail: Vec<&str> = stderr.lines().rev().filter(|l| !l.trim().is_empty()).take(3).collect();
        let tail = tail.into_iter().rev().collect::<Vec<_>>().join(" | ");
        out.error = Some(format!("{bin} gave no reply ({status}) {tail}"));
    }
    // The others report only once, at the end.
    if turn.provider.kind != Kind::Claude && out.error.is_none() {
        on_event(Event::Reply {
            text: out.text.clone(),
            session: out.session.clone(),
            total_cost_usd: out.total_cost_usd,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(provider: &str) -> Turn {
        Turn {
            extras: vec![],
            name: "a".into(),
            provider: toml::from_str(provider).unwrap(),
            model: "m".into(),
            tools: vec!["Read".into()],
            dir: std::env::temp_dir(),
            skills_dir: "/s".into(),
            workspace: None,
            room_dir: "/r".into(),
            skip_permissions: false,
            config_dir: std::env::temp_dir().join("council-test-cfg"),
            session: None,
            ephemeral: false,
            prompt: String::new(),
            interactive: false,
            budget_usd: 1.0,
            timeout: Duration::from_secs(1),
        }
    }

    fn env_of(c: &Command, key: &str) -> Option<String> {
        c.get_envs()
            .find(|(k, _)| *k == key)
            .and_then(|(_, v)| v.map(|v| v.to_string_lossy().into_owned()))
    }

    #[test]
    fn grants_only_what_is_ticked() {
        let mut t = turn("kind='claude'");
        t.tools = vec!["Read".into(), "cli:wr".into(), "mcp:probe".into()];
        let extra = |text: &str| toml::from_str::<Extra>(text).unwrap();
        t.extras = vec![
            ("wr".into(), extra("kind='cli'\ncommand='wrangler'")),
            ("probe".into(), extra("kind='mcp'\ncommand='python3 s.py'")),
        ];
        let c = command(&t, "id").unwrap();
        let args: Vec<String> = c.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        let after = |flag: &str| args[args.iter().position(|a| a == flag).unwrap() + 1].clone();
        assert_eq!(after("--tools"), "Read,Bash");
        assert_eq!(after("--allowedTools"), "Bash(wrangler:*),mcp__probe");
        assert!(after("--mcp-config").contains("\"python3\""));
        assert_eq!(after("--permission-mode"), "dontAsk");
    }

    #[test]
    fn base_url_always_carries_a_token() {
        let c = command(&turn("kind='claude'\nbase_url='http://x'\nlocal=true"), "id").unwrap();
        assert_eq!(env_of(&c, "ANTHROPIC_AUTH_TOKEN").as_deref(), Some("local"));
        assert!(env_of(&c, "CLAUDE_CONFIG_DIR").is_some());
        assert!(command(&turn("kind='claude'\nbase_url='http://x'"), "id").is_err());
        let missing = "kind='claude'\nbase_url='http://x'\ntoken_env='COUNCIL_NO_SUCH_VAR'";
        assert!(command(&turn(missing), "id").is_err());
    }

    #[test]
    fn parses_claude_result_and_errors() {
        let mut o = Outcome::default();
        let d = r#"{"type":"stream_event","parent_tool_use_id":null,"event":{"type":"content_block_delta","delta":{"type":"text_delta","text":"hi"}}}"#;
        assert_eq!(parse_line(Kind::Claude, d, &mut o), vec![Event::Text("hi".into())]);
        let tool = r#"{"type":"assistant","parent_tool_use_id":"p","message":{"content":[{"type":"tool_use","id":"t","name":"Bash","input":{"command":"cargo\n test"}}]}}"#;
        assert_eq!(
            parse_line(Kind::Claude, tool, &mut o),
            vec![Event::Started { id: "t".into(), label: "Bash cargo test".into(), sub: true }]
        );
        parse_line(Kind::Claude, r#"{"type":"result","subtype":"success","is_error":true,"result":"API Error: 400","session_id":"s"}"#, &mut o);
        assert_eq!(o.error.as_deref(), Some("API Error: 400"));
    }

    // The next two follow the vendors' documented event shapes, not captured output.
    #[test]
    fn parses_documented_codex_events() {
        let mut o = Outcome::default();
        parse_line(Kind::Codex, r#"{"type":"thread.started","thread_id":"t1"}"#, &mut o);
        parse_line(Kind::Codex, r#"{"type":"item.completed","item":{"type":"agent_message","text":"yo"}}"#, &mut o);
        assert_eq!((o.session.as_deref(), o.text.as_str()), (Some("t1"), "yo"));
    }

    #[test]
    fn parses_documented_gemini_events() {
        let mut o = Outcome::default();
        parse_line(Kind::Gemini, r#"{"type":"init","session_id":"g1"}"#, &mut o);
        parse_line(Kind::Gemini, r#"{"type":"message","role":"user","content":"q"}"#, &mut o);
        parse_line(Kind::Gemini, r#"{"type":"message","role":"assistant","content":"a","delta":true}"#, &mut o);
        parse_line(Kind::Gemini, r#"{"type":"message","role":"assistant","content":"b","delta":true}"#, &mut o);
        assert_eq!((o.session.as_deref(), o.text.as_str()), (Some("g1"), "ab"));
    }
}
