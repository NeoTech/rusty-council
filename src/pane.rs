//! A program running beside the chat, on a terminal of its own.
//!
//! Its output is read into an in-memory screen that council draws; keys go the
//! other way. Nothing the program prints reaches your real terminal.

use crate::{backend, os};
use anyhow::{Context, Result};
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread;
use tui_term::vt100::{self, Screen};

/// Programs ask the terminal things and wait for the answer.
struct Replies(Sender<Vec<u8>>);

impl vt100::Callbacks for Replies {
    fn unhandled_csi(&mut self, screen: &mut Screen, i1: Option<u8>, _i2: Option<u8>, params: &[&[u16]], c: char) {
        let first = params.first().and_then(|p| p.first()).copied().unwrap_or(0);
        let answer = match (i1, c, first) {
            // Where is the cursor?
            (None, 'n', 6) => {
                let (row, column) = screen.cursor_position();
                format!("\x1b[{};{}R", row + 1, column + 1)
            }
            // Are you all right?
            (None, 'n', 5) => "\x1b[0n".to_string(),
            // What kind of terminal is this?
            (None, 'c', 0) => "\x1b[?1;2c".to_string(),
            (Some(b'>'), 'c', 0) => "\x1b[>0;0;0c".to_string(),
            _ => return,
        };
        let _ = self.0.send(answer.into_bytes());
    }
}

type Parser = vt100::Parser<Replies>;

/// The screen library moves the cursor for `CSI row;column H` but ignores the
/// same thing spelled with `f`, which btop and others use. This rewrites one
/// into the other, across reads.
#[derive(Default)]
enum Escape {
    #[default]
    None,
    Started,
    /// Inside `CSI`; true once it is something other than plain numbers.
    Csi(bool),
}

impl Escape {
    fn respell(&mut self, bytes: &mut [u8]) {
        for byte in bytes {
            *self = match (&*self, *byte) {
                (_, 0x1b) => Escape::Started,
                (Escape::Started, b'[') => Escape::Csi(false),
                (Escape::Csi(other), b'0'..=b';') => Escape::Csi(*other),
                (Escape::Csi(_), 0x20..=0x3f) => Escape::Csi(true),
                (Escape::Csi(false), b'f') => {
                    *byte = b'H';
                    Escape::None
                }
                _ => Escape::None,
            };
        }
    }
}

fn lock(parser: &Mutex<Parser>) -> MutexGuard<'_, Parser> {
    parser.lock().unwrap_or_else(|e| e.into_inner())
}

/// The smallest screen a program is given.
fn size(rows: u16, columns: u16) -> PtySize {
    PtySize { rows: rows.max(2), cols: columns.max(10), pixel_width: 0, pixel_height: 0 }
}

/// A line for each row of the screen. The library's own text joins rows that a
/// program wrote across, which reads as one long line.
fn rows_of(screen: &Screen) -> String {
    let (_, columns) = screen.size();
    let lines: Vec<String> = screen.rows(0, columns).map(|row| row.trim_end().to_string()).collect();
    lines.join("\n").trim_matches('\n').to_string()
}

pub struct Pane {
    parser: Arc<Mutex<Parser>>,
    master: Box<dyn MasterPty + Send>,
    /// Written by a thread of its own: a program that stops reading its input
    /// must not freeze the chat.
    input: Sender<Vec<u8>>,
    killer: Box<dyn ChildKiller + Send + Sync>,
    pid: Option<u32>,
    dirty: Arc<AtomicBool>,
    exit: Arc<Mutex<Option<String>>>,
}

