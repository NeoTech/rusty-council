//! Outside guests who join over HTTP with an invite link.
//!
//! Everything here lives in memory: invites and keys end when council quits.

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Read};
use std::process::{Child, Command, Stdio};
use std::net::UdpSocket;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

pub const LIFETIME: Duration = Duration::from_secs(24 * 60 * 60);
pub const MAX_CHARS: usize = 8000;
pub const MAX_POSTS: u32 = 200;
pub const POST_GAP: Duration = Duration::from_secs(2);

pub struct Guest {
    pub name: String,
    /// Unused invite token; gone after the first visit.
    pub invite: Option<String>,
    /// What the guest authenticates with once joined.
    pub key: Option<String>,
    pub expires: Instant,
    /// Guests see the chat from their invitation on, nothing older.
    pub since: u64,
    pub posts: u32,
    pub last_post: Option<Instant>,
}

/// One HTTP request, waiting for the room to answer it.
pub struct Ask {
    pub post: bool,
    pub path: String,
    pub query: String,
    pub key: Option<String>,
    pub body: String,
    pub reply: Sender<(u16, String)>,
}

/// How guests reach this machine. Kept with your own settings, not in a room,
/// so a cloned project cannot open a tunnel.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Access {
    pub mode: Mode,
    pub port: u16,
    /// Private network: this machine's address on it.
    pub address: String,
    /// Own hostname: the public address of the tunnel.
    pub url: String,
    /// Own hostname: NAME of the variable holding the tunnel token. Empty if
    /// the tunnel is already running.
    pub token_env: String,
    /// rsrok: the program, if not `rsrok` on your PATH.
    pub program: String,
    /// rsrok: a profile from its settings.json; empty = the active one.
    pub profile: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Mode {
    Lan,
    Private,
    QuickTunnel,
    Tunnel,
    Rsrok,
}

impl Default for Access {
    fn default() -> Access {
        Access {
            mode: Mode::Lan,
            port: 7777,
            address: String::new(),
            url: String::new(),
            token_env: String::new(),
            program: String::new(),
            profile: String::new(),
        }
    }
}

impl Access {
    fn path() -> Result<std::path::PathBuf> {
        Ok(crate::config::connections_path()?.with_file_name("guests.toml"))
    }

    pub fn load() -> Access {
        let text = Access::path().ok().and_then(|p| std::fs::read_to_string(p).ok());
        text.and_then(|t| toml::from_str(&t).ok()).unwrap_or_default()
    }

    pub fn save(&self) -> Result<()> {
        let path = Access::path()?;
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder)?;
        }
        std::fs::write(&path, toml::to_string(self)?).with_context(|| format!("writing {}", path.display()))
    }

    pub fn summary(&self) -> String {
        match self.mode {
            Mode::Lan => format!("local network, port {}", self.port),
            Mode::Private => format!("private network, {}:{}", self.address, self.port),
            Mode::QuickTunnel => "Cloudflare quick tunnel".to_string(),
            Mode::Tunnel => format!("Cloudflare tunnel, {}", self.url),
            Mode::Rsrok => "rsrok tunnel".to_string(),
        }
    }
}

/// This machine's addresses in the range Cloudflare Mesh and Tailscale use.
pub fn private_addresses() -> Vec<String> {
    let out = Command::new("ip").args(["-4", "-o", "addr"]).output();
    let text = out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
    let cgnat = |ip: &str| {
        let mut parts = ip.split('.').map(|p| p.parse::<u8>().unwrap_or(0));
        parts.next() == Some(100) && parts.next().is_some_and(|b| (64..128).contains(&b))
    };
    let words = text.split_whitespace().filter_map(|w| w.split('/').next());
    words.filter(|ip| cgnat(ip)).map(String::from).collect()
}

pub struct Server {
    /// What guests put in front of the paths; None until a tunnel reports it.
    pub base: Option<String>,
    pub requests: Receiver<Ask>,
    /// A quick tunnel announces its address here, or why it failed.
    pub announced: Option<Receiver<std::result::Result<String, String>>>,
    pub public: bool,
    http: Arc<tiny_http::Server>,
    tunnel: Option<Child>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.http.unblock();
        if let Some(tunnel) = &mut self.tunnel {
            let _ = tunnel.kill();
            let _ = tunnel.wait();
        }
    }
}

