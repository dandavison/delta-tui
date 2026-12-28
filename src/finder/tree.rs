//! The tree presentation of a finder's list of paths, as file explorers show one: the top
//! directory's entries, directories first, each directory unfolded in place, its entries
//! indented under it. A directory's entries are those the list leads to; a directory with none,
//! listed itself, as `ls` lists one, shows its entries on disk, read as it is unfolded. A path
//! typed in the tree ([`TypedPath`]) is shown once gone to, though the list does not list it.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use super::typed_path::TypedPath;

pub(crate) struct Tree {
    /// The directory the paths are from.
    root: PathBuf,
    /// The directories unfolded, as paths ending in `/`.
    unfolded: BTreeSet<String>,
    /// The paths typed and gone to, shown as if listed.
    gone_to: BTreeSet<String>,
    /// The path being typed.
    pub(crate) typed: TypedPath,
    /// The rows shown: the entries of the top directory and of each directory unfolded.
    rows: Vec<Row>,
    cursor: usize,
    /// The first row shown when the tree was last drawn (see [`super::scrolled`]).
    offset: Cell<usize>,
}

pub(crate) struct Row {
    /// The entry's path, ending in `/` for a directory.
    pub(crate) path: String,
    /// How many directories it is in.
    pub(crate) depth: usize,
}

impl Row {
    pub(crate) fn is_dir(&self) -> bool {
        self.path.ends_with('/')
    }

    /// The entry's name, ending in `/` for a directory.
    pub(crate) fn name(&self) -> &str {
        let path = self.path.trim_end_matches('/');
        let start = path.rfind('/').map_or(0, |at| at + 1);
        &self.path[start..]
    }
}

/// A directory's entries: its directories, then its files.
#[derive(Default)]
struct Dir {
    dirs: BTreeMap<String, Dir>,
    files: BTreeSet<String>,
}

impl Dir {
    fn is_empty(&self) -> bool {
        self.dirs.is_empty() && self.files.is_empty()
    }

    /// The entries of `dir` on disk, all but `.git`, as the files app lists them.
    fn read(dir: &Path) -> std::io::Result<Self> {
        let mut read = Self::default();
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let name = entry.file_name().to_string_lossy().into_owned();
            if name == ".git" {
                continue;
            }
            let kind = entry.file_type()?;
            if kind.is_dir() || (kind.is_symlink() && entry.path().is_dir()) {
                read.dirs.insert(name, Self::default());
            } else {
                read.files.insert(name);
            }
        }
        Ok(read)
    }

    /// Show the entry `path` among the entries listed: in the first directory on its way that
    /// does not show it, as if that directory's entry there were listed. A directory whose
    /// entries are read from disk shows it already, as it is on disk.
    fn show(&mut self, path: &str) {
        let mut dir = self;
        for part in path.trim_end_matches('/').split('/') {
            if dir.files.contains(part) {
                return;
            }
            if !dir.dirs.contains_key(part) {
                dir.files.insert(part.to_owned());
                return;
            }
            let sub = dir.dirs.get_mut(part).unwrap();
            if sub.is_empty() {
                return;
            }
            dir = sub;
        }
    }
}

