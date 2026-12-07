//! Everything that differs between Linux, macOS and Windows.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::AtomicBool;

pub fn home() -> Option<PathBuf> {
    let var = |name| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    var("HOME").or_else(|| var("USERPROFILE"))
}

/// Where per-user settings live.
pub fn config_home() -> Option<PathBuf> {
    let var = |name| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    var("XDG_CONFIG_HOME").or_else(|| match cfg!(windows) {
        true => var("APPDATA"),
        false => home().map(|h| h.join(".config")),
    })
}

/// `canonicalize`, without the `\\?\` form Windows tools cannot read.
pub fn canonical(path: &Path) -> std::io::Result<PathBuf> {
    dunce::canonicalize(path)
}

/// The executable behind a command name. Windows only finds `.exe` by itself.
pub fn find(program: &str) -> Option<PathBuf> {
    let endings: &[&str] = if cfg!(windows) { &["exe", "cmd", "bat"] } else { &[] };
    let with_endings = |base: PathBuf| {
        let mut all: Vec<PathBuf> = endings.iter().map(|e| base.with_extension(e)).collect();
        // On Windows a bare file (an npm shell script) cannot be run.
        if !cfg!(windows) || base.extension().is_some() {
            all.insert(0, base);
        }
        all.into_iter().find(|p| p.is_file())
    };
    if program.contains(std::path::is_separator) {
        return with_endings(PathBuf::from(program));
    }
    std::env::split_paths(&std::env::var_os("PATH")?).find_map(|dir| with_endings(dir.join(program)))
}

pub fn command(program: &str) -> Command {
    Command::new(find(program).unwrap_or_else(|| PathBuf::from(program)))
}

/// An absolute path as claude's permission rules want it: `//home/me/x`, and
/// on Windows `//c/Users/me/x`. A wrong form protects nothing.
pub fn rule_path(path: &Path) -> String {
    posix_rule(&path.display().to_string(), cfg!(windows))
}

fn posix_rule(path: &str, windows: bool) -> String {
    if !windows {
        return format!("/{path}");
    }
    let path = path.strip_prefix(r"\\?\").unwrap_or(path).replace('\\', "/");
    match path.split_once(':') {
        Some((drive, rest)) if drive.len() == 1 => format!("//{}{rest}", drive.to_ascii_lowercase()),
        // A network share already starts with two slashes.
        _ => path,
    }
}

/// Make `link` show the folder `target`. Windows uses a junction, which needs
/// no special rights.
pub fn link_dir(target: &Path, link: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    return std::os::unix::fs::symlink(target, link);
    #[cfg(windows)]
    {
        let base = link.parent().unwrap_or(Path::new("."));
        junction::create(canonical(&base.join(target))?, link)
    }
}

/// Set `flag` when the terminal closes or we are asked to exit.
pub fn on_quit(flag: &'static AtomicBool) {
    platform::on_quit(flag);
}

/// Windows: make every process we start end when we do, however we end.
pub fn contain_children() {
    platform::contain_children();
}

/// Start a child in its own group, so that it can be stopped as one.
pub fn own_group(command: &mut Command) {
    platform::own_group(command);
}

/// Ask a child started with `own_group` to stop, where that exists.
pub fn interrupt(pid: u32) {
    platform::interrupt(pid);
}

/// A process and all its descendants, to be ended with `kill`. The CLIs start
/// commands in groups of their own, so ending the CLI alone would leave those.
pub fn tree(root: u32) -> Vec<i64> {
    platform::tree(root)
}

pub fn kill(victims: &[i64]) {
    platform::kill(victims);
}

#[cfg(unix)]
mod platform {
    use std::os::unix::process::CommandExt;
    use std::process::Command;
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicBool, Ordering};

    static QUIT: OnceLock<&'static AtomicBool> = OnceLock::new();

    extern "C" fn on_signal(_: libc::c_int) {
        if let Some(flag) = QUIT.get() {
            flag.store(true, Ordering::SeqCst);
        }
    }

    pub fn on_quit(flag: &'static AtomicBool) {
        let _ = QUIT.set(flag);
        for signal in [libc::SIGHUP, libc::SIGINT, libc::SIGTERM] {
            // SAFETY: the handler only reads a set OnceLock and stores to an atomic.
            unsafe { libc::signal(signal, on_signal as extern "C" fn(libc::c_int) as libc::sighandler_t) };
        }
    }

    pub fn contain_children() {}

    pub fn own_group(command: &mut Command) {
        command.process_group(0);
        #[cfg(target_os = "linux")]
        // SAFETY: prctl is async-signal-safe. The spawning thread outlives the child.
        unsafe {
            command.pre_exec(|| {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL);
                Ok(())
            });
        }
    }

    pub fn interrupt(pid: u32) {
        // SAFETY: a signal to the group of our own child.
        unsafe { libc::kill(-(pid as libc::pid_t), libc::SIGINT) };
    }

    /// Every process and its parent.
    fn parents() -> Vec<(i64, i64)> {
        if cfg!(target_os = "linux") {
            let mut found = Vec::new();
            for entry in std::fs::read_dir("/proc").into_iter().flatten().flatten() {
                let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse::<i64>().ok()) else { continue };
                let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else { continue };
                // "pid (name) state ppid ..." where the name may contain spaces.
                let ppid = stat.rsplit_once(')').and_then(|(_, rest)| rest.split_whitespace().nth(1)?.parse().ok());
                found.extend(ppid.map(|p| (pid, p)));
            }
            return found;
        }
        let out = Command::new("ps").args(["-A", "-o", "pid=,ppid="]).output();
        let text = out.map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
        let pair = |line: &str| {
            let mut words = line.split_whitespace().map(str::parse::<i64>);
            Some((words.next()?.ok()?, words.next()?.ok()?))
        };
        text.lines().filter_map(pair).collect()
    }

    pub fn tree(root: u32) -> Vec<i64> {
        let parents = parents();
        let mut found = vec![i64::from(root)];
        let mut next = 0;
        while next < found.len() {
            let parent = found[next];
            found.extend(parents.iter().filter(|(_, p)| *p == parent).map(|(c, _)| *c));
            next += 1;
        }
        // At least reaches the group if the listing failed.
        found.push(-i64::from(root));
        found
    }

    pub fn kill(victims: &[i64]) {
        for pid in victims {
            // SAFETY: plain signals to processes descended from our own children.
            unsafe { libc::kill(*pid as libc::pid_t, libc::SIGKILL) };
        }
    }
}

