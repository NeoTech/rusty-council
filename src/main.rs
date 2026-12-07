mod backend;
mod config;
mod engine;
mod extras;
mod form;
mod guests;
mod providers;
mod settings;
mod suggest;
mod tui;

use anyhow::{Context, Result, bail};
use engine::{Engine, EntryKind};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Set when the terminal closes or we are asked to exit.
pub static QUIT: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: libc::c_int) {
    QUIT.store(true, Ordering::SeqCst);
}

const USAGE: &str = "\
usage: council [options] [WORKFOLDER]       open the group chat
       council [options] run LINE..         run chat lines or /commands without the screen
options:
  --dir DIR            where members and history live (default ./room)
  --skip-permissions   every member runs with all permission checks off (this run only).
                       Aliases: --yolo, --dangerously-skip-permissions";

fn main() -> Result<()> {
    for signal in [libc::SIGHUP, libc::SIGINT, libc::SIGTERM] {
        // SAFETY: the handler only stores to an atomic.
        unsafe { libc::signal(signal, on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t) };
    }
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
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--dir" => dir = PathBuf::from(args.next().context("--dir needs a folder")?),
            "--skip-permissions" | "--yolo" | "--dangerously-skip-permissions" => skip = true,
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(());
            }
            "run" => lines = Some(args.by_ref().collect::<Vec<_>>()),
            other if !other.starts_with('-') && work.is_none() => work = Some(other.to_string()),
            other => bail!("unexpected '{other}'\n{USAGE}"),
        }
    }
    let mut engine = Engine::new(config::Room::open(&dir)?)?;
    engine.skip_all = skip;
    if let Some(folder) = work {
        engine.set_workspace(&folder)?;
    }
    match lines {
        None => tui::run(&mut engine),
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
