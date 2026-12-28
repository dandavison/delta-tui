//! A path typed in the finder's tree: relative to the tree's root, completed from disk by tab, and
//! gone to or created by enter.

use std::path::Path;

use crossterm::event::KeyEvent;

use crate::text_input::TextInput;

#[derive(Default)]
pub(crate) struct TypedPath {
    pub(crate) input: TextInput,
    /// The entries tab goes through, while what is typed is the one it went to.
    cycle: Option<Cycle>,
}

/// The entries of a directory that what was typed starts, which tab goes round.
struct Cycle {
    /// What is typed before the entry's name.
    before: String,
    /// The entries' names, a directory's ending in `/`.
    entries: Vec<String>,
    at: usize,
}

impl Cycle {
    fn typed(&self) -> String {
        format!("{}{}", self.before, self.entries[self.at])
    }
}

impl TypedPath {
    pub(crate) fn is_empty(&self) -> bool {
        self.input.value.is_empty()
    }

    /// Edit what is typed as `key` says, with readline's keys.
    pub(crate) fn key(&mut self, key: KeyEvent) {
        self.input.handle_key_event(key);
    }

    pub(crate) fn paste(&mut self, text: &str) {
        self.input.insert_str(text);
    }

    pub(crate) fn clear(&mut self) {
        self.set(String::new());
    }

    fn set(&mut self, text: String) {
        self.input.value = text;
        self.input.move_to(usize::MAX);
    }

    /// tab, or with `back` shift+tab: complete what is typed, relative to `root`, from the entries
    /// on disk it starts: to the one entry, or to what they have in common; else go to the next of
    /// them, or with `back` the one before, going round. A directory ends in `/`.
    pub(crate) fn complete(&mut self, root: &Path, back: bool) {
        if let Some(cycle) = &mut self.cycle
            && cycle.typed() == self.input.value
        {
            let count = cycle.entries.len();
            cycle.at = match back {
                false => (cycle.at + 1) % count,
                true => (cycle.at + count - 1) % count,
            };
            let typed = cycle.typed();
            self.set(typed);
            return;
        }
        self.cycle = None;
        let typed = self.input.value.clone();
        let (before, name) = match typed.rfind('/') {
            Some(slash) => typed.split_at(slash + 1),
            None => ("", typed.as_str()),
        };
        let entries = entries(&root.join(before), name);
        let common = common_prefix(&entries);
        match &entries[..] {
            [] => {}
            [entry] => self.set(format!("{before}{entry}")),
            _ if common.len() > name.len() => self.set(format!("{before}{common}")),
            _ => {
                let cycle = Cycle {
                    before: before.to_owned(),
                    at: if back { entries.len() - 1 } else { 0 },
                    entries,
                };
                self.set(cycle.typed());
                self.cycle = Some(cycle);
            }
        }
    }

    /// The path typed, with `.` and `..` taken out, ending in `/` if what is typed does; or why
    /// it can't be gone to.
    pub(crate) fn path(&self) -> Result<String, String> {
        let typed = &self.input.value;
        let absolute = typed.starts_with('/');
        let mut parts: Vec<&str> = vec![];
        for part in typed.split('/') {
            match part {
                "" | "." => {}
                ".." if parts.pop().is_some() => {}
                ".." if absolute => {}
                ".." => return Err(format!("Couldn't go to {typed}: it is outside the tree")),
                part => parts.push(part),
            }
        }
        let mut path = match absolute {
            true => format!("/{}", parts.join("/")),
            false => parts.join("/"),
        };
        if path.is_empty() {
            return Err(format!("Couldn't go to {typed}: it is the tree's top"));
        }
        if typed.ends_with('/') && !path.ends_with('/') {
            path.push('/');
        }
        Ok(path)
    }
}

/// The names of the entries of `dir` that start with `name`, sorted, a directory's ending in
/// `/`: hidden ones only if `name` starts with `.`, as shells complete them, and never `.git`.
fn entries(dir: &Path, name: &str) -> Vec<String> {
    let Ok(read) = std::fs::read_dir(dir) else {
        return vec![];
    };
    let mut entries: Vec<String> = read
        .flatten()
        .filter_map(|entry| {
            let entry_name = entry.file_name().to_string_lossy().into_owned();
            let shown = entry_name != ".git"
                && entry_name.starts_with(name)
                && (name.starts_with('.') || !entry_name.starts_with('.'));
            shown.then(|| match entry.path().is_dir() {
                true => format!("{entry_name}/"),
                false => entry_name,
            })
        })
        .collect();
    entries.sort();
    entries
}

/// What every one of `names` starts with.
fn common_prefix(names: &[String]) -> String {
    let Some((first, rest)) = names.split_first() else {
        return String::new();
    };
    let mut common = first.as_str();
    for name in rest {
        let end = common
            .char_indices()
            .zip(name.chars())
            .find(|((_, a), b)| a != b)
            .map_or(common.len().min(name.len()), |((at, _), _)| at);
        common = &common[..end];
    }
    common.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(text: &str) -> TypedPath {
        let mut path = TypedPath::default();
        path.set(text.to_owned());
        path
    }

    #[test]
    fn a_path_typed_has_its_dots_taken_out() {
        assert_eq!(typed("a/b/x.txt").path().unwrap(), "a/b/x.txt");
        assert_eq!(typed("a/b/../x.txt").path().unwrap(), "a/x.txt");
        assert_eq!(typed("./a/./c//d/").path().unwrap(), "a/c/d/");
        assert_eq!(typed("/tmp/x").path().unwrap(), "/tmp/x");
        assert_eq!(typed("/../a/x").path().unwrap(), "/a/x");
        assert!(typed("a/../../x").path().is_err());
        assert!(typed("..").path().is_err());
        assert!(typed("a/..").path().is_err());
    }

    #[test]
    fn what_names_have_in_common_is_cut_at_a_char() {
        let names = ["åbc".to_owned(), "åbd".to_owned()];
        assert_eq!(common_prefix(&names), "åb");
        let names = ["ab".to_owned(), "abc".to_owned()];
        assert_eq!(common_prefix(&names), "ab");
    }
}