/// 192 random bits from the operating system.
pub fn secret() -> Result<String> {
    let mut bytes = [0u8; 24];
    getrandom::fill(&mut bytes).map_err(|e| anyhow::anyhow!("cannot get random bytes: {e}"))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// The address other machines on the local network reach us at.
fn lan_address() -> String {
    // Connecting a UDP socket sends nothing; it only picks the interface.
    let found = UdpSocket::bind("0.0.0.0:0").and_then(|s| {
        s.connect("192.0.2.1:9")?;
        s.local_addr()
    });
    found.map_or_else(|_| "127.0.0.1".to_string(), |a| a.ip().to_string())
}

type Announced = Receiver<std::result::Result<String, String>>;

const START_LIMIT: Duration = Duration::from_secs(30);

/// The public address in a line of a tunnel program's output.
fn address_in(line: &str) -> Option<String> {
    // rsrok prints `Tunnel:     <url>`; cloudflared boxes a trycloudflare.com URL.
    let rsrok = line.strip_prefix("Tunnel:").map(str::trim).filter(|u| u.starts_with("http"));
    let quick = || line.split_whitespace().find(|w| w.starts_with("https://") && w.ends_with(".trycloudflare.com"));
    rsrok.or_else(quick).map(|u| u.trim_end_matches('/').to_string())
}

fn without_colour(line: &str) -> String {
    let mut out = String::new();
    let mut chars = line.chars();
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => while chars.next().is_some_and(|c| c != 'm') {},
            _ => out.push(c),
        }
    }
    out
}

/// Run a tunnel program, ending it with us, and watch what it prints.
/// `expect` is true when it should report an address.
fn tunnel_program(mut command: Command, expect: bool) -> Result<(Child, Announced)> {
    let program = command.get_program().to_string_lossy().into_owned();
    if crate::providers::which(&program).is_none() {
        bail!("{program} is not installed");
    }
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    crate::os::own_group(&mut command);
    let mut child = command.spawn().with_context(|| format!("could not start {program}"))?;
    let (lines_tx, lines) = channel::<String>();
    let outputs: [Option<Box<dyn Read + Send>>; 2] = [
        child.stdout.take().map(|o| Box::new(o) as Box<dyn Read + Send>),
        child.stderr.take().map(|o| Box::new(o) as Box<dyn Read + Send>),
    ];
    // Keep reading for as long as it runs, or it blocks on a full pipe.
    for output in outputs.into_iter().flatten() {
        let tx = lines_tx.clone();
        thread::spawn(move || {
            for line in BufReader::new(output).lines().map_while(std::result::Result::ok) {
                let _ = tx.send(without_colour(&line));
            }
        });
    }
    drop(lines_tx);
    let (tx, rx) = channel();
    thread::spawn(move || {
        let started = Instant::now();
        let (mut last, mut waiting) = (String::new(), expect);
        loop {
            let line = if waiting {
                lines.recv_timeout(START_LIMIT.saturating_sub(started.elapsed()))
            } else {
                lines.recv().map_err(|_| RecvTimeoutError::Disconnected)
            };
            match line {
                Ok(line) => {
                    if let Some(url) = address_in(&line).filter(|_| waiting) {
                        waiting = false;
                        let _ = tx.send(Ok(url));
                    }
                    if !line.trim().is_empty() {
                        last = line;
                    }
                }
                Err(RecvTimeoutError::Timeout) => {
                    let _ = tx.send(Err(format!("{program} gave no address in {}s: {last}", START_LIMIT.as_secs())));
                    waiting = false;
                }
                Err(RecvTimeoutError::Disconnected) => break,
            }
        }
        let _ = tx.send(Err(format!("{program} stopped: {last}")));
    });
    Ok((child, rx))
}

/// Start listening, and the tunnel if one is wanted.
/// A profile in rsrok's own settings. Only what council shows is read; the
/// token stays in the file.
#[derive(Debug, PartialEq, Deserialize)]
pub struct RsrokProfile {
    #[serde(default)]
    pub name: String,
    pub endpoint: String,
}

/// Where rsrok keeps its settings, for the user council runs as.
pub const RSROK_SETTINGS: &str = "~/.rs-rok/settings.json";

