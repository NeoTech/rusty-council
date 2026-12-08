mod app;
mod backend;
mod config;
mod engine;
mod extras;
mod form;
mod guests;
mod hub;
mod os;
mod pane;
mod panels;
mod providers;
mod serve;
mod settings;
mod sheets;
mod suggest;
mod teams;
mod templates;
mod tui;
mod update;

use anyhow::{Context, Result, bail};
use engine::{Engine, EntryKind};
use std::io::IsTerminal;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Set when the terminal closes or we are asked to exit.
pub static QUIT: AtomicBool = AtomicBool::new(false);

const USAGE: &str = "\
usage: council [options] [WORKFOLDER]       open the group chat
       council [options] run LINE..         run chat lines or /commands without the screen
       council [options] serve [--listen ADDRESS] [--port PORT] [WORKFOLDER]
                                            the same room with its screen in a browser
       council update [--check]             install the latest release, or only look
       council --version
options:
  --dir DIR            where members and history live (default ./room)
  --skip-permissions   every member runs with all permission checks off (this run only).
                       Aliases: --yolo, --dangerously-skip-permissions";

fn main() -> Result<()> {
    os::on_quit(&QUIT);
    // Reading a closed terminal can spin without returning, so a normal exit
    // may never happen. This ends the process and its agents regardless.
    std::thread::spawn(|| {
        while !QUIT.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(100));
        }
        std::thread::sleep(Duration::from_secs(5));
        backend::kill_all();
        std::process::exit(1);
    });
    let mut args = std::env::args().skip(1);
    let mut dir = PathBuf::from("room");
    let (mut work, mut skip, mut lines) = (None, false, None);
    let (mut serve, mut listen, mut port) = (false, None, None);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--dir" => dir = PathBuf::from(args.next().context("--dir needs a folder")?),
            "--skip-permissions" | "--yolo" | "--dangerously-skip-permissions" => skip = true,
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(());
            }
            "-V" | "--version" => {
                println!("council {}", env!("CARGO_PKG_VERSION"));
                return Ok(());
            }
            "update" if work.is_none() => {
                let only_check = match args.next().as_deref() {
                    None => false,
                    Some("--check") => true,
                    Some(other) => bail!("unknown option {other}\n{USAGE}"),
                };
                return update::run(only_check);
            }
            "serve" if work.is_none() => serve = true,
            "--listen" => listen = Some(args.next().context("--listen needs an address")?),
            "--port" => port = Some(args.next().context("--port needs a number")?.parse::<u16>().context("--port needs a number")?),
            "run" => lines = Some(args.by_ref().collect::<Vec<_>>()),
            other if !other.starts_with('-') && work.is_none() => work = Some(other.to_string()),
            other => bail!("unexpected '{other}'\n{USAGE}"),
        }
    }
    if !serve && (listen.is_some() || port.is_some()) {
        bail!("--listen and --port belong to `council serve`\n{USAGE}");
    }
    // mintty (Git Bash's own window) hands a program pipes instead of a terminal.
    if cfg!(windows) && !serve && lines.is_none() && !std::io::stdin().is_terminal() {
        bail!("this window is not a terminal council can draw in. Use Windows Terminal, or run: winpty council");
    }
    // Not for `update`, whose clean-up helper has to outlive us.
    os::contain_children();
    let mut engine = Engine::new(config::Room::open(&dir)?)?;
    engine.skip_all = skip;
    if let Some(folder) = work {
        engine.set_workspace(&folder)?;
    }
    if serve {
        let listen = listen.unwrap_or_else(|| "127.0.0.1".into());
        return serve::run(app::App::new(engine), &listen, port.unwrap_or(8080));
    }
    match lines {
        None => tui::run(&mut app::App::new(engine)),
        Some(lines) => {
            let mut seen = engine.entries.len();
            for line in &lines {
                println!("> {line}");
                engine.input(line);
                loop {
                    engine.poll();
                    // /clear and /rewind shorten the chat; then show only the notice.
                    if seen > engine.entries.len() {
                        seen = engine.entries.len().saturating_sub(1);
                    }
                    for e in &engine.entries[seen..] {
                        if e.from != engine::HUMAN {
                            let tag = if e.kind == EntryKind::Say { String::new() } else { format!(" ({:?})", e.kind) };
                            println!("{}{tag}: {}\n", e.from, e.text);
                        }
                    }
                    seen = engine.entries.len();
                    if QUIT.load(Ordering::SeqCst) {
                        engine.shutdown();
                        return Ok(());
                    }
                    if !engine.busy() {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
            }
            Ok(())
        }
    }
}
