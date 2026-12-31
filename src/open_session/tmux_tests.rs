//! Sending a message to a session open in a real tmux, whose agent is a stand-in for Claude Code:
//! the test program itself, as the environment of the system's own programs can't be read on macOS.

use super::{agent::*, claude::Claude, send::send};
use serde_json::{Value, json};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

const DIR: &str = "DELTA_TEST_CLAUDE_DIR";
const TYPED: &str = "DELTA_TEST_TYPED";
const ID: &str = "abc-1";

/// A tmux server of its own, killed when dropped.
struct Tmux(PathBuf);

impl Tmux {
    fn command(&self) -> Command {
        let mut command = Command::new("tmux");
        command.args(["-f", "/dev/null", "-S"]).arg(&self.0);
        command.stdin(Stdio::null()).stderr(Stdio::null());
        command
    }
}

impl Drop for Tmux {
    fn drop(&mut self) {
        let _ = self.command().arg("kill-server").status();
    }
}

/// Whether tmux is installed: without it a test that needs it checks nothing, unless
/// `GITU_REQUIRE_COMMANDS` is set on Linux, as in CI.
fn has_tmux() -> bool {
    let has = Command::new("tmux").arg("-V").output().is_ok();
    let required = cfg!(target_os = "linux") && std::env::var_os("GITU_REQUIRE_COMMANDS").is_some();
    assert!(has || !required, "tmux is not installed");
    has
}

/// Send `message` to a session with `typed` in its input box, giving the updates and how it ended,
/// and what its transcript then says the person asked.
/// `scrolled` is whether the person is scrolling back in its pane.
fn send_to_session(
    typed: &str,
    scrolled: bool,
    message: &str,
) -> (Vec<Value>, Result<&'static str, String>, Vec<String>) {
    let dir = temp_dir::TempDir::new().unwrap();
    let tmux = Tmux(dir.path().join("tmux"));
    let status = tmux
        .command()
        .args(["new-session", "-d", "-x", "80", "-y", "24"])
        .args(["-e", &format!("{DIR}={}", dir.path().display())])
        .args(["-e", &format!("{TYPED}={typed}")])
        .arg("--")
        .arg(std::env::current_exe().unwrap())
        .args(["--exact", "open_session::tmux_tests::stand_in_for_claude"])
        .args(["--ignored", "--nocapture"])
        .status()
        .unwrap();
    assert!(status.success());

    let sessions = Claude::at(dir.path().to_owned());
    let deadline = Instant::now() + Duration::from_secs(10);
    let process = loop {
        if let Some(process) = sessions.open().remove(ID) {
            break process;
        }
        assert!(Instant::now() < deadline, "the stand-in didn't start");
        std::thread::sleep(Duration::from_millis(20));
    };
    let way_in = sessions.way_in(ID, &process).expect("its pane is found");
    let open = Open {
        sessions: &sessions,
        id: ID.to_owned(),
        process,
        way_in,
    };
    if scrolled {
        assert!(tmux.command().arg("copy-mode").status().unwrap().success());
    }
    let mut updates = vec![];
    let ended = send(&open, message, &AtomicBool::new(false), &mut |update| {
        updates.push(update)
    });
    let transcript = sessions.transcript(ID).unwrap();
    let asked = fs::read_to_string(transcript)
        .unwrap()
        .lines()
        .flat_map(|line| sessions.entries(&serde_json::from_str(line).unwrap()))
        .filter_map(|entry| match entry {
            Entry::Asked(text) => Some(text),
            _ => None,
        })
        .collect();
    (updates, ended.map(|reason| reason.as_str()), asked)
}

#[test]
fn a_message_is_sent_to_a_session_in_tmux_and_answered() {
    if !has_tmux() {
        return;
    }
    for scrolled in [false, true] {
        let (updates, ended, asked) = send_to_session("", scrolled, "Is $HOME right; or \"not\"?");
        assert_eq!(ended, Ok("end_turn"), "{scrolled}");
        assert_eq!(asked, ["Is $HOME right; or \"not\"?"]);
        let texts: Vec<&str> = updates
            .iter()
            .filter_map(|update| update["content"]["text"].as_str())
            .collect();
        assert_eq!(texts, ["It is fine."]);
    }
}

#[test]
fn nothing_is_sent_to_a_session_in_tmux_with_something_typed_in_it() {
    if !has_tmux() {
        return;
    }
    let (updates, ended, asked) = send_to_session("half a thought", false, "Is it right?");
    let why = ended.unwrap_err();
    assert!(why.contains("'half a thought'"), "{why}");
    assert_eq!(updates, Vec::<Value>::new());
    assert_eq!(asked, Vec::<String>::new());
}

/// Run by the tests above, in tmux: shows an input box, and answers what is typed in it, a line, as
/// Claude Code records it.
#[test]
#[ignore = "run in tmux by the tests of sending a message"]
fn stand_in_for_claude() {
    let Some(dir) = std::env::var_os(DIR).map(PathBuf::from) else {
        return;
    };
    let write = |path: &Path, text: &str| {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .unwrap();
        file.write_all(text.as_bytes()).unwrap();
    };
    let transcript = dir.join(format!("projects/here/{ID}.jsonl"));
    let record = |record: Value| write(&transcript, &format!("{record}\n"));
    let pid = std::process::id();
    let says = |status: &str| {
        let whole = dir.join(format!("{pid}.new"));
        let state = json!({"pid": pid, "sessionId": ID, "status": status});
        fs::write(&whole, state.to_string()).unwrap();
        fs::create_dir_all(dir.join("sessions")).unwrap();
        fs::rename(whole, dir.join(format!("sessions/{pid}.json"))).unwrap();
    };
    let draw = |typed: &str| {
        let rule = "─".repeat(40);
        // The box, then the cursor after what is typed in it, where the terminal echoes the rest.
        print!(
            "\x1b[H\x1b[2J{rule}\r\n❯ {typed}\r\n{rule}\x1b[2;{}H",
            3 + typed.len()
        );
        std::io::stdout().flush().unwrap();
    };
    record(json!({"type": "system", "subtype": "turn_duration"}));
    draw(&std::env::var(TYPED).unwrap());
    says("idle");
    for line in std::io::stdin().lines().map_while(Result::ok) {
        says("busy");
        draw("");
        record(json!({"type": "user", "message": {"content": line}}));
        record(json!({"type": "assistant", "uuid": "u", "message": {
            "content": [{"type": "text", "text": "It is fine."}]}}));
        record(json!({"type": "system", "subtype": "turn_duration"}));
        says("idle");
    }
}