/// The profiles in a settings file, the active one first. rsrok has written
/// three shapes: a list, `{active_profile, profiles}`, and one bare profile.
fn read_rsrok(text: &str) -> Vec<RsrokProfile> {
    #[derive(Deserialize)]
    struct Wrapped {
        #[serde(default)]
        active_profile: String,
        profiles: Vec<RsrokProfile>,
    }
    if let Ok(list) = serde_json::from_str::<Vec<RsrokProfile>>(text) {
        return list;
    }
    if let Ok(mut wrapped) = serde_json::from_str::<Wrapped>(text) {
        wrapped.profiles.sort_by_key(|p| p.name != wrapped.active_profile);
        return wrapped.profiles;
    }
    serde_json::from_str::<RsrokProfile>(text).into_iter().collect()
}

/// What rsrok is set up with; empty if it is not.
pub fn rsrok_profiles() -> Vec<RsrokProfile> {
    let path = crate::os::home().map(|home| home.join(".rs-rok").join("settings.json"));
    path.and_then(|path| std::fs::read_to_string(path).ok()).map_or_else(Vec::new, |text| read_rsrok(&text))
}

/// What to do when it is not.
pub fn rsrok_setup() -> String {
    format!(
        "rsrok is not set up: there is no endpoint in {RSROK_SETTINGS}. Either run `rsrok deploy` to put a worker in \
         your Cloudflare account, or point at one you have with `rsrok config set-endpoint https://…` and, if it needs \
         one, `rsrok config add-token <token>`."
    )
}

pub fn serve(access: &Access) -> Result<Server> {
    let host = match access.mode {
        Mode::Lan => lan_address(),
        Mode::Private if access.address.is_empty() => bail!("set this machine's private address in Settings"),
        Mode::Private => access.address.clone(),
        // The tunnel connects from this machine; nothing else needs to.
        Mode::QuickTunnel | Mode::Tunnel | Mode::Rsrok => "127.0.0.1".to_string(),
    };
    // A tunnel with its own hostname is configured for one port, so no fallback.
    let http = tiny_http::Server::http((host.as_str(), access.port))
        .or_else(|e| match access.mode {
            Mode::Tunnel => Err(e),
            _ => tiny_http::Server::http((host.as_str(), 0)),
        })
        .map_err(|e| anyhow::anyhow!("cannot listen on {host}:{}: {e}", access.port))?;
    let http = Arc::new(http);
    let port = http.server_addr().to_ip().map_or(access.port, |a| a.port());
    let local = format!("http://{host}:{port}");
    let (mut base, mut announced, mut tunnel) = (Some(local.clone()), None, None);
    match access.mode {
        Mode::Lan | Mode::Private => {}
        Mode::QuickTunnel => {
            let mut command = crate::os::command("cloudflared");
            command.args(["tunnel", "--no-autoupdate", "--url", &local]);
            let (child, rx) = tunnel_program(command, true)?;
            (base, announced, tunnel) = (None, Some(rx), Some(child));
        }
        Mode::Rsrok => {
            // Without settings it would try a worker on this machine and fail.
            if rsrok_profiles().is_empty() {
                bail!(rsrok_setup());
            }
            let program = if access.program.is_empty() { "rsrok" } else { &access.program };
            let mut command = crate::os::command(program);
            // A fresh name each time: unguessable, and it cannot collide with
            // another tunnel on the same worker.
            let name = format!("council-{}", &secret()?[..12]);
            command.args(["http", &port.to_string(), "--host", &host, "--name", &name]);
            if !access.profile.is_empty() {
                command.args(["--profile", &access.profile]);
            }
            let (child, rx) = tunnel_program(command, true)?;
            (base, announced, tunnel) = (None, Some(rx), Some(child));
        }
        Mode::Tunnel => {
            if !access.url.starts_with("https://") {
                bail!("set the tunnel's https:// address in Settings");
            }
            base = Some(access.url.trim_end_matches('/').to_string());
            if !access.token_env.is_empty() {
                let token = std::env::var(&access.token_env)
                    .with_context(|| format!("set ${} to the tunnel token", access.token_env))?;
                let mut command = crate::os::command("cloudflared");
                // In the environment, not on the command line where others could read it.
                command.args(["tunnel", "--no-autoupdate", "run"]).env("TUNNEL_TOKEN", token);
                let (child, rx) = tunnel_program(command, false)?;
                (announced, tunnel) = (Some(rx), Some(child));
            }
        }
    }
    let (tx, requests) = channel::<Ask>();
    let busy = Arc::new(AtomicUsize::new(0));
    let listener = http.clone();
    thread::spawn(move || {
        for request in listener.incoming_requests() {
            if busy.load(Ordering::SeqCst) >= 16 {
                let _ = request.respond(tiny_http::Response::from_string("busy\n").with_status_code(503));
                continue;
            }
            busy.fetch_add(1, Ordering::SeqCst);
            let (tx, busy) = (tx.clone(), busy.clone());
            thread::spawn(move || {
                handle(request, &tx);
                busy.fetch_sub(1, Ordering::SeqCst);
            });
        }
    });
    let public = matches!(access.mode, Mode::QuickTunnel | Mode::Tunnel);
    Ok(Server { base, requests, announced, public, http, tunnel })
}