impl Pane {
    pub fn start(command: &str, folder: &Path, rows: u16, columns: u16) -> Result<Pane> {
        let mut words = crate::extras::split_words(command).into_iter();
        let program = words.next().context("the panel has no command")?;
        let found = os::find(&program);
        // `./dash` means the one in the panel's folder.
        let found = found.or_else(|| Some(folder.join(&program)).filter(|p| p.is_file()));
        let found = found.with_context(|| format!("{program} is not installed"))?;
        let mut builder = CommandBuilder::new(found);
        builder.args(words);
        builder.cwd(folder);
        builder.env("TERM", "xterm-256color");
        // The program talks to this pane, not to a tmux around council.
        for name in ["TMUX", "TMUX_PANE", "STY", "COLUMNS", "LINES"] {
            builder.env_remove(name);
        }
        let pair = native_pty_system().openpty(size(rows, columns))?;
        let mut child = pair.slave.spawn_command(builder).with_context(|| format!("could not start {program}"))?;
        drop(pair.slave);
        let pid = child.process_id();
        if let Some(pid) = pid {
            backend::track(pid);
        }
        let (input, to_write) = channel::<Vec<u8>>();
        let mut writer = pair.master.take_writer()?;
        thread::spawn(move || {
            while let Ok(bytes) = to_write.recv() {
                if writer.write_all(&bytes).and_then(|_| writer.flush()).is_err() {
                    break;
                }
            }
        });
        let used = size(rows, columns);
        let parser = Parser::new_with_callbacks(used.rows, used.cols, 0, Replies(input.clone()));
        let parser = Arc::new(Mutex::new(parser));
        let dirty = Arc::new(AtomicBool::new(true));
        let mut reader = pair.master.try_clone_reader()?;
        let (screen, changed) = (parser.clone(), dirty.clone());
        thread::spawn(move || {
            let mut buffer = [0u8; 8192];
            let mut escape = Escape::default();
            while let Ok(n @ 1..) = reader.read(&mut buffer) {
                escape.respell(&mut buffer[..n]);
                lock(&screen).process(&buffer[..n]);
                changed.store(true, Ordering::SeqCst);
            }
        });
        let exit = Arc::new(Mutex::new(None));
        let (ended, changed) = (exit.clone(), dirty.clone());
        let killer = child.clone_killer();
        thread::spawn(move || {
            let how = match child.wait() {
                Ok(status) if status.success() => "ended".to_string(),
                Ok(status) => format!("failed (code {})", status.exit_code()),
                Err(e) => format!("lost: {e}"),
            };
            if let Some(pid) = pid {
                // Anything it left in its group goes with it.
                os::kill(&os::tree(pid));
                backend::untrack(pid);
            }
            *ended.lock().unwrap_or_else(|e| e.into_inner()) = Some(how);
            changed.store(true, Ordering::SeqCst);
        });
        Ok(Pane { parser, master: pair.master, input, killer, pid, dirty, exit })
    }

