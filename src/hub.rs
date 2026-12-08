//! The panels as tools for members: a small MCP server on this machine.
//!
//! Each running turn gets its own token, which says who is calling. What is
//! allowed is decided by the screen, which owns the panels.

use anyhow::{Result, anyhow};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

/// The server's name in claude's tool list.
pub const NAME: &str = "council_panel";
/// Carries the token to the member's process, off its command line.
pub const TOKEN_VAR: &str = "COUNCIL_PANEL_TOKEN";
/// Time for a program to redraw after being typed into.
const SETTLE: Duration = Duration::from_millis(700);

#[derive(Debug, Clone, PartialEq)]
pub enum Request {
    Screen { panel: Option<String> },
    Send { panel: Option<String>, text: String, keys: Vec<String> },
}

pub struct Call {
    pub member: String,
    pub request: Request,
    /// The screen to show the member, or why not.
    pub reply: Sender<Result<String, String>>,
}

type Tokens = Arc<Mutex<HashMap<String, String>>>;

pub struct Hub {
    pub url: String,
    /// Token to member.
    tokens: Tokens,
    pub calls: Receiver<Call>,
    server: Arc<tiny_http::Server>,
}

impl Hub {
    pub fn start() -> Result<Hub> {
        let server = tiny_http::Server::http("127.0.0.1:0").map_err(|e| anyhow!("panel tools: {e}"))?;
        let port = server.server_addr().to_ip().ok_or_else(|| anyhow!("panel tools: no port"))?.port();
        let server = Arc::new(server);
        let tokens = Tokens::default();
        let (tx, calls) = channel();
        let (listener, known) = (server.clone(), tokens.clone());
        thread::spawn(move || {
            for request in listener.incoming_requests() {
                let (known, tx) = (known.clone(), tx.clone());
                thread::spawn(move || serve(request, &known, &tx));
            }
        });
        Ok(Hub { url: format!("http://127.0.0.1:{port}/mcp"), tokens, calls, server })
    }

    /// A new token for this member's turn; its earlier one stops working.
    pub fn grant(&self, member: &str) -> String {
        let mut bytes = [0u8; 24];
        // An unguessable token or none that anyone can use.
        let token = match getrandom::fill(&mut bytes) {
            Ok(()) => bytes.iter().map(|b| format!("{b:02x}")).collect(),
            Err(_) => uuid::Uuid::new_v4().simple().to_string(),
        };
        self.revoke(member);
        self.tokens.lock().unwrap_or_else(|e| e.into_inner()).insert(String::clone(&token), member.to_string());
        token
    }

    pub fn revoke(&self, member: &str) {
        self.tokens.lock().unwrap_or_else(|e| e.into_inner()).retain(|_, who| who != member);
    }
}

impl Drop for Hub {
    fn drop(&mut self) {
        self.server.unblock();
    }
}

fn serve(mut request: tiny_http::Request, tokens: &Tokens, calls: &Sender<Call>) {
    let token = request
        .headers()
        .iter()
        .find(|h| h.field.equiv("authorization"))
        .and_then(|h| h.value.as_str().strip_prefix("Bearer "))
        .map(String::from);
    let member = token.and_then(|t| tokens.lock().unwrap_or_else(|e| e.into_inner()).get(&t).cloned());
    let Some(member) = member else {
        let _ = request.respond(tiny_http::Response::empty(401));
        return;
    };
    if *request.method() != tiny_http::Method::Post {
        let _ = request.respond(tiny_http::Response::empty(405));
        return;
    }
    let mut body = String::new();
    let mut reader = std::io::Read::take(request.as_reader(), 64 * 1024);
    if std::io::Read::read_to_string(&mut reader, &mut body).is_err() {
        let _ = request.respond(tiny_http::Response::empty(400));
        return;
    }
    let message: Value = serde_json::from_str(&body).unwrap_or_default();
    let answer = answer(&message, |wanted| ask(calls, &member, wanted));
    let _ = match answer {
        Some(answer) => {
            let json = tiny_http::Header::from_bytes("content-type", "application/json");
            let mut response = tiny_http::Response::from_string(answer.to_string());
            if let Ok(json) = json {
                response.add_header(json);
            }
            request.respond(response)
        }
        // A notification: accepted, nothing to say.
        None => request.respond(tiny_http::Response::empty(202)),
    };
}

/// Put a request to the screen and wait for it.
fn ask(calls: &Sender<Call>, member: &str, request: Request) -> Result<String, String> {
    let (reply, answer) = channel();
    let gone = || "council did not answer".to_string();
    calls.send(Call { member: member.to_string(), request, reply }).map_err(|_| gone())?;
    answer.recv_timeout(Duration::from_secs(15)).map_err(|_| gone())?
}

