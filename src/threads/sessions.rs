//! `delta tui sessions`: the sessions of the agents the setting `agent` has, for the built-in
//! pipeline app that chooses the one a message is sent to.

use super::acp::{self, Listed};
use serde_json::json;
use std::{collections::BTreeMap, io::Write, path::Path};

/// The widest the title and directory columns get.
const TITLE: usize = 50;
const DIR: usize = 36;

/// Print a row for a new session of each of `agents`, by name with its command, then for each
/// session they have, as a line of JSON: `session` is its id, or `new`, and `agent` the agent's
/// name. Those in `dir` come first, and then the latest.
///
/// The rows for new sessions are printed at once, as agents take a while to list theirs.
pub(crate) fn print(
    agents: &BTreeMap<String, String>,
    dir: &Path,
    out: &mut dyn Write,
) -> std::io::Result<()> {
    for agent in agents.keys() {
        let row = json!({
            "display": format!("New {agent} session"),
            "id": format!("new {agent}"),
            "session": "new",
            "agent": agent,
        });
        writeln!(out, "{row}")?;
    }
    out.flush()?;
    let mut sessions: Vec<(&str, Listed)> = vec![];
    let mut failed = vec![];
    std::thread::scope(|scope| {
        let asked: Vec<_> = agents
            .iter()
            .map(|(agent, command)| (agent, scope.spawn(|| acp::sessions(command, dir))))
            .collect();
        for (agent, listing) in asked {
            match listing.join().expect("listing sessions doesn't panic") {
                Ok(listed) => sessions.extend(listed.into_iter().map(|s| (&**agent, s))),
                Err(why) => failed.push((agent, why)),
            }
        }
    });
    let root = dir.canonicalize().unwrap_or_else(|_| dir.to_owned());
    let is_here = |session: &Listed| {
        let dir = Path::new(&session.dir);
        // One since removed is as the agent has it.
        dir.canonicalize()
            .unwrap_or_else(|_| dir.to_owned())
            .starts_with(&root)
    };
    sessions.sort_by_key(|(_, session)| {
        (
            !is_here(session),
            std::cmp::Reverse(session.updated.map(|at| at.timestamp())),
        )
    });
    let width = |most: usize, of: &dyn Fn(&Listed) -> String| {
        let widths = sessions.iter().map(|(_, s)| of(s).chars().count());
        widths.max().unwrap_or(0).min(most)
    };
    let (titles, dirs) = (width(TITLE, &title), width(DIR, &short_dir));
    let names = agents.keys().map(|name| name.chars().count());
    let names = names.max().unwrap_or(0);
    for (agent, session) in &sessions {
        let title = cut(&title(session), titles);
        let dir = cut(&short_dir(session), dirs);
        let when = session
            .updated
            .map(|at| chrono_humanize::HumanTime::from(at).to_string());
        let open = if session.open { "  open" } else { "" };
        let display = format!(
            "{title:<titles$}  {agent:<names$}  {dir:<dirs$}  {:<15}{open}",
            when.unwrap_or_default()
        );
        let row = json!({
            "display": display.trim_end(),
            "id": session.id,
            "session": session.id,
            "agent": agent,
        });
        writeln!(out, "{row}")?;
    }
    for (agent, why) in failed {
        // With no `session`, it can't be chosen.
        let row = json!({"display": format!("Couldn't list {agent}'s sessions: {why}")});
        writeln!(out, "{row}")?;
    }
    out.flush()
}

/// A session's title in a line, or the start of its id if it has none.
fn title(session: &Listed) -> String {
    let title: Vec<&str> = session.title.split_whitespace().collect();
    match title[..] {
        [] => session.id.chars().take(8).collect(),
        _ => title.join(" "),
    }
}

/// The directory a session was started in, from the home directory.
fn short_dir(session: &Listed) -> String {
    let home = etcetera::home_dir().unwrap_or_default();
    match Path::new(&session.dir).strip_prefix(home) {
        Ok(rest) => format!("~/{}", rest.display()),
        Err(_) => session.dir.clone(),
    }
}

fn cut(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        return text.to_owned();
    }
    let start: String = text.chars().take(width.saturating_sub(1)).collect();
    format!("{start}…")
}
