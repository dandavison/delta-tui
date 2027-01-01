//! `delta tui sessions`: the sessions of the agents the setting `agent` has, for the built-in
//! pipeline app that chooses the one a message is sent to.

use super::acp::{self, Listed, cut, cut_dir};
use serde_json::json;
use std::{collections::BTreeMap, io::Write, path::Path};

/// The widest the title and directory columns get.
const TITLE: usize = 50;
const DIR: usize = 36;

/// Print a row for each agent listening, then a new session of each of `agents`, by name with its
/// command, then each session they have, as a line of JSON: `session` is its id, or `new`, and `agent` the agent's
/// name; `title`, `dir` and `open`, whether a program has it open, are for other programs. Those in
/// `dir` come first, and then the latest.
///
/// The rows for new sessions are printed at once, as agents take a while to list theirs.
pub(crate) fn print(
    agents: &BTreeMap<String, String>,
    dir: &Path,
    out: &mut dyn Write,
) -> std::io::Result<()> {
    for listener in listeners(dir) {
        let name = listener.agent.as_deref().unwrap_or(super::agents::UNNAMED);
        let recorded = listener.session.as_deref().unwrap_or_default();
        let session = acp::id_recorded(recorded).unwrap_or(recorded);
        let row = json!({
            "display": format!("{name} listening"),
            "id": format!("{name} {session}"),
            "session": session,
            "agent": name,
            "listening": true,
        });
        writeln!(out, "{row}")?;
    }
    for agent in agents.keys() {
        let row = json!({
            "display": format!("New {agent} session"),
            // So that the agent's name alone selects it, and not a session with the name in its
            // title, which the message would then be sent to.
            "match": format!("{agent} new session"),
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
    let (titles, dirs) = (
        width(TITLE, &Listed::short_title),
        width(DIR, &Listed::short_dir),
    );
    let names = agents.keys().map(|name| name.chars().count());
    let names = names.max().unwrap_or(0);
    for (agent, session) in &sessions {
        let title = cut(&session.short_title(), titles);
        let dir = cut_dir(&session.short_dir(), dirs);
        let when = session
            .updated
            .map(|at| chrono_humanize::HumanTime::from(at).to_string());
        let open = if session.open { "open" } else { "" };
        let display = format!(
            "{title:<titles$}  {agent:<names$}  {open:<4}  {dir:<dirs$}  {}",
            when.unwrap_or_default()
        );
        let row = json!({
            "display": display.trim_end(),
            "id": session.id,
            "session": session.id,
            "agent": agent,
            "title": session.short_title(),
            "dir": session.dir,
            "open": session.open,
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

/// The agents listening in the branch of the repository `dir` is in, if it is on one.
fn listeners(dir: &Path) -> Vec<crate::pr::local::Listener> {
    let Ok(repo) = git2::Repository::discover(dir) else {
        return vec![];
    };
    let Ok(branch) = crate::pr::local::current_branch(&repo) else {
        return vec![];
    };
    crate::pr::local::active_listeners(repo.commondir(), &branch, None).unwrap_or_default()
}
