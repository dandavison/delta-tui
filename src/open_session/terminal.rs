//! The terminals a session can be sent messages in: tmux and Rex. Each has a command that shows a
//! pane's screen, pastes into it, and presses a key in it.

use std::{
    io::Write,
    process::{Command, Stdio},
};

/// A pane of a terminal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Pane {
    Tmux { socket: String, pane: String },
    Rex { block: String },
}

impl Pane {
    /// The pane the process `pid` runs in, if it is one of a terminal here.
    pub(super) fn of(pid: u32) -> Option<Self> {
        let environment = environment(pid)?;
        // A process keeps the variables of every terminal it is within, as tmux within Rex, and of
        // the program that started it, as delta tui, so the pane has to be on the process's own
        // terminal device, and the process what is in the foreground there.
        let of_process = ["-o", "tty=,pgid=,tpgid=", "-p", &pid.to_string()];
        let said = output(Command::new("ps").args(of_process))?;
        let [device, group, foreground] = said.split_whitespace().collect::<Vec<_>>()[..] else {
            return None;
        };
        if group != foreground {
            return None;
        }
        Self::among(&environment, |pane| pane.is_on(device, pid))
    }

    /// The first pane `environment` has that is the one.
    fn among(environment: &[(String, String)], is_it: impl Fn(&Self) -> bool) -> Option<Self> {
        let var = |name: &str| {
            environment
                .iter()
                .find(|(var, _)| var == name)
                .map(|(_, value)| value.clone())
        };
        let tmux = || {
            let socket = var("TMUX")?.split(',').next()?.to_owned();
            Some(Self::Tmux {
                socket,
                pane: var("TMUX_PANE")?,
            })
        };
        let rex = || {
            Some(Self::Rex {
                block: var("REX_BLOCK")?,
            })
        };
        [tmux(), rex()].into_iter().flatten().find(is_it)
    }

    /// Whether the pane is on the terminal device `device`, or runs `pid` itself.
    fn is_on(&self, device: &str, pid: u32) -> bool {
        match self {
            Self::Tmux { pane, .. } => {
                let format = "#{pane_tty}";
                output(
                    self.command()
                        .args(["display-message", "-p", "-t", pane, format]),
                )
                .is_some_and(|tty| tty.trim().trim_start_matches("/dev/") == device)
            }
            Self::Rex { block } => {
                let call = ["block", "call", "-s", block, "-b", block, "process"];
                output(self.command().args(call))
                    .and_then(|said| serde_json::from_str::<serde_json::Value>(&said).ok())
                    .is_some_and(|process| process["foreground"]["pid"] == pid)
            }
        }
    }

    fn command(&self) -> Command {
        match self {
            Self::Tmux { socket, .. } => {
                let mut command = Command::new("tmux");
                command.args(["-S", socket]);
                command
            }
            Self::Rex { .. } => Command::new("rex"),
        }
    }

    /// Its screen, with escape sequences for how it is styled.
    pub(super) fn screen(&self) -> Result<String, String> {
        match self {
            Self::Tmux { pane, .. } => self.run(&["capture-pane", "-e", "-p", "-t", pane], ""),
            Self::Rex { block } => {
                self.run(&["capture", "--format=vt", "-s", block, "-b", block], "")
            }
        }
    }

    /// Paste `text`, as one paste however many lines it has.
    pub(super) fn paste(&self, text: &str) -> Result<(), String> {
        let text = printable(text);
        match self {
            Self::Tmux { pane, .. } => self.tmux_paste(pane, &["-p", "-r"], &text)?,
            Self::Rex { block } => {
                let text = format!("\x1b[200~{}\x1b[201~", text.replace('\n', "\r"));
                self.run(&["send", "-s", block, "-b", block], &text)?;
            }
        }
        Ok(())
    }

    pub(super) fn press_enter(&self) -> Result<(), String> {
        match self {
            // Not with `send-keys`, which in a pane the person is scrolling back in moves there.
            Self::Tmux { pane, .. } => self.tmux_paste(pane, &["-r"], "\r")?,
            Self::Rex { block } => {
                self.run(&["send-key", "-s", block, "-b", block, "enter"], "")?;
            }
        }
        Ok(())
    }

