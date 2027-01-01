//! What is asked of each agent about its sessions, which each keeps in its own way.

use super::terminal::Pane;
use serde_json::Value;
use std::{
    collections::HashMap,
    fs::File,
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

/// An agent, by where it keeps its sessions. None of them documents it.
pub(super) trait Sessions: Send + Sync {
    /// The sessions a program has open, by id.
    fn open(&self) -> HashMap<String, Process>;

    /// How the session `id`, which `process` has open, is sent a message.
    fn way_in(&self, id: &str, process: &Process) -> Option<WayIn>;

    /// What `process`, with the session `id` open, is doing.
    fn doing(&self, id: &str, process: &Process) -> Doing;

    /// The transcript of the session `id`, a JSON object a line: nowhere until something is said.
    fn transcript(&self, id: &str) -> Option<PathBuf>;

    /// What the person and the agent said and did in `record`, of a transcript.
    fn entries(&self, record: &Value) -> Vec<Entry>;
}

/// A program with a session open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Process {
    pub(super) pid: u32,
    /// The file that says so.
    pub(super) file: PathBuf,
}

/// How a session is sent a message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum WayIn {
    /// As if typed in its terminal.
    Typed(Pane),
    /// By a command of the agent's own, its words, with the message as the value of an option.
    Command(Vec<String>, &'static str),
}

/// What a session is doing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Doing {
    Nothing,
    /// Working, as far as can be told.
    Working,
    /// Waiting for the person, for this.
    Waiting(String),
}

/// Something in a session's transcript.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Entry {
    /// The person said this.
    Asked(String),
    /// The agent said this, in the message with this id.
    Said { id: String, text: String },
    /// The agent called a tool: the call's id, and what it does, in a line.
    Tool { id: String, title: String },
    /// The turn ended.
    Ended,
    /// The person stopped the turn.
    Stopped,
}

/// A session a program has open.
pub(super) struct Open<'a> {
    pub(super) sessions: &'a dyn Sessions,
    pub(super) id: String,
    pub(super) process: Process,
    pub(super) way_in: WayIn,
}

impl Open<'_> {
    /// What it is doing, or `None` if it has been closed.
    pub(super) fn doing(&self) -> Option<Doing> {
        is_alive(self.process.pid).then(|| self.sessions.doing(&self.id, &self.process))
    }

    /// Its transcript, read from its end as it is now.
    pub(super) fn transcript(&self) -> Transcript<'_> {
        let read = self
            .sessions
            .transcript(&self.id)
            .and_then(|path| std::fs::metadata(path).ok())
            .map_or(0, |file| file.len());
        Transcript { of: self, read }
    }
}

/// A session's transcript, read as it grows.
pub(super) struct Transcript<'a> {
    of: &'a Open<'a>,
    /// How much of it has been read.
    read: u64,
}

impl Transcript<'_> {
    /// What has been written since it was last read, but for a line still being written.
    pub(super) fn more(&mut self) -> Vec<Entry> {
        let text = self.of.sessions.transcript(&self.of.id).and_then(|path| {
            let mut text = vec![];
            let mut file = File::open(path).ok()?;
            file.seek(SeekFrom::Start(self.read)).ok()?;
            file.read_to_end(&mut text).ok()?;
            Some(text)
        });
        let text = text.unwrap_or_default();
        let whole = text.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
        self.read += whole as u64;
        text[..whole]
            .split(|b| *b == b'\n')
            .filter_map(|line| serde_json::from_slice(line).ok())
            .flat_map(|record| self.of.sessions.entries(&record))
            .collect()
    }
}

/// A tool call in a line: its `name`, and which of its arguments, `input`, says what it is for.
pub(super) fn title(name: &str, input: &Value) -> String {
    let what = [
        "toolSummary",
        "description",
        "file_path",
        "pattern",
        "query",
        "url",
        "command",
        "CommandLine",
    ]
    .into_iter()
    .find_map(|argument| input[argument].as_str())
    .and_then(|what| what.lines().next())
    .map(|what| what.trim_matches('"'));
    match what {
        Some(what) if !what.is_empty() => format!("{name}: {what}"),
        _ => name.to_owned(),
    }
}

