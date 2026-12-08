//! The socket to the server, opened again whenever it drops.

use eframe::egui;
use protocol::{ToBrowser, ToServer};
use std::cell::RefCell;
use std::rc::Rc;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::*;
use web_sys::{BinaryType, MessageEvent, WebSocket};

pub enum Incoming {
    Message(Box<ToBrowser>),
    /// A piece of a panel's screen.
    Screen(Vec<u8>),
}

type Inbox = Rc<RefCell<Vec<Incoming>>>;

pub struct Link {
    socket: Option<WebSocket>,
    inbox: Inbox,
    ctx: egui::Context,
    /// When to try again, in the context's seconds.
    retry: f64,
    was_open: bool,
}

/// `ws://host/ws?key=…`, from the address of the page.
fn address() -> Option<String> {
    let location = web_sys::window()?.location();
    let scheme = if location.protocol().ok()? == "https:" { "wss" } else { "ws" };
    // The key sits after `#`, which is never sent in a page request.
    let key = key_from(&location.hash().ok()?);
    // Without one there is nothing to try yet: the page asks for it.
    (!key.is_empty()).then(|| Some(format!("{scheme}://{}/ws?key={key}", location.host().ok()?)))?
}

/// The key in what was given: a bare key, or an address ending in `#key`.
pub fn key_from(text: &str) -> String {
    let key = text.rsplit('#').next().unwrap_or_default();
    key.chars().filter(char::is_ascii_alphanumeric).collect()
}

/// Whether the page's address carries a key.
pub fn has_key() -> bool {
    web_sys::window().and_then(|w| w.location().hash().ok()).is_some_and(|hash| !key_from(&hash).is_empty())
}

fn connect(inbox: &Inbox, ctx: &egui::Context) -> Option<WebSocket> {
    let socket = WebSocket::new(&address()?).ok()?;
    socket.set_binary_type(BinaryType::Arraybuffer);
    let (into, repaint) = (inbox.clone(), ctx.clone());
    let arrived = Closure::<dyn FnMut(MessageEvent)>::new(move |event: MessageEvent| {
        let data = event.data();
        if let Some(text) = data.as_string() {
            if let Ok(message) = serde_json::from_str(&text) {
                into.borrow_mut().push(Incoming::Message(Box::new(message)));
            }
        } else if data.is_instance_of::<js_sys::ArrayBuffer>() {
            into.borrow_mut().push(Incoming::Screen(js_sys::Uint8Array::new(&data).to_vec()));
        }
        repaint.request_repaint();
    });
    socket.set_onmessage(Some(arrived.as_ref().unchecked_ref()));
    arrived.forget();
    for set in [WebSocket::set_onopen, WebSocket::set_onclose] {
        let repaint = ctx.clone();
        let changed = Closure::<dyn FnMut()>::new(move || repaint.request_repaint());
        set(&socket, Some(changed.as_ref().unchecked_ref()));
        changed.forget();
    }
    Some(socket)
}

impl Link {
    pub fn new(ctx: egui::Context) -> Link {
        let inbox = Inbox::default();
        let socket = connect(&inbox, &ctx);
        Link { socket, inbox, ctx, retry: 0.0, was_open: false }
    }

    pub fn open(&self) -> bool {
        self.socket.as_ref().is_some_and(|s| s.ready_state() == WebSocket::OPEN)
    }

    /// Reconnect when due. True when the connection has just been made.
    pub fn keep(&mut self) -> bool {
        let now = self.ctx.input(|i| i.time);
        let closed = self.socket.as_ref().is_none_or(|s| s.ready_state() == WebSocket::CLOSED);
        if closed {
            if now >= self.retry {
                self.retry = now + 2.0;
                self.socket = connect(&self.inbox, &self.ctx);
            }
            self.ctx.request_repaint_after(std::time::Duration::from_millis(500));
        }
        let open = self.open();
        let fresh = open && !self.was_open;
        self.was_open = open;
        fresh
    }

    pub fn receive(&self) -> Vec<Incoming> {
        std::mem::take(&mut self.inbox.borrow_mut())
    }

    /// False when there is nobody to send to.
    pub fn send(&self, message: &ToServer) -> bool {
        let Some(socket) = self.socket.as_ref().filter(|_| self.open()) else { return false };
        serde_json::to_string(message).is_ok_and(|text| socket.send_with_str(&text).is_ok())
    }
}
