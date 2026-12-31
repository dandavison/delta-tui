//! What the sessions agents write from are called, and the directories they were started in, to show
//! with the agents. Agents are asked for them, in the background, as only they know: a session's
//! title changes, so none is stored.

use super::acp::{self, Listed};
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap, HashSet},
    path::Path,
    sync::mpsc::{Receiver, TryRecvError, channel},
};

#[derive(Default)]
struct Names {
    known: HashMap<String, Listed>,
    /// The sessions shown whose names are not known, by id, with their agents' names.
    wanted: BTreeMap<String, String>,
    /// Those asked for, whether or not an agent had them.
    asked: HashSet<String>,
    /// Those being asked for.
    asking: Option<Receiver<Vec<Listed>>>,
}

thread_local! {
    static NAMES: RefCell<Names> = RefCell::default();
}

/// The widest a title and a directory are shown.
const TITLE: usize = 80;
const DIR: usize = 36;

/// What is known of a session, to show.
pub(crate) struct Name {
    /// In quotes.
    pub title: String,
    /// The directory it was started in.
    pub dir: String,
    /// Whether another program had it open when it was asked for.
    pub open: bool,
}

/// The session `recorded` in a comment or a listener of `agent`'s, if known. If not, it is asked for
/// at the next [`update`].
pub(crate) fn name(agent: &str, recorded: Option<&str>) -> Option<Name> {
    let id = acp::id_recorded(recorded?)?;
    NAMES.with_borrow_mut(|names| {
        if !names.asked.contains(id) {
            names.wanted.insert(id.to_owned(), agent.to_owned());
        }
        names.known.get(id).map(|session| {
            let title = acp::cut(&session.short_title(), TITLE);
            Name {
                title: format!("'{title}'"),
                dir: short_dir(Path::new(&session.dir)),
                open: session.open,
            }
        })
    })
}

/// `dir` as it is shown with a session.
pub(crate) fn short_dir(dir: &Path) -> String {
    acp::cut_dir(&acp::from_home(dir), DIR)
}

/// Take the names that have arrived, returning whether any have, and ask for those wanted: the
/// agent of each session first, of `agents`, by name with their commands, and then the others, as
/// one that listens gives itself a name. They are run in `dir`.
pub(crate) fn update(agents: &BTreeMap<String, String>, dir: &Path) -> bool {
    NAMES.with_borrow_mut(|names| {
        let mut arrived = false;
        if let Some(asking) = &names.asking {
            match asking.try_recv() {
                Ok(sessions) => {
                    for session in sessions {
                        let new = names.known.get(&session.id) != Some(&session);
                        arrived |= new;
                        names.known.insert(session.id.clone(), session);
                    }
                    names.asking = None;
                }
                Err(TryRecvError::Empty) => return false,
                Err(TryRecvError::Disconnected) => names.asking = None,
            }
        }
        if !names.wanted.is_empty() {
            let wanted = std::mem::take(&mut names.wanted);
            names.asked.extend(wanted.keys().cloned());
            let (found, asking) = channel();
            names.asking = Some(asking);
            let (agents, dir) = (agents.clone(), dir.to_owned());
            std::thread::spawn(move || {
                let _ = found.send(find(wanted, agents, &dir));
            });
        }
        arrived
    })
}

/// Ask again for the name of the session `recorded`, or of all of them, when next shown: what is
/// known of it is shown until then.
pub(crate) fn ask_again(recorded: Option<&str>) {
    NAMES.with_borrow_mut(|names| match recorded {
        Some(recorded) => {
            if let Some(id) = acp::id_recorded(recorded) {
                names.asked.remove(id);
            }
        }
        None => names.asked.clear(),
    });
}

/// The sessions of `wanted` that `agents` have.
fn find(
    mut wanted: BTreeMap<String, String>,
    agents: BTreeMap<String, String>,
    dir: &Path,
) -> Vec<Listed> {
    let mut found = vec![];
    let is_theirs = |agent: &String| wanted.values().any(|name| name == agent);
    let (first, then): (Vec<_>, Vec<_>) = agents.iter().partition(|(name, _)| is_theirs(name));
    for (name, command) in first.into_iter().chain(then) {
        if wanted.is_empty() {
            break;
        }
        match acp::sessions(command, dir) {
            Ok(sessions) => found.extend(
                sessions
                    .into_iter()
                    .filter(|session| wanted.remove(&session.id).is_some()),
            ),
            Err(why) => log::info!("Couldn't list {name}'s sessions: {why}"),
        }
    }
    found
}
