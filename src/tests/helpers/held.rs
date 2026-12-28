//! A command that waits until the test releases it, for testing that delta tui never waits for a
//! slow command and never shows what a superseded run printed. It is the subprocess counterpart
//! of [`FakeGitHub`](crate::tests::pr)'s held answers.

use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long a run waits to be released before it gives up, so that a test of a UI that wrongly
/// waits for it fails rather than hangs.
const GIVE_UP_AFTER: Duration = Duration::from_secs(10);

const SCRIPT: &str = r#"dir="$1"; ticks="$2"; shift 2
echo "start $$ $*" >> "$dir/runs"
if [ -f "$dir/first" ]; then cat "$dir/first"; fi
i=0
while [ ! -e "$dir/release-all" ] && [ ! -e "$dir/release-$$" ]; do
    i=$((i + 1))
    if [ "$i" -ge "$ticks" ]; then
        echo "held command was never released" >&2
        exit 3
    fi
    sleep 0.01
done
"$@"
status=$?
echo "finish $$" >> "$dir/runs"
exit $status
"#;

/// One run of a [`Held`] command, as it recorded itself.
#[derive(Debug, Clone, PartialEq)]
pub struct Run {
    pub pid: u32,
    /// The arguments of the wrapped command, joined by spaces.
    pub args: String,
    /// Whether the wrapped command ran to its end. A run that was killed never does.
    pub finished: bool,
}

/// A command that, each time it runs, records that it started, prints what
/// [`Held::print_first`] gave it, waits until the test releases it, then runs the command it
/// wraps and records that it finished.
pub struct Held {
    dir: PathBuf,
    give_up_after: Duration,
}

impl Held {
    /// A held command keeping its records in `dir`, which it creates.
    pub fn new(dir: &Path) -> Self {
        Self::giving_up_after(dir, GIVE_UP_AFTER)
    }

    pub fn giving_up_after(dir: &Path, give_up_after: Duration) -> Self {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join("held.sh"), SCRIPT).unwrap();
        Self {
            dir: dir.to_path_buf(),
            give_up_after,
        }
    }

    /// The argv of a command that holds each run, then runs `wrapped`.
    pub fn command(&self, wrapped: &[&str]) -> Vec<String> {
        let ticks = (self.give_up_after.as_millis() / 10).max(1);
        [
            "sh".to_owned(),
            slashed(&self.dir.join("held.sh")),
            slashed(&self.dir),
            ticks.to_string(),
        ]
        .into_iter()
        .chain(wrapped.iter().map(|arg| (*arg).to_owned()))
        .collect()
    }

    /// Have each run print `text` before it waits to be released.
    pub fn print_first(&self, text: &str) {
        std::fs::write(self.dir.join("first"), text).unwrap();
    }

    /// Release every run, those started and those to come.
    pub fn release(&self) {
        std::fs::write(self.dir.join("release-all"), "").unwrap();
    }

    /// Hold every run started from now on, undoing [`Held::release`].
    pub fn hold(&self) {
        let _ = std::fs::remove_file(self.dir.join("release-all"));
    }

    /// Release `run` alone.
    pub fn release_run(&self, run: &Run) {
        std::fs::write(self.dir.join(format!("release-{}", run.pid)), "").unwrap();
    }

    /// The runs started so far, in the order they started.
    pub fn runs(&self) -> Vec<Run> {
        let records = std::fs::read_to_string(self.dir.join("runs")).unwrap_or_default();
        let finished: Vec<u32> = records
            .lines()
            .filter_map(|line| line.strip_prefix("finish "))
            .map(|pid| pid.parse().unwrap())
            .collect();
        records
            .lines()
            .filter_map(|line| line.strip_prefix("start "))
            .map(|rest| {
                let (pid, args) = rest.split_once(' ').unwrap_or((rest, ""));
                let pid = pid.parse().unwrap();
                Run {
                    pid,
                    args: args.to_owned(),
                    finished: finished.contains(&pid),
                }
            })
            .collect()
    }
}

impl Drop for Held {
    /// Release every run, so that none is left waiting after the test.
    fn drop(&mut self) {
        self.release();
    }
}

/// `path` with forward slashes, as `sh` on Windows (MSYS2's) takes it.
fn slashed(path: &Path) -> String {
    path.to_str().unwrap().replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::process::{Command, Stdio};
    use std::time::Instant;

    fn spawn(held: &Held, wrapped: &[&str]) -> std::process::Child {
        let argv = held.command(wrapped);
        Command::new(&argv[0])
            .args(&argv[1..])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap()
    }

    fn wait_until(done: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done() {
            assert!(Instant::now() < deadline, "timed out");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn a_run_waits_to_be_released_then_runs_the_command_it_wraps() {
        let dir = temp_dir::TempDir::new().unwrap();
        let held = Held::new(dir.path());
        let child = spawn(&held, &["echo", "hello"]);
        wait_until(|| held.runs().len() == 1);
        std::thread::sleep(Duration::from_millis(50));
        assert!(!held.runs()[0].finished);

        held.release();
        let output = child.wait_with_output().unwrap();
        assert_eq!(String::from_utf8_lossy(&output.stdout), "hello\n");
        assert_eq!(
            held.runs(),
            vec![Run {
                pid: held.runs()[0].pid,
                args: "echo hello".into(),
                finished: true,
            }]
        );
    }

    #[test]
    fn what_a_run_prints_first_comes_before_it_is_released() {
        let dir = temp_dir::TempDir::new().unwrap();
        let held = Held::new(dir.path());
        held.print_first("first\n");
        let mut child = spawn(&held, &["echo", "rest"]);
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let mut line = String::new();
        stdout.read_line(&mut line).unwrap();
        assert_eq!(line, "first\n");
        assert!(!held.runs()[0].finished);

        held.release();
        line.clear();
        stdout.read_line(&mut line).unwrap();
        assert_eq!(line, "rest\n");
        child.wait().unwrap();
    }

    #[test]
    fn releasing_one_run_leaves_the_others_held() {
        let dir = temp_dir::TempDir::new().unwrap();
        let held = Held::new(dir.path());
        let first = spawn(&held, &["echo", "1"]);
        wait_until(|| held.runs().len() == 1);
        let second = spawn(&held, &["echo", "2"]);
        wait_until(|| held.runs().len() == 2);

        held.release_run(&held.runs()[1]);
        let output = second.wait_with_output().unwrap();
        assert_eq!(String::from_utf8_lossy(&output.stdout), "2\n");
        let runs = held.runs();
        assert!(!runs[0].finished);
        assert!(runs[1].finished);

        held.release();
        first.wait_with_output().unwrap();
    }

    #[test]
    fn a_run_never_released_gives_up() {
        let dir = temp_dir::TempDir::new().unwrap();
        let held = Held::giving_up_after(dir.path(), Duration::from_millis(100));
        let output = spawn(&held, &["echo", "never"]).wait_with_output().unwrap();
        assert!(!output.status.success());
        assert_eq!(String::from_utf8_lossy(&output.stdout), "");
        assert_eq!(
            String::from_utf8_lossy(&output.stderr),
            "held command was never released\n"
        );
        assert!(!held.runs()[0].finished);
    }
}