    /// How the program ended, if it has.
    pub fn exit(&self) -> Option<String> {
        self.exit.lock().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// True once after the screen changed.
    pub fn take_dirty(&self) -> bool {
        self.dirty.swap(false, Ordering::SeqCst)
    }

    /// Draw from the current screen, first telling the program the size.
    pub fn with_screen(&self, rows: u16, columns: u16, draw: impl FnOnce(&Screen)) {
        let used = size(rows, columns);
        let mut parser = lock(&self.parser);
        if parser.screen().size() != (used.rows, used.cols) {
            parser.screen_mut().set_size(used.rows, used.cols);
            let _ = self.master.resize(used);
        }
        draw(parser.screen());
    }

    /// The screen at whatever size it has.
    pub fn peek(&self, look: impl FnOnce(&Screen)) {
        look(lock(&self.parser).screen());
    }

    /// What is on the screen now, as text.
    pub fn text(&self) -> String {
        rows_of(lock(&self.parser).screen())
    }

    pub fn key(&self, key: KeyEvent) {
        let application = lock(&self.parser).screen().application_cursor();
        let bytes = encode(key, application);
        if !bytes.is_empty() {
            let _ = self.input.send(bytes);
        }
    }

    /// Type characters one after another, as a member does.
    pub fn type_text(&self, text: &str) {
        let text: String = text.replace("\r\n", "\n").chars().filter(|c| !c.is_control() || *c == '\n' || *c == '\t').collect();
        let _ = self.input.send(text.replace('\n', "\r").into_bytes());
    }

    /// The screen as a member reads it: the text, then what a reader of plain
    /// text would miss, namely the cursor and anything highlighted.
    pub fn view(&self) -> String {
        let text = self.text();
        let parser = lock(&self.parser);
        let screen = parser.screen();
        let (rows, columns) = screen.size();
        let mut marks = Vec::new();
        for row in 0..rows {
            let mut run = String::new();
            for column in 0..=columns {
                let lit = screen.cell(row, column).filter(|c| c.inverse() || c.bgcolor() != vt100::Color::Default);
                match lit {
                    Some(cell) => run.push_str(if cell.has_contents() { cell.contents() } else { " " }),
                    None => {
                        if !run.trim().is_empty() {
                            marks.push(format!("line {}: {:?}", row + 1, run.trim()));
                        }
                        run.clear();
                    }
                }
            }
        }
        let mut out = format!("<screen>\n{}\n</screen>", text.replace("</", "<\u{200b}/"));
        if !marks.is_empty() {
            marks.truncate(20);
            out.push_str(&format!("\nHighlighted (a selection often is):\n  {}", marks.join("\n  ")));
        }
        if !screen.hide_cursor() {
            let (row, column) = screen.cursor_position();
            out.push_str(&format!("\nCursor: line {}, column {}", row + 1, column + 1));
        }
        out
    }

    /// Send what a browser's terminal typed, already encoded.
    pub fn send(&self, input: &str) {
        let _ = self.input.send(input.as_bytes().to_vec());
    }

    pub fn paste(&self, text: &str) {
        // An escape inside a paste could end the bracket early and type commands.
        let text = text.replace('\x1b', "").replace("\r\n", "\r").replace('\n', "\r");
        let bytes = match lock(&self.parser).screen().bracketed_paste() {
            true => format!("\x1b[200~{text}\x1b[201~"),
            false => text,
        };
        let _ = self.input.send(bytes.into_bytes());
    }
}

impl Drop for Pane {
    /// End the program and everything it started, giving it a moment to save.
    fn drop(&mut self) {
        if self.exit().is_some() {
            return;
        }
        if let Some(pid) = self.pid {
            // Listed while the program lives: detached children are lost after.
            let victims = os::tree(pid);
            os::interrupt(pid);
            for _ in 0..25 {
                if self.exit().is_some() {
                    break;
                }
                thread::sleep(std::time::Duration::from_millis(20));
            }
            os::kill(&victims);
            backend::untrack(pid);
        }
        let _ = self.killer.kill();
    }
}

/// A key as a member names it.
pub fn named_key(name: &str) -> Option<KeyEvent> {
    let low = name.trim().to_lowercase();
    let (ctrl, low) = match low.strip_prefix("ctrl-").or_else(|| low.strip_prefix("ctrl+")) {
        Some(rest) => (true, rest.to_string()),
        None => (false, low),
    };
    let code = match low.as_str() {
        "enter" | "return" => KeyCode::Enter,
        "escape" | "esc" => KeyCode::Esc,
        "tab" => KeyCode::Tab,
        "backspace" => KeyCode::Backspace,
        "delete" | "del" => KeyCode::Delete,
        "space" => KeyCode::Char(' '),
        "up" => KeyCode::Up,
        "down" => KeyCode::Down,
        "left" => KeyCode::Left,
        "right" => KeyCode::Right,
        "home" => KeyCode::Home,
        "end" => KeyCode::End,
        "pageup" => KeyCode::PageUp,
        "pagedown" => KeyCode::PageDown,
        other => match other.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()) {
            Some(n @ 1..=12) => KeyCode::F(n),
            _ => {
                let mut chars = other.chars();
                let c = chars.next().filter(|c| !c.is_control())?;
                if chars.next().is_some() {
                    return None;
                }
                // Keep the case of a bare letter: `G` is not `g`.
                KeyCode::Char(if ctrl { c } else { name.trim().chars().next()? })
            }
        },
    };
    let held = if ctrl { KeyModifiers::CONTROL } else { KeyModifiers::NONE };
    Some(KeyEvent::new(code, held))
}