#[cfg(windows)]
mod platform {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicBool, Ordering};
    use windows_sys::Win32::System::Console::SetConsoleCtrlHandler;
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation, SetInformationJobObject,
    };
    use windows_sys::Win32::System::Threading::{CREATE_NEW_PROCESS_GROUP, GetCurrentProcess};

    static QUIT: OnceLock<&'static AtomicBool> = OnceLock::new();

    unsafe extern "system" fn on_console(_: u32) -> windows_sys::core::BOOL {
        if let Some(flag) = QUIT.get() {
            flag.store(true, Ordering::SeqCst);
        }
        // Closing the window ends us as soon as this returns; give cleanup time.
        std::thread::sleep(std::time::Duration::from_secs(4));
        1
    }

    pub fn on_quit(flag: &'static AtomicBool) {
        let _ = QUIT.set(flag);
        // SAFETY: registers a handler with the required signature.
        unsafe { SetConsoleCtrlHandler(Some(on_console), 1) };
    }

    pub fn contain_children() {
        // SAFETY: the structure is plain data, zero is valid, and its size is
        // passed with it. The job handle is deliberately never closed.
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return;
            }
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let size = std::mem::size_of_val(&limits) as u32;
            let data = std::ptr::from_ref(&limits).cast();
            if SetInformationJobObject(job, JobObjectExtendedLimitInformation, data, size) != 0 {
                AssignProcessToJobObject(job, GetCurrentProcess());
            }
        }
    }

    pub fn own_group(command: &mut Command) {
        command.creation_flags(CREATE_NEW_PROCESS_GROUP);
    }

    /// There is no polite interrupt for a piped child; `kill` follows shortly.
    pub fn interrupt(_pid: u32) {}

    pub fn tree(root: u32) -> Vec<i64> {
        vec![i64::from(root)]
    }

    pub fn kill(victims: &[i64]) {
        for pid in victims {
            let _ = Command::new("taskkill")
                .args(["/T", "/F", "/PID", &pid.to_string()])
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rule_paths_are_absolute_on_every_system() {
        assert_eq!(posix_rule("/home/me/x", false), "//home/me/x");
        assert_eq!(posix_rule(r"C:\Users\me\x", true), "//c/Users/me/x");
        assert_eq!(posix_rule(r"\\?\D:\work", true), "//d/work");
        assert_eq!(posix_rule(r"\\server\share", true), "//server/share");
    }
}