impl Tree {
    /// The tree of `paths`, which are from `root`, unfolded down to `path`, with the cursor on
    /// it, and what could not be read of the directories unfolded.
    pub(crate) fn at<'a>(
        path: &str,
        paths: impl Iterator<Item = &'a str>,
        root: PathBuf,
    ) -> (Self, Vec<String>) {
        let mut unfolded = BTreeSet::new();
        let mut at = 0;
        while let Some(slash) = path[at..].find('/') {
            at += slash + 1;
            unfolded.insert(path[..at].to_owned());
        }
        let mut tree = Self {
            root,
            unfolded,
            gone_to: BTreeSet::new(),
            typed: TypedPath::default(),
            rows: vec![],
            cursor: 0,
            offset: Cell::new(0),
        };
        let unreadable = tree.make_rows(paths, Some(path.to_owned()));
        (tree, unreadable)
    }

    /// Make the rows from `paths`, keeping the cursor on the entry it was on. Returns what could
    /// not be read of the directories unfolded.
    pub(crate) fn refresh<'a>(&mut self, paths: impl Iterator<Item = &'a str>) -> Vec<String> {
        let selected = self.selected_path();
        self.make_rows(paths, selected)
    }

    /// Make the rows from `paths`, with the cursor on `selected` if it is one of them, else on
    /// the row it was on. Returns what could not be read of the directories unfolded.
    fn make_rows<'a>(
        &mut self,
        paths: impl Iterator<Item = &'a str>,
        selected: Option<String>,
    ) -> Vec<String> {
        let mut top = Dir::default();
        for path in paths {
            let mut dir = &mut top;
            // A path ending in `/`, as fd lists a directory, is the directory alone.
            let (dirs, file) = match path.strip_suffix('/') {
                Some(dir) => (dir, None),
                None => match path.rsplit_once('/') {
                    Some((dirs, file)) => (dirs, Some(file)),
                    None => ("", Some(path)),
                },
            };
            // An absolute path's first part is the empty name of `/`, its top directory.
            let mut parts = dirs.split('/');
            let root = path.starts_with('/').then(|| parts.next()).flatten();
            for part in root
                .into_iter()
                .chain(parts.filter(|part| !part.is_empty()))
            {
                dir = dir.dirs.entry(part.to_owned()).or_default();
            }
            if let Some(file) = file {
                dir.files.insert(file.to_owned());
            }
        }
        for path in &self.gone_to {
            top.show(path);
        }
        self.rows.clear();
        let mut unreadable = vec![];
        self.push_rows(&top, "", 0, true, &mut unreadable);
        if let Some(at) =
            selected.and_then(|selected| self.rows.iter().position(|row| row.path == selected))
        {
            self.cursor = at;
        }
        self.cursor = self.cursor.min(self.rows.len().saturating_sub(1));
        unreadable
    }

    /// Push the rows of `dir`'s entries, whose paths start with `prefix`. A listed file that is
    /// a directory on disk, as `ls` lists one, is that directory; an unfolded directory with no
    /// entries listed shows its entries on disk.
    fn push_rows(
        &mut self,
        dir: &Dir,
        prefix: &str,
        depth: usize,
        listed: bool,
        unreadable: &mut Vec<String>,
    ) {
        let mut dirs: BTreeMap<&str, Option<&Dir>> = dir
            .dirs
            .iter()
            .map(|(name, sub)| (name.as_str(), Some(sub)))
            .collect();
        let mut files = vec![];
        for name in &dir.files {
            if dir.dirs.contains_key(name) {
                continue;
            }
            if listed && self.root.join(format!("{prefix}{name}")).is_dir() {
                dirs.insert(name, None);
            } else {
                files.push(name);
            }
        }
        for (name, sub) in dirs {
            let path = format!("{prefix}{name}/");
            let unfolded = self.unfolded.contains(&path);
            self.rows.push(Row {
                path: path.clone(),
                depth,
            });
            if !unfolded {
                continue;
            }
            match sub.filter(|sub| !sub.is_empty()) {
                Some(sub) => self.push_rows(sub, &path, depth + 1, listed, unreadable),
                None => match Dir::read(&self.root.join(&path)) {
                    Ok(read) => self.push_rows(&read, &path, depth + 1, false, unreadable),
                    Err(error) => unreadable.push(format!("Couldn't read {path}: {error}")),
                },
            }
        }
        for name in files {
            self.rows.push(Row {
                path: format!("{prefix}{name}"),
                depth,
            });
        }
    }

    pub(crate) fn rows(&self) -> &[Row] {
        &self.rows
    }

    pub(crate) fn cursor(&self) -> usize {
        self.cursor
    }

    pub(crate) fn selected(&self) -> Option<&Row> {
        self.rows.get(self.cursor)
    }

    /// The path of the selected entry, ending in `/` for a directory.
    pub(crate) fn selected_path(&self) -> Option<String> {
        self.selected().map(|row| row.path.clone())
    }

    /// Show `path`, a path of the tree's, ending in `/` for a directory, though the list may not
    /// list it, and the directories above it unfolded, and, with `unfold`, a directory itself;
    /// with the cursor on it. Returns what could not be read of the directories unfolded.
    pub(crate) fn go_to<'a>(
        &mut self,
        path: &str,
        unfold: bool,
        paths: impl Iterator<Item = &'a str>,
    ) -> Vec<String> {
        let mut at = 0;
        while let Some(slash) = path[at..].find('/') {
            at += slash + 1;
            if at < path.len() || unfold {
                self.unfolded.insert(path[..at].to_owned());
            }
        }
        self.gone_to.insert(path.to_owned());
        self.make_rows(paths, Some(path.to_owned()))
    }

    /// Whether the selected entry is a directory unfolded.
    fn selected_is_unfolded(&self) -> bool {
        self.selected()
            .is_some_and(|row| self.unfolded.contains(&row.path))
    }

    /// Move the cursor down, stopping at the last row.
    pub(crate) fn next(&mut self) {
        self.down(1);
    }

    /// Move the cursor up, stopping at the first row.
    pub(crate) fn previous(&mut self) {
        self.up(1);
    }

    /// Move the cursor `n` rows down, stopping at the last.
    pub(crate) fn down(&mut self, n: usize) {
        self.move_to((self.cursor + n).min(self.rows.len().saturating_sub(1)));
    }

    /// Move the cursor `n` rows up, stopping at the first.
    pub(crate) fn up(&mut self, n: usize) {
        self.move_to(self.cursor.saturating_sub(n));
    }

    fn move_to(&mut self, cursor: usize) {
        if !self.rows.is_empty() {
            self.cursor = cursor;
        }
    }

    /// The first row of `rows` shown, scrolled as little as keeps the cursor in view.
    pub(crate) fn first_shown(&self, rows: usize) -> usize {
        let first = super::scrolled(self.offset.get(), self.cursor, self.rows.len(), rows);
        self.offset.set(first);
        first
    }

    /// The first row shown when the tree was last drawn.
    #[cfg(test)]
    pub(crate) fn shown_from(&self) -> usize {
        self.offset.get()
    }

    /// right on a directory: unfold it, or if it is unfolded go to its first entry. Returns
    /// whether the rows are to be made again.
    pub(crate) fn go_in(&mut self) -> bool {
        let Some(row) = self.selected().filter(|row| row.is_dir()) else {
            return false;
        };
        if self.selected_is_unfolded() {
            let depth = row.depth;
            if self
                .rows
                .get(self.cursor + 1)
                .is_some_and(|next| next.depth > depth)
            {
                self.move_to(self.cursor + 1);
            }
            return false;
        }
        self.unfolded.insert(row.path.clone());
        true
    }

    /// left: fold the selected directory if it is unfolded, or else go to the directory it is
    /// in. Returns whether the rows are to be made again.
    pub(crate) fn go_out(&mut self) -> bool {
        if self.selected_is_unfolded() {
            let path = self.selected_path().unwrap();
            self.unfolded.remove(&path);
            return true;
        }
        let Some(depth) = self.selected().map(|row| row.depth).filter(|&d| d > 0) else {
            return false;
        };
        if let Some(parent) = (0..self.cursor).rev().find(|&n| self.rows[n].depth < depth) {
            self.move_to(parent);
        }
        false
    }

    /// enter on a directory: unfold it, or fold it if it is unfolded.
    pub(crate) fn toggle(&mut self) {
        if let Some(path) = self.selected_path().filter(|path| path.ends_with('/'))
            && !self.unfolded.remove(&path)
        {
            self.unfolded.insert(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A directory listed among the paths, as fd lists one, ending in `/`, is that directory,
    /// shown once, not also a file.
    #[test]
    fn a_directory_listed_among_the_paths_is_shown_once() {
        let paths = ["bench/", "bench/bench-history"];
        let (tree, _) = Tree::at("bench/bench-history", paths.into_iter(), PathBuf::new());
        let rows: Vec<&str> = tree.rows().iter().map(|row| row.path.as_str()).collect();
        assert_eq!(rows, ["bench/", "bench/bench-history"]);
    }

    /// An absolute path is under `/`, the top directory, and keeps its leading `/`.
    #[test]
    fn an_absolute_path_is_under_the_root_directory() {
        let paths = ["/a/x", "/y", "z"];
        let (tree, _) = Tree::at("/a/x", paths.into_iter(), PathBuf::new());
        let rows: Vec<&str> = tree.rows().iter().map(|row| row.path.as_str()).collect();
        assert_eq!(rows, ["/", "/a/", "/a/x", "/y", "z"]);
        assert_eq!(tree.selected_path().as_deref(), Some("/a/x"));
        assert_eq!(tree.rows()[0].name(), "/");
    }
}