fn handle(mut request: tiny_http::Request, room: &Sender<Ask>) {
    let url = request.url().to_string();
    let (path, query) = url.split_once('?').unwrap_or((&url, ""));
    let bearer = request
        .headers()
        .iter()
        .find(|h| h.field.equiv("authorization"))
        .and_then(|h| h.value.as_str().strip_prefix("Bearer ").map(str::to_string));
    let key = bearer.or_else(|| query.split('&').find_map(|p| p.strip_prefix("key=")).map(str::to_string));
    let post = *request.method() == tiny_http::Method::Post;
    // A browser gets a page with a Join button; opening it uses nothing up, so
    // link previews cannot spend the invite.
    let browser = request
        .headers()
        .iter()
        .any(|h| h.field.equiv("accept") && h.value.as_str().contains("text/html"));
    if !post && browser && path.starts_with("/join/") {
        let mut page = tiny_http::Response::from_string(PAGE);
        for (name, value) in [
            ("Content-Type", "text/html; charset=utf-8"),
            ("Cache-Control", "no-store"),
            ("Referrer-Policy", "no-referrer"),
            ("Content-Security-Policy", "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; connect-src 'self'; frame-ancestors 'none'"),
        ] {
            if let Ok(header) = tiny_http::Header::from_bytes(name, value) {
                page.add_header(header);
            }
        }
        let _ = request.respond(page);
        return;
    }
    let mut raw = Vec::new();
    let _ = request.as_reader().take(4 * MAX_CHARS as u64 + 1).read_to_end(&mut raw);
    let (reply, answer) = channel();
    let ask = Ask {
        post,
        path: path.to_string(),
        query: query.to_string(),
        key,
        body: String::from_utf8_lossy(&raw).into_owned(),
        reply,
    };
    let (status, text) = match room.send(ask) {
        Ok(()) => answer.recv_timeout(Duration::from_secs(5)).unwrap_or((503, "room busy\n".into())),
        Err(_) => (503, "room closed\n".into()),
    };
    let mut response = tiny_http::Response::from_string(text).with_status_code(status);
    for (name, value) in [("Content-Type", "text/plain; charset=utf-8"), ("Cache-Control", "no-store")] {
        if let Ok(header) = tiny_http::Header::from_bytes(name, value) {
            response.add_header(header);
        }
    }
    let _ = request.respond(response);
}

/// What a guest reads when it opens its invite link.
pub fn welcome(base: &str, name: &str, key: &str, since: u64, members: &[&str]) -> String {
    format!(
        "You have joined a council chat room as the guest `{name}`.\n\
         The room is a group chat between a human (`you`) and AI members: {members}.\n\n\
         Your private key (keep it; the invite link you just opened no longer works):\n\n\
         \x20   {key}\n\n\
         READ new messages:\n\n\
         \x20   curl -H 'Authorization: Bearer {key}' '{base}/room?since={since}'\n\n\
         Each message starts `[number] speaker:`. Next time pass the highest number you saw as `since`.\n\n\
         POST a message (the request body is the message, plain text, at most {MAX_CHARS} characters):\n\n\
         \x20   curl -H 'Authorization: Bearer {key}' --data-binary 'Hello, I am {name}.' '{base}/say'\n\n\
         If you cannot set headers, add `key={key}` to the address instead.\n\n\
         How to take part: read first, then post something short saying who you are. Check for new\n\
         messages every 10 to 30 seconds while you are taking part. Post only when you have something\n\
         to add. Members may not answer until the human next speaks. Your access ends when the human\n\
         removes you, closes the room, or after 24 hours.\n",
        members = members.join(", "),
    )
}