fn tools() -> Value {
    let panel = json!({"type": "string", "description": "Panel name. Leave out for the one on the human's screen."});
    json!([
        {
            "name": "screen",
            "description": "Read what a panel beside the council chat shows right now. A panel is a terminal program the human opened.",
            "inputSchema": {"type": "object", "properties": {"panel": panel}},
        },
        {
            "name": "send",
            "description": "Type into a panel, as at a keyboard, and get the screen that results. Text is typed first, then the keys are pressed in order. \
                Never put a key that commits something (usually Enter) in the same call as the keys that move to it: move, check the returned screen shows the intended choice highlighted, then commit in a second call.",
            "inputSchema": {"type": "object", "properties": {
                "panel": panel,
                "text": {"type": "string", "description": "Characters to type. Does not press Enter by itself."},
                "keys": {"type": "array", "items": {"type": "string"}, "description":
                    "Enter, Escape, Tab, Backspace, Delete, Space, Up, Down, Left, Right, Home, End, PageUp, PageDown, F1..F12, Ctrl-C and other Ctrl-<letter>."},
            }},
        },
    ])
}

/// The reply to one JSON-RPC message; None for a notification.
fn answer(message: &Value, mut run: impl FnMut(Request) -> Result<String, String>) -> Option<Value> {
    let id = message.get("id").filter(|id| !id.is_null())?;
    let params = &message["params"];
    let result = match message["method"].as_str().unwrap_or_default() {
        "initialize" => json!({
            "protocolVersion": params["protocolVersion"].as_str().unwrap_or("2025-06-18"),
            "capabilities": {"tools": {}},
            "serverInfo": {"name": NAME, "version": env!("CARGO_PKG_VERSION")},
        }),
        "ping" => json!({}),
        "tools/list" => json!({"tools": tools()}),
        "tools/call" => {
            let arguments = &params["arguments"];
            let text_of = |key: &str| arguments[key].as_str().map(String::from);
            let panel = text_of("panel").filter(|p| !p.is_empty());
            let outcome = match params["name"].as_str().unwrap_or_default() {
                "screen" => run(Request::Screen { panel }),
                "send" => {
                    let keys = arguments["keys"].as_array().into_iter().flatten();
                    let keys = keys.filter_map(|k| k.as_str().map(String::from)).collect();
                    let text = text_of("text").unwrap_or_default();
                    run(Request::Send { panel: panel.clone(), text, keys }).and_then(|used| {
                        thread::sleep(SETTLE);
                        // The name the screen settled on, if none was given.
                        run(Request::Screen { panel: panel.or(Some(used)) })
                    })
                }
                other => Err(format!("there is no tool called {other}")),
            };
            let failed = outcome.is_err();
            let text = outcome.unwrap_or_else(|e| e);
            json!({"content": [{"type": "text", "text": text}], "isError": failed})
        }
        _ => {
            let error = json!({"code": -32601, "message": "method not found"});
            return Some(json!({"jsonrpc": "2.0", "id": id, "error": error}));
        }
    };
    Some(json!({"jsonrpc": "2.0", "id": id, "result": result}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn needs_a_live_token_and_passes_calls_on() {
        let hub = Hub::start().unwrap();
        let old = hub.grant("ann");
        let token = hub.grant("ann");
        let post = |token: &str, body: Value| {
            let agent: ureq::Agent = ureq::Agent::config_builder().http_status_as_error(false).build().into();
            let request = agent.post(&hub.url).header("authorization", format!("Bearer {token}"));
            let mut response = request.send(body.to_string()).unwrap();
            (response.status().as_u16(), response.body_mut().read_to_string().unwrap())
        };
        let list = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list"});
        assert_eq!(post("guess", list.clone()).0, 401);
        assert_eq!(post(&old, list.clone()).0, 401);
        assert!(post(&token, list.clone()).1.contains("\"send\""));
        assert_eq!(post(&token, json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).0, 202);

        let call = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "screen", "arguments": {"panel": "top"}}});
        thread::scope(|scope| {
            let asked = scope.spawn(|| post(&token, call));
            let got = hub.calls.recv_timeout(Duration::from_secs(5)).unwrap();
            assert_eq!((got.member.as_str(), got.request), ("ann", Request::Screen { panel: Some("top".into()) }));
            got.reply.send(Err("not shared".into())).unwrap();
            let body = asked.join().unwrap().1;
            assert!(body.contains("not shared") && body.contains("\"isError\":true"), "{body}");
        });
        hub.revoke("ann");
        assert_eq!(post(&token, list).0, 401);
    }
}