/// The files directly in `dir` ending in `.<extension>` that a program has open, by their names
/// less that, with the program. A lock file is left by a program that has gone.
#[cfg(target_os = "linux")]
pub(super) fn held(dir: &Path, extension: &str) -> HashMap<String, Process> {
    let mut held = HashMap::new();
    let entries = |dir: &Path| std::fs::read_dir(dir).into_iter().flatten().flatten();
    let Ok(dir) = dir.canonicalize() else {
        return held;
    };
    for process in entries(Path::new("/proc")) {
        let Some(pid) = process.file_name().to_str().and_then(|n| n.parse().ok()) else {
            continue;
        };
        for descriptor in entries(&process.path().join("fd")) {
            if let Ok(file) = std::fs::read_link(descriptor.path()) {
                hold(&mut held, &dir, extension, pid, file);
            }
        }
    }
    held
}

/// The files directly in `dir` ending in `.<extension>` that a program has open, by their names
/// less that, with the program. A lock file is left by a program that has gone.
#[cfg(not(target_os = "linux"))]
pub(super) fn held(dir: &Path, extension: &str) -> HashMap<String, Process> {
    let mut held = HashMap::new();
    let Ok(dir) = dir.canonicalize() else {
        return held;
    };
    // It fails if there is any file it can't read, having said what it could.
    let said = std::process::Command::new("lsof")
        .args(["-w", "-F", "pn", "+d"])
        .arg(&dir)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .map(|ran| String::from_utf8_lossy(&ran.stdout).into_owned())
        .unwrap_or_default();
    let mut pid = None;
    for line in said.lines() {
        if let Some(process) = line.strip_prefix('p') {
            pid = process.parse().ok();
        } else if let (Some(pid), Some(file)) = (pid, line.strip_prefix('n')) {
            hold(&mut held, &dir, extension, pid, PathBuf::from(file));
        }
    }
    held
}

fn hold(held: &mut HashMap<String, Process>, dir: &Path, extension: &str, pid: u32, file: PathBuf) {
    if file.parent() == Some(dir)
        && file.extension().is_some_and(|e| e == extension)
        && let Some(name) = file.file_stem().and_then(|name| name.to_str())
    {
        held.insert(name.to_owned(), Process { pid, file });
    }
}

#[cfg(unix)]
pub(super) fn is_alive(pid: u32) -> bool {
    // SAFETY: kill(2) with signal 0 sends nothing and touches no memory.
    let killed = unsafe { libc::kill(pid as libc::pid_t, 0) };
    killed == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

/// The terminals sessions are open in run only on unix.
#[cfg(not(unix))]
pub(super) fn is_alive(_: u32) -> bool {
    false
}

/// The directory the variable `var` has, or else `default`, from the person's home.
pub(super) fn directory(var: Option<&str>, default: &str) -> Result<PathBuf, String> {
    if let Some(dir) = var.and_then(std::env::var_os).filter(|dir| !dir.is_empty()) {
        return Ok(PathBuf::from(dir));
    }
    etcetera::home_dir()
        .map(|home| home.join(default))
        .map_err(|_| "Couldn't find your home directory: set HOME".to_owned())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_file_is_held_while_a_program_has_it_open() {
        let dir = temp_dir::TempDir::new().unwrap();
        let path = dir.path().join("abc-1.lock");
        let file = File::create(&path).unwrap();
        File::create(dir.path().join("left-behind.lock")).unwrap();
        let _other = File::create(dir.path().join("abc-1.other")).unwrap();
        let names = || {
            let held = held(dir.path(), "lock");
            let pids: Vec<u32> = held.values().map(|process| process.pid).collect();
            assert!(pids.iter().all(|pid| *pid == std::process::id()));
            held.into_keys().collect::<Vec<_>>()
        };
        assert_eq!(names(), ["abc-1"]);
        drop(file);
        assert_eq!(names(), Vec::<String>::new());
    }
}