/// A key as the bytes an xterm would send.
fn encode(key: KeyEvent, application: bool) -> Vec<u8> {
    let held = key.modifiers;
    let (ctrl, alt, shift) =
        (held.contains(KeyModifiers::CONTROL), held.contains(KeyModifiers::ALT), held.contains(KeyModifiers::SHIFT));
    let modifier = 1 + u8::from(shift) + 2 * u8::from(alt) + 4 * u8::from(ctrl);
    // Arrows, Home, End and F1-F4.
    let letter = |c: char, ss3: bool| match modifier {
        1 if ss3 => format!("\x1bO{c}"),
        1 => format!("\x1b[{c}"),
        _ => format!("\x1b[1;{modifier}{c}"),
    };
    let tilde = |n: u8| match modifier {
        1 => format!("\x1b[{n}~"),
        _ => format!("\x1b[{n};{modifier}~"),
    };
    let plain = |bytes: Vec<u8>| if alt { [vec![0x1b], bytes].concat() } else { bytes };
    match key.code {
        KeyCode::Char(c) if ctrl => {
            let code = match c.to_ascii_lowercase() {
                c @ 'a'..='z' => c as u8 - b'a' + 1,
                ' ' | '@' => 0,
                '[' => 27,
                '\\' | '4' => 28,
                ']' | '5' => 29,
                '^' | '6' => 30,
                '_' | '7' | '/' => 31,
                _ => return Vec::new(),
            };
            plain(vec![code])
        }
        KeyCode::Char(c) => plain(c.to_string().into_bytes()),
        KeyCode::Enter => plain(vec![b'\r']),
        KeyCode::Tab => plain(vec![b'\t']),
        KeyCode::BackTab => b"\x1b[Z".to_vec(),
        KeyCode::Backspace => plain(vec![if ctrl { 8 } else { 127 }]),
        KeyCode::Esc => plain(vec![0x1b]),
        KeyCode::Up => letter('A', application).into_bytes(),
        KeyCode::Down => letter('B', application).into_bytes(),
        KeyCode::Right => letter('C', application).into_bytes(),
        KeyCode::Left => letter('D', application).into_bytes(),
        KeyCode::Home => letter('H', application).into_bytes(),
        KeyCode::End => letter('F', application).into_bytes(),
        KeyCode::Insert => tilde(2).into_bytes(),
        KeyCode::Delete => tilde(3).into_bytes(),
        KeyCode::PageUp => tilde(5).into_bytes(),
        KeyCode::PageDown => tilde(6).into_bytes(),
        KeyCode::F(n @ 1..=4) => letter(['P', 'Q', 'R', 'S'][usize::from(n - 1)], true).into_bytes(),
        KeyCode::F(n @ 5..=12) => tilde([15, 17, 18, 19, 20, 21, 23, 24][usize::from(n - 5)]).into_bytes(),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn places_the_cursor_either_way_it_is_spelled() {
        use super::{Escape, rows_of, vt100};
        let mut parser = vt100::Parser::new(3, 10, 0);
        let mut escape = super::Escape::default();
        // Split inside a sequence, as reads are; the `f` in text stays.
        for part in [&b"\x1b[2;"[..], b"3fof\x1b", b"[3;1fab\x1b[1;1Hfull-width"] {
            let mut part = part.to_vec();
            Escape::respell(&mut escape, &mut part);
            parser.process(&part);
        }
        assert_eq!(rows_of(parser.screen()), "full-width\n  of\nab");
    }

    use super::*;

    fn sent(code: KeyCode, held: KeyModifiers, application: bool) -> String {
        String::from_utf8(encode(KeyEvent::new(code, held), application)).unwrap()
    }

    #[test]
    fn keys_are_sent_as_a_terminal_would() {
        let none = KeyModifiers::NONE;
        assert_eq!(sent(KeyCode::Up, none, false), "\x1b[A");
        assert_eq!(sent(KeyCode::Up, none, true), "\x1bOA");
        assert_eq!(sent(KeyCode::Left, KeyModifiers::CONTROL, true), "\x1b[1;5D");
        assert_eq!(sent(KeyCode::Char('c'), KeyModifiers::CONTROL, false), "\x03");
        assert_eq!(sent(KeyCode::Char('x'), KeyModifiers::ALT, false), "\x1bx");
        assert_eq!(sent(KeyCode::F(1), none, false), "\x1bOP");
        assert_eq!(sent(KeyCode::F(10), none, false), "\x1b[21~");
        assert_eq!(sent(KeyCode::Char('å'), none, false), "å");
        let named = |name| named_key(name).map(|k| (k.code, k.modifiers));
        assert_eq!(named("Ctrl-C"), Some((KeyCode::Char('c'), KeyModifiers::CONTROL)));
        assert_eq!(named("pagedown"), Some((KeyCode::PageDown, none)));
        assert_eq!(named("G"), Some((KeyCode::Char('G'), none)));
        assert_eq!((named("F5"), named("f")), (Some((KeyCode::F(5), none)), Some((KeyCode::Char('f'), none))));
        assert_eq!(named("rm -rf"), None);
    }

    #[cfg(unix)]
    #[test]
    fn runs_a_program_and_answers_it() {
        let ask = "bash -c \"printf '\\033[6n'; read -rs -t 5 -d R at && echo answered; stty size; sleep 30\"";
        let pane = Pane::start(ask, Path::new("."), 5, 40).unwrap();
        let shows = |wanted: &str| {
            (0..200).any(|_| {
                thread::sleep(std::time::Duration::from_millis(25));
                pane.text().contains(wanted)
            })
        };
        assert!(shows("answered"), "{}", pane.text());
        assert!(shows("5 40"), "{}", pane.text());
        let marked = Pane::start("bash -c \"printf 'one\\n\\033[7mpicked\\033[0m\\n'; sleep 30\"", Path::new("."), 5, 40).unwrap();
        let seen = (0..200).find_map(|_| {
            thread::sleep(std::time::Duration::from_millis(25));
            Some(marked.view()).filter(|v| v.contains("picked"))
        });
        assert!(seen.unwrap().contains("line 2: \"picked\""));
    }
}