    /// Paste `text` into tmux's `pane` with `options`.
    fn tmux_paste(&self, pane: &str, options: &[&str], text: &str) -> Result<(), String> {
        let buffer = format!("delta-{}", std::process::id());
        self.run(&["load-buffer", "-b", &buffer, "-"], text)?;
        let paste = ["paste-buffer", "-d", "-b", &buffer, "-t", pane];
        self.run(&[&paste, options].concat(), "")?;
        Ok(())
    }

    /// What the terminal's command prints, given `args` and `input`.
    fn run(&self, args: &[&str], input: &str) -> Result<String, String> {
        run(self.command().args(args), input)
    }
}

/// What `command` prints, given `input`, or why it failed.
pub(super) fn run(command: &mut Command, input: &str) -> Result<String, String> {
    let name = command.get_program().to_string_lossy().into_owned();
    let failed = |why: String| format!("{name} failed: {why}");
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| failed(e.to_string()))?;
    // It may exit without reading its input, and says so itself.
    let _ = child
        .stdin
        .take()
        .expect("stdin is piped")
        .write_all(input.as_bytes());
    let ran = child
        .wait_with_output()
        .map_err(|e| failed(e.to_string()))?;
    if !ran.status.success() {
        let said = String::from_utf8_lossy(&ran.stderr);
        // Its last line, as some log warnings first.
        return Err(failed(
            said.trim()
                .lines()
                .next_back()
                .unwrap_or_default()
                .to_owned(),
        ));
    }
    Ok(String::from_utf8_lossy(&ran.stdout).into_owned())
}

/// `text` without control characters but newlines and tabs: an escape sequence in it could end the
/// paste, and what follows would be typed.
fn printable(text: &str) -> String {
    text.trim_end()
        .replace("\r\n", "\n")
        .chars()
        .filter(|c| !c.is_control() || matches!(c, '\n' | '\t'))
        .collect()
}

fn output(command: &mut Command) -> Option<String> {
    let ran = command
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    ran.status
        .success()
        .then(|| String::from_utf8_lossy(&ran.stdout).into_owned())
}

/// The processes that started `pid`, the nearest first.
pub(super) fn ancestors(pid: u32) -> Vec<u32> {
    let parent = |pid: u32| -> Option<u32> {
        let said = output(Command::new("ps").args(["-o", "ppid=", "-p", &pid.to_string()]))?;
        said.trim().parse().ok().filter(|parent| *parent > 1)
    };
    std::iter::successors(parent(pid), |pid| parent(*pid)).collect()
}

/// The variables the process `pid` was started with that say what terminal it is in.
#[cfg(target_os = "linux")]
fn environment(pid: u32) -> Option<Vec<(String, String)>> {
    let read = std::fs::read(format!("/proc/{pid}/environ")).ok()?;
    let read = String::from_utf8_lossy(&read).into_owned();
    Some(variables(read.split('\0')))
}

/// The variables the process `pid` was started with that say what terminal it is in. `ps` prints
/// them after the command, with a space before each, so one whose value has a space is cut there.
#[cfg(not(target_os = "linux"))]
fn environment(pid: u32) -> Option<Vec<(String, String)>> {
    let read = output(Command::new("ps").args(["-Eww", "-o", "command=", "-p", &pid.to_string()]))?;
    Some(variables(read.split_whitespace()))
}

fn variables<'a>(words: impl Iterator<Item = &'a str>) -> Vec<(String, String)> {
    words
        .filter_map(|word| word.split_once('='))
        .filter(|(name, _)| ["TMUX", "TMUX_PANE", "REX_BLOCK"].contains(name))
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pane_is_the_innermost_terminals_that_the_process_is_on() {
        let environment = variables(
            "claude --model x A=B REX_BLOCK=block:1 TMUX=/tmp/tmux-501/default,43,0 TMUX_PANE=%3"
                .split(' '),
        );
        let tmux = Pane::Tmux {
            socket: "/tmp/tmux-501/default".to_owned(),
            pane: "%3".to_owned(),
        };
        let rex = Pane::Rex {
            block: "block:1".to_owned(),
        };
        assert_eq!(Pane::among(&environment, |_| true), Some(tmux.clone()));
        assert_eq!(Pane::among(&environment, |pane| *pane == rex), Some(rex));
        assert_eq!(Pane::among(&environment, |_| false), None);
        assert_eq!(Pane::among(&[], |_| true), None);
    }

    #[test]
    fn what_is_pasted_cant_end_the_paste() {
        assert_eq!(printable("a\r\n\tb\x1b[201~\rrm x\n\n"), "a\n\tb[201~rm x");
    }
}