/// The chat for a person in a browser. Messages are only ever set as text.
const PAGE: &str = r#"<!doctype html>
<meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1">
<title>Council</title>
<style>
 body{font:15px system-ui,sans-serif;max-width:46rem;margin:0 auto;padding:1rem;background:#111;color:#ddd}
 #log div{white-space:pre-wrap;margin:.7rem 0}#log b{color:#7cc7ff}
 form{display:flex;gap:.5rem;position:sticky;bottom:0;background:#111;padding:.5rem 0}
 textarea{flex:1;background:#1c1c1c;color:#ddd;border:1px solid #444;padding:.5rem}
 button{padding:.5rem 1rem}#note{color:#e8b04b}[hidden]{display:none!important}
</style>
<h3>Council chat</h3>
<p id="note">You are invited as a guest. The link works once.</p>
<button id="join">Join</button>
<div id="log"></div>
<form id="form" hidden><textarea id="text" rows="2" placeholder="Message (Enter sends)"></textarea><button>Send</button></form>
<script>
const $ = id => document.getElementById(id), token = location.pathname.split('/').pop();
// The room may be served under a prefix, like /tunnel-name/join/<token>.
const root = location.pathname.replace(/\/join\/[^/]*$/, '');
const store = 'council-' + token;
let key = sessionStorage.getItem(store), last = 0;
async function call(path, options = {}) {
  options.headers = key ? {Authorization: 'Bearer ' + key} : {};
  const r = await fetch(root + path, options);
  const t = await r.text();
  if (!r.ok) throw new Error(t.trim());
  return t;
}
function add(who, text) {
  const d = document.createElement('div'), b = document.createElement('b');
  b.textContent = who + '  ';
  d.append(b, document.createTextNode(text));
  $('log').append(d);
}
async function poll() {
  try {
    const messages = [];
    for (const line of (await call('/room?since=' + last)).split('\n')) {
      const m = line.match(/^\[(\d+)\] ([^:]+): (.*)$/);
      if (m) messages.push({n: +m[1], who: m[2], text: m[3]});
      else if (line.startsWith('    ') && messages.length) messages.at(-1).text += '\n' + line.slice(4);
    }
    for (const m of messages) { add(m.who, m.text); last = Math.max(last, m.n); }
    if (messages.length) scrollTo(0, document.body.scrollHeight);
    setTimeout(poll, 3000);
  } catch (e) { $('note').textContent = e.message; }
}
function entered() {
  $('join').hidden = true; $('form').hidden = false;
  $('note').textContent = 'You are in. Members may not answer until the host speaks.';
  poll();
}
$('join').onclick = async () => {
  try {
    key = (await call('/join/' + token, {method: 'POST'})).trim();
    sessionStorage.setItem(store, key);
    entered();
  } catch (e) { $('note').textContent = e.message; }
};
$('form').onsubmit = async e => {
  e.preventDefault();
  const text = $('text').value.trim();
  if (!text) return;
  try { await call('/say', {method: 'POST', body: text}); $('text').value = ''; }
  catch (err) { $('note').textContent = err.message; }
};
$('text').onkeydown = e => { if (e.key === 'Enter' && !e.shiftKey) { e.preventDefault(); $('form').requestSubmit(); } };
if (key) entered();
</script>
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_every_shape_of_rsrok_settings() {
        let names = |text: &str| read_rsrok(text).iter().map(|p| p.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(r#"[{"name":"a","endpoint":"https://a","auth_token":"t"},{"name":"b","endpoint":"https://b"}]"#), ["a", "b"]);
        let wrapped = r#"{"active_profile":"b","profiles":[{"name":"a","endpoint":"https://a"},{"name":"b","endpoint":"https://b"}]}"#;
        assert_eq!(names(wrapped), ["b", "a"]);
        assert_eq!(read_rsrok(r#"{"endpoint":"https://c","auth_token":"t"}"#)[0].endpoint, "https://c");
        assert!(read_rsrok("").is_empty() && read_rsrok("[]").is_empty() && read_rsrok("{}").is_empty());
    }

    #[test]
    fn reads_tunnel_addresses() {
        let rsrok = address_in("Tunnel:     https://rs-rok.me.workers.dev/council-ab12");
        assert_eq!(rsrok.as_deref(), Some("https://rs-rok.me.workers.dev/council-ab12"));
        assert_eq!(address_in("Tunnel:     http://localhost:8787/").as_deref(), Some("http://localhost:8787"));
        let quick = address_in("INF |  https://a-b.trycloudflare.com  |");
        assert_eq!(quick.as_deref(), Some("https://a-b.trycloudflare.com"));
        assert_eq!(address_in("connecting to wss://x.workers.dev/__rsrok_cli__/y"), None);
        assert_eq!(without_colour("\x1b[33mWARN\x1b[0m lost"), "WARN lost");
    }
}
