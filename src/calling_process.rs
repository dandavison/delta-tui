//! The git command whose output gitu is paging.
//!
//! Set as git's pager, gitu is handed a patch and told nothing about the
//! question it answers — not the subcommand, not the revs, not the options. The
//! command is in the process tree, though: git spawns its pager as a child, and
//! a shell pipeline puts the two side by side. Finding it there is what lets
//! gitu ask git the same question again — for more of the file around each
//! change — and know what the patch is a diff *of*, which is what decides
//! whether staging part of it means anything.

use crate::Res;
use crate::error::Error;
use crate::git::diff::DiffType;
use crate::git::{BlameCommand, DEFAULT_PREFIXES};
use std::iter;
use std::process::Command;
use sysinfo::{Pid, Process, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};

/// The subcommands whose output gitu structures.
const SUBCOMMANDS: [&str; 3] = ["diff", "show", "log"];

/// How many aliases deep to look for the command an alias stands for. git
/// itself stops only at a loop.
const ALIAS_DEPTH: usize = 16;

/// How far above gitu to look for the git process: git may spawn its pager
/// through a shell, and that shell through another.
const ANCESTORS: usize = 3;

/// The diffstat a command asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stat {
    No,
    /// git's own and no patch, as `git log --stat` asks for: shown as git
    /// prints it. With no patch there is no context to ask for.
    Git,
    /// A diffstat and the patch, as `git log -p --stat` asks for: gitu counts
    /// it from the patch, and heads each file with its stat row.
    WithPatch,
    /// `git diff --stat`: gitu asks for the patch, counts the stat from it,
    /// and starts each file folded to its stat row.
    Folded,
}

impl Stat {
    /// Whether gitu counts it from the patch.
    pub(crate) fn is_counted(self) -> bool {
        matches!(self, Self::WithPatch | Self::Folded)
    }
}

/// Whether `arg` is git's `--stat` option.
fn is_stat_option(arg: &str) -> bool {
    arg == "--stat" || arg.starts_with("--stat=")
}

/// A git invocation gitu can put again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GitCommand {
    argv: Vec<String>,
    /// Where the subcommand sits in `argv`. What precedes it is git's own
    /// (`-c k=v`, `--git-dir=…`) and has to stay in front of it.
    subcommand: usize,
    /// Where git ran it, relative to the repository's root, as git's
    /// `GIT_PREFIX` says: empty at the root, else ending in `/`. Its paths are
    /// relative to there.
    prefix: String,
}

impl GitCommand {
    /// The invocation `argv` is, if it is one whose output gitu structures.
    pub(crate) fn of(argv: Vec<String>) -> Option<Self> {
        let subcommand = subcommand_at(&argv)?;
        SUBCOMMANDS
            .contains(&argv[subcommand].as_str())
            .then_some(Self {
                argv,
                subcommand,
                prefix: String::new(),
            })
    }

    /// Replace the argument `from`, after the subcommand, with `to`, returning whether there was
    /// one.
    pub(crate) fn replace_arg(&mut self, from: &str, to: &str) -> bool {
        match self.argv[self.subcommand + 1..]
            .iter_mut()
            .find(|arg| *arg == from)
        {
            Some(arg) => {
                *arg = to.to_owned();
                true
            }
            None => false,
        }
    }

    /// The same command run in `prefix` (see [`Self::prefix`]).
    pub(crate) fn run_in(self, prefix: String) -> Self {
        Self { prefix, ..self }
    }

    pub(crate) fn prefix(&self) -> &str {
        &self.prefix
    }

    /// What the patch is a diff of, which is what decides whether staging or
    /// unstaging part of it means anything (see [`DiffType`]). Only a `git diff`
    /// of the working tree or of the index is either of those; naming a rev
    /// makes it a comparison of two trees, as `git show` and `git log -p`
    /// always are.
    pub(crate) fn diff_type(&self) -> DiffType {
        if self.subcommand() != "diff" {
            return DiffType::TreeToTree;
        }

        let args: Vec<&str> = self.arguments().take_while(|arg| *arg != "--").collect();
        if args.contains(&"--cached") || args.contains(&"--staged") {
            DiffType::IndexToTree
        } else if args.iter().any(|arg| !arg.starts_with('-')) {
            // The value of a separated option (`-U 8`) reads as a rev here, so
            // such a diff is taken for a comparison of two trees. Nothing reads
            // the other way round, so the mistake only ever narrows the ops.
            DiffType::TreeToTree
        } else {
            DiffType::WorkdirToIndex
        }
    }

    /// Whether this command diffs local uncommitted changes (working tree or staged index, e.g.
    /// `git diff`, `git diff HEAD`, `git diff --cached`), so workspace threads apply to it.
    pub(crate) fn is_workdir_diff(&self, repo: &git2::Repository) -> bool {
        if self.subcommand() != "diff" {
            return false;
        }
        let args: Vec<&str> = self.arguments().take_while(|arg| *arg != "--").collect();
        if args.contains(&"--no-index") {
            return false;
        }
        let mut revs = 0usize;
        for arg in args.into_iter().filter(|arg| !arg.starts_with('-')) {
            if arg.contains("..") {
                return false;
            }
            if repo.revparse_single(arg).is_ok() {
                revs += 1;
                if revs > 1 {
                    return false;
                }
            }
        }
        true
    }

    /// Whether this command is a commit view (`git log` or `git show`), where commit-level
    /// workspace threads apply.
    pub(crate) fn is_commit_view(&self) -> bool {
        matches!(self.subcommand(), "log" | "show")
    }

    /// Whether this command is `git log`, where unattached commit threads are shown at the top.
    pub(crate) fn is_log(&self) -> bool {
        self.subcommand() == "log"
    }

    /// For `git show [flags] [rev]`, the resolved 40-char commit OID of the target revision
    /// (defaulting to `HEAD`). Used when a custom `--pretty`/`--format` omits `commit <oid>`.
    pub(crate) fn show_commit(&self, repo: &git2::Repository) -> Option<String> {
        if self.subcommand() != "show" {
            return None;
        }
        let mut rev = None;
        let mut skip_next = false;
        for arg in self.arguments() {
            if skip_next {
                skip_next = false;
                continue;
            }
            if arg == "--" {
                break;
            }
            if arg.starts_with('-') {
                if matches!(
                    arg,
                    "-U" | "--unified" | "--format" | "--pretty" | "-C" | "-M" | "-S" | "-G"
                ) {
                    skip_next = true;
                }
                continue;
            }
            rev = Some(arg);
            break;
        }
        let rev = rev.unwrap_or("HEAD");
        repo.revparse_single(rev)
            .and_then(|obj| obj.peel_to_commit())
            .ok()
            .map(|c| c.id().to_string())
    }

    /// The diffstat the command asks for. git takes `-U` as asking for the
    /// patch too; here it is the context of the patches a stat's files unfold
    /// to, which is how gitu writes the context it is asked for into the
    /// command.
    pub(crate) fn stat(&self) -> Stat {
        let args: Vec<&str> = self.arguments().take_while(|arg| *arg != "--").collect();
        let stat = args
            .iter()
            .any(|arg| is_stat_option(arg) || *arg == "--patch-with-stat");
        let patch = args
            .iter()
            .any(|arg| matches!(*arg, "-p" | "-u" | "--patch" | "--patch-with-stat"));
        match (stat, patch) {
            (false, _) => Stat::No,
            (true, true) => Stat::WithPatch,
            (true, false) if self.subcommand() == "diff" => Stat::Folded,
            (true, false) => Stat::Git,
        }
    }

    /// The same command asking for the patch alone in place of any diffstat,
    /// which gitu counts from the patch itself rather than have git work it
    /// out before writing anything else.
    pub(crate) fn as_patch(&self) -> Self {
        let end = self
            .argv
            .iter()
            .position(|arg| arg == "--")
            .unwrap_or(self.argv.len());
        let argv = self
            .argv
            .iter()
            .enumerate()
            .filter(|&(i, arg)| i >= end || !(is_stat_option(arg) || arg == "--patch-with-stat"))
            .map(|(_, arg)| arg.clone());
        let mut argv: Vec<String> = argv.collect();
        argv.insert(self.subcommand + 1, "--patch".to_owned());
        Self {
            argv,
            subcommand: self.subcommand,
            prefix: self.prefix.clone(),
        }
    }

    /// The command again, asking for `context` around each change (`-U8`,
    /// `-W`) in place of whatever it originally asked for. `None` puts the
    /// question exactly as git put it.
    pub(crate) fn command(&self, context: Option<&str>) -> Command {
        let words = self.words(context);
        let mut command = Command::new(words[0]);
        // Tell git its output is going to a pager so `auto` settings such as
        // `log.decorate=auto` and `log.date=auto:...` behave as they would
        // under a normal pager while still respecting explicit overrides.
        command.env("GIT_PAGER_IN_USE", "true");
        // git colours what it writes to a pager, and colours a format asks for
        // (`%C(blue)`) are the user's: they reach the renderer as they would
        // in a terminal, and gitu strips them before parsing what comes back.
        command.args(["-c", "color.ui=always"]);
        command.args(&words[1..self.subcommand]);
        // After the user's own `-c`, so that gitu's win.
        command.args(DEFAULT_PREFIXES);
        command.arg(words[self.subcommand]);
        let arguments = &words[self.subcommand + 1..];
        // An external differ must not stand in for the patch gitu parses. Of the other
        // subcommands, only `reflog` with log's options (not one of its own subcommands) can
        // write a patch, and only those that take log's options accept the flag.
        if SUBCOMMANDS.contains(&words[self.subcommand])
            || (words[self.subcommand] == "reflog"
                && arguments.first().is_none_or(|arg| arg.starts_with('-')))
        {
            command.arg("--no-ext-diff");
        }
        if SUBCOMMANDS.contains(&words[self.subcommand]) {
            command.args(["--src-prefix=a/", "--dst-prefix=b/"]);
            command.args(without_prefixes(arguments.iter().copied()));
        } else {
            command.args(arguments);
        }
        command
    }

    /// The command as gitu is putting it, for the user to edit. The flags gitu
    /// forces are left out: they are not the question, and not the user's to
    /// change.
    pub(crate) fn line(&self, context: Option<&str>) -> String {
        let words = self.words(context);
        iter::once("git")
            .chain(words[1..].iter().copied())
            .map(quoted)
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// The command an edit of [`Self::line`] asks for. git's program and its own
    /// options are fixed — gitu's ops act on the repository gitu opened, and an
    /// edit pointing git elsewhere would make the view and the ops disagree.
    /// gitu runs the command again on every refresh, so the rest must pass the
    /// check a pipeline app's line passes to run on every edit ([`crate::command_models`]):
    /// a subcommand delta tui has a model of, every option known, and none that
    /// writes a file or runs a program. git's own options are not checked: they
    /// are those of the command the user ran.
    pub(crate) fn edited(&self, line: &str) -> Res<Self> {
        let words = shell_words::split(line).map_err(|_| Error::EditedCommandQuotes)?;
        let own = &self.argv[1..self.subcommand];

        let [program, rest @ ..] = words.as_slice() else {
            return Err(Error::EditedCommandFixed);
        };
        if program != "git" || !rest.starts_with(own) {
            return Err(Error::EditedCommandFixed);
        }
        let asked = &rest[own.len()..];
        // An option here would be one more of git's own.
        if asked.first().is_none_or(|word| word.starts_with('-')) {
            return Err(Error::EditedCommandFixed);
        }
        let checked: Vec<String> = iter::once("git".to_owned())
            .chain(asked.iter().cloned())
            .collect();
        crate::command_models::check_as_given(&checked)
            .map_err(|why| Error::EditedCommandWontRun(why.message()))?;

        Ok(Self {
            argv: iter::once(self.argv[0].clone())
                .chain(rest.iter().cloned())
                .collect(),
            subcommand: self.subcommand,
            prefix: self.prefix.clone(),
        })
    }

    /// The paths the command limits itself to, as the user writes them (see
    /// [`pattern_of`]). What follows `--` is pathspecs; a command that names
    /// none limits nothing.
    pub(crate) fn file_patterns(&self) -> Vec<String> {
        self.pathspecs()
            .map(|pathspec| pattern_of(pathspec, &self.prefix))
            .collect()
    }

    /// The same command asking for these paths in place of whatever it asked
    /// for before.
    pub(crate) fn asking_for(&self, patterns: &[String]) -> Self {
        let mut argv: Vec<String> = self.argv[..=self.subcommand].to_vec();
        argv.extend(
            self.arguments()
                .take_while(|arg| *arg != "--")
                .map(str::to_owned),
        );
        if !patterns.is_empty() {
            argv.push("--".to_owned());
            argv.extend(patterns.iter().map(|pattern| pathspec_of(pattern)));
        }

        Self {
            argv,
            subcommand: self.subcommand,
            prefix: self.prefix.clone(),
        }
    }

    /// The command asking for the names of the files it covers, each followed by a NUL, whatever
    /// paths it limits itself to. A log names a file once for each commit that changes it.
    pub(crate) fn listing_files(&self) -> Command {
        let all = self.asking_for(&[]);
        let mut command = Command::new(&all.argv[0]);
        command.args(&all.argv[1..=all.subcommand]);
        command.arg("--no-ext-diff");
        command.args(["--name-only", "--format=", "-z"]);
        command.args(without_format(all.arguments()));
        command
    }

    fn pathspecs(&self) -> impl Iterator<Item = &str> {
        self.arguments().skip_while(|arg| *arg != "--").skip(1)
    }

    /// git's own options and the subcommand, then what is asked of it with
    /// `context` in place of whatever it said.
    fn words<'a>(&'a self, context: Option<&'a str>) -> Vec<&'a str> {
        let mut words: Vec<&str> = self.argv[..=self.subcommand]
            .iter()
            .map(String::as_str)
            .collect();
        words.extend(context);
        match context {
            Some(_) => words.extend(without_context(self.arguments())),
            None => words.extend(self.arguments()),
        }
        words
    }

    /// The context the command itself asks for, as gitu writes one (`-U8`, or `-W` for the whole
    /// function): the last it says, as git reads it.
    pub(crate) fn context(&self) -> Option<String> {
        let mut context = None;
        for arg in self.arguments().take_while(|arg| *arg != "--") {
            if let Some(lines) = arg
                .strip_prefix("--unified=")
                .or_else(|| arg.strip_prefix("-U").filter(|lines| !lines.is_empty()))
            {
                context = Some(format!("-U{lines}"));
            } else {
                match arg {
                    "-W" | "--function-context" => context = Some("-W".to_owned()),
                    "--no-function-context" if context.as_deref() == Some("-W") => context = None,
                    _ => {}
                }
            }
        }
        context
    }

    /// The git subcommand, such as `log`.
    pub(crate) fn subcommand(&self) -> &str {
        &self.argv[self.subcommand]
    }

    /// What was asked of the subcommand.
    fn arguments(&self) -> impl Iterator<Item = &str> + Clone {
        self.argv[self.subcommand + 1..].iter().map(String::as_str)
    }
}

/// The pathspec a file pattern asks for. The language is git's own, less the
/// magic: a bare pattern limits the diff to what it matches, `!` excludes what
/// it matches, and a pattern that is already a pathspec is passed on as it is.
/// The wildcards are git's, so `*_test.go` matches at any depth and a directory
/// matches its subtree.
///
/// `:(top)` is not decoration: a pathspec is relative to git's working
/// directory and gitu asks from the root of the repository, where the paths a
/// diff names are also rooted.
fn pathspec_of(pattern: &str) -> String {
    match pattern {
        _ if pattern.starts_with(':') => pattern.to_owned(),
        _ if let Some(glob) = pattern.strip_prefix('!') => format!(":(top,exclude){glob}"),
        _ => format!(":(top){pattern}"),
    }
}

/// The pattern a pathspec came from, so that a command's paths can be offered
/// back for editing. A pathspec of git's own is relative to `prefix`, where git
/// ran, and a pattern to the root, where the diff's paths are; one with magic
/// gitu does not write is shown as it is.
fn pattern_of(pathspec: &str, prefix: &str) -> String {
    if let Some(glob) = pathspec.strip_prefix(":(top,exclude)") {
        return format!("!{glob}");
    }
    if let Some(glob) = pathspec.strip_prefix(":(top)") {
        return glob.to_owned();
    }
    if pathspec.starts_with(':') {
        return pathspec.to_owned();
    }

    format!("{prefix}{pathspec}")
}

/// The pattern that excludes one file and nothing else. A path holding
/// wildcards has to say it means them literally; anything else reads better,
/// and round-trips through [`pattern_of`], as a glob.
pub(crate) fn excluding(path: &str) -> String {
    if path.contains(['*', '?', '[', '\\']) {
        return format!(":(top,exclude,literal){path}");
    }

    format!("!{path}")
}

/// The pattern that matches one file and nothing else. A path that would read as a wildcard,
/// an exclusion or a pathspec has to say it is meant literally.
pub(crate) fn including(path: &str) -> String {
    if path.contains(['*', '?', '[', '\\']) || path.starts_with(['!', ':']) {
        return format!(":(top,literal){path}");
    }

    path.to_owned()
}

/// `word` as it has to be written to survive being read back, and to mean the
/// same thing if it is pasted into a shell. Revisions (`HEAD~2`, `x^!`) and
/// git's own `k=v` options are left bare; a pathspec's parentheses and
/// wildcards are not.
fn quoted(word: &str) -> String {
    const BARE: &str = "_@%+=:,./-~^";

    if !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_alphanumeric() || BARE.contains(c))
    {
        return word.to_owned();
    }

    format!("'{}'", word.replace('\'', r"'\''"))
}

/// `args` with whatever they said about context dropped, so that what gitu asks
/// for is what git is asked for. git takes a value of `-U` or `--unified` only
/// when attached, so a word after a bare one is kept.
fn without_context<'a>(args: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    args.filter(|arg| {
        !matches!(
            *arg,
            "--unified" | "-W" | "--function-context" | "--no-function-context"
        ) && !arg.starts_with("-U")
            && !arg.starts_with("--unified=")
    })
    .collect()
}

/// `args` with whatever they said about diff prefixes dropped before `--`, so
/// that `--src-prefix=a/` and `--dst-prefix=b/` can be passed before any
/// non-option arguments.
fn without_prefixes<'a>(args: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    let mut kept = Vec::new();
    let mut value_follows = false;
    let mut after_separator = false;

    for arg in args {
        if after_separator {
            kept.push(arg);
            continue;
        }
        if std::mem::take(&mut value_follows) {
            continue;
        }
        match arg {
            "--" => {
                after_separator = true;
                kept.push(arg);
            }
            "--src-prefix" | "--dst-prefix" => value_follows = true,
            "--no-prefix" | "--default-prefix" => {}
            _ if arg.starts_with("--src-prefix=") || arg.starts_with("--dst-prefix=") => {}
            _ => kept.push(arg),
        }
    }

    kept
}

/// `args` with commit-format options dropped, so `--format=` can be passed
/// before any non-option arguments without being overridden.
fn without_format<'a>(args: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    args.filter(|arg| {
        !matches!(*arg, "--oneline" | "--pretty")
            && !arg.starts_with("--pretty=")
            && !arg.starts_with("--format=")
            && !arg.starts_with("--tformat=")
    })
    .collect()
}

/// The git command gitu is paging the output of.
pub(crate) struct Found {
    /// Its argv. Without git's `-C` options if `runs_pager`, as `GIT_PREFIX` takes them in.
    pub(crate) argv: Vec<String>,
    /// Whether git runs gitu as its pager, in the repository's root with `GIT_PREFIX` saying
    /// where git ran, rather than a shell running the two side by side.
    pub(crate) runs_pager: bool,
}

/// The git command gitu is paging the output of, looked for in the
/// two places it can be: above gitu, which is where git puts its pager, and
/// beside it, which is where a shell pipeline puts it.
///
/// As delta finds its calling process: each ancestor is read on its own, and
/// for a sibling the process numbered just below gitu is tried first, since a
/// shell starting a pipeline usually numbers its commands in order. Reading
/// every process on the machine, which takes most of the time, is the last
/// resort.
pub(crate) fn paging_for() -> Option<Found> {
    let mut system = System::new();
    let me = Pid::from_u32(std::process::id());

    if let Some(argv) = of_an_ancestor(&mut system, me, pageable_git) {
        return Some(Found {
            argv: without_directories(argv),
            runs_pager: true,
        });
    }
    let beside = |argv| Found {
        argv,
        runs_pager: false,
    };

    // `git diff | gitu`: the shell created both, so git is the sibling
    // of gitu rather than its ancestor.
    let shell = system.process(me)?.parent()?;
    let is_sibling = |system: &System, pid: Pid| {
        pid != me && system.process(pid).and_then(Process::parent) == Some(shell)
    };

    let previous = Pid::from_u32(std::process::id().checked_sub(1)?);
    refresh(&mut system, &[previous]);
    if is_sibling(&system, previous)
        && let Some(argv) = git_argv(&system, previous)
    {
        return Some(beside(argv));
    }

    // Two of them and there is no telling which produced the input.
    system.refresh_processes_specifics(ProcessesToUpdate::All, true, command_lines());
    let mut siblings = system
        .processes()
        .keys()
        .filter(|&&pid| is_sibling(&system, pid))
        .filter_map(|&pid| git_argv(&system, pid));

    siblings
        .next()
        .filter(|_| siblings.next().is_none())
        .map(beside)
}

/// `argv` without git's own `-C <dir>` options.
fn without_directories(mut argv: Vec<String>) -> Vec<String> {
    let Some(mut subcommand) = subcommand_at(&argv) else {
        return argv;
    };
    let mut at = 1;
    while at < subcommand {
        if argv[at] == "-C" {
            argv.drain(at..at + 2);
            subcommand -= 2;
        } else if crate::command_models::git_option_takes_next_word(&argv[at]) {
            at += 2;
        } else {
            at += 1;
        }
    }
    argv
}

/// What `read` makes of the argv of the nearest ancestor of `me` it makes something of.
fn of_an_ancestor<T>(
    system: &mut System,
    me: Pid,
    read: impl Fn(Vec<String>) -> Option<T>,
) -> Option<T> {
    let mut descendant = me;
    refresh(system, &[me]);
    for _ in 0..ANCESTORS {
        let ancestor = system.process(descendant)?.parent()?;
        refresh(system, &[ancestor]);
        if let Some(found) = argv_of(system, ancestor).and_then(&read) {
            return Some(found);
        }
        descendant = ancestor;
    }
    None
}

/// Whether gitu is the pager of a git command that lists paths relative to where it was run
/// (see [`lists_paths_from_where_run`]). git runs its pager in the repository's root, so those
/// paths are not relative to gitu's directory. One piped to gitu by a shell is not looked for:
/// the shell runs both in the same directory.
pub(crate) fn pages_paths_from_where_git_ran() -> bool {
    let me = Pid::from_u32(std::process::id());
    of_an_ancestor(&mut System::new(), me, |argv| {
        lists_paths_from_where_run(&expanded(argv)).then_some(())
    })
    .is_some()
}

/// Whether `argv` is a git command that lists paths relative to where it was run: `git ls-files`
/// or `git ls-tree`, unless told to print them from the root, with `--full-name` or `--full-tree`.
fn lists_paths_from_where_run(argv: &[String]) -> bool {
    subcommand_at(argv).is_some_and(|at| {
        ["ls-files", "ls-tree"].contains(&argv[at].as_str())
            && !argv[at + 1..]
                .iter()
                .take_while(|arg| *arg != "--")
                .any(|arg| arg == "--full-name" || arg == "--full-tree")
    })
}

fn refresh(system: &mut System, pids: &[Pid]) {
    system.refresh_processes_specifics(ProcessesToUpdate::Some(pids), true, command_lines());
}

fn command_lines() -> ProcessRefreshKind {
    ProcessRefreshKind::nothing().with_cmd(UpdateKind::Always)
}

/// The argv of `pid`, if it is a command [`pageable_git`] accepts.
fn git_argv(system: &System, pid: Pid) -> Option<Vec<String>> {
    pageable_git(argv_of(system, pid)?)
}

fn argv_of(system: &System, pid: Pid) -> Option<Vec<String>> {
    let argv = system.process(pid)?.cmd().iter();
    Some(argv.map(|arg| arg.to_string_lossy().into_owned()).collect())
}

/// `argv`, if it is a git command gitu can run again, `git grep` (which opens search), or a
/// plain `git status`, which gitu answers with its status screen.
fn pageable_git(argv: Vec<String>) -> Option<Vec<String>> {
    let argv = expanded(argv);
    if is_status(&argv) || blame(&argv, String::new()).is_some() || grep(&argv, "").is_some() {
        return Some(argv);
    }
    GitCommand::of(argv).map(|git| git.argv)
}

/// The `git blame` that `argv` runs, run in `prefix`, unless it asks for
/// output meant for programs, which is paged as git wrote it.
pub(crate) fn blame(argv: &[String], prefix: String) -> Option<BlameCommand> {
    let at = subcommand_at(argv)?;
    let for_programs = ["-p", "--porcelain", "--line-porcelain", "--incremental"];
    (argv[at] == "blame"
        && !argv[at + 1..]
            .iter()
            .any(|arg| for_programs.contains(&arg.as_str())))
    .then(|| BlameCommand::of_argv(argv, at, prefix))
}

/// The command search runs for `argv`, if it is `git grep`, run in the directory `prefix`
/// within the repository: from the repository's root, git is told to search that directory and
/// print paths from the root. The directory comes before any `-C` in `argv`, which is relative
/// to it.
pub(crate) fn grep(argv: &[String], prefix: &str) -> Option<String> {
    let at = subcommand_at(argv)?;
    if argv[at] != "grep" {
        return None;
    }
    let mut words = vec!["git".to_owned()];
    let dir = prefix.trim_end_matches('/');
    if !dir.is_empty() {
        words.extend(["-C".to_owned(), dir.to_owned()]);
    }
    words.extend(argv[1..at].iter().cloned());
    let elsewhere = words.iter().any(|word| word == "-C");
    words.push("grep".to_owned());
    if elsewhere {
        words.push("--full-name".to_owned());
    }
    words.extend(argv[at + 1..].iter().cloned());
    Some(crate::pipeline_app::line::join(words))
}

/// Whether `argv` is `git status` with no arguments: what gitu's status screen
/// shows. With arguments (`-s`, a pathspec), git's own output is paged, as the
/// status screen would not show what they ask for.
pub(crate) fn is_status(argv: &[String]) -> bool {
    subcommand_at(argv).is_some_and(|at| argv[at] == "status" && at + 1 == argv.len())
}

/// `argv` with the alias it runs, if it runs one, replaced by what it stands
/// for, as git expands it: an alias may stand for another. One that does not
/// come to a command, or comes back to itself, is left as it is.
///
/// git runs a command of its own, or a `git-<name>` on its path, in preference
/// to an alias of the same name. gitu looks only at its own few subcommands,
/// so an alias with the name of another command is wrongly expanded.
fn expanded(argv: Vec<String>) -> Vec<String> {
    let mut expanding = argv.clone();
    for _ in 0..ALIAS_DEPTH {
        let Some(at) = subcommand_at(&expanding) else {
            return argv;
        };
        if SUBCOMMANDS.contains(&expanding[at].as_str()) || expanding[at] == "blame" {
            return expanding;
        }
        let Some(words) = alias(&expanding[..at], &expanding[at]) else {
            return expanding;
        };
        expanding.splice(at..=at, words);
    }
    argv
}

/// Where the subcommand of a git invocation is: the first word that is not one
/// of git's own options or an option's value.
pub(crate) fn subcommand_at(argv: &[String]) -> Option<usize> {
    let program = std::path::Path::new(argv.first()?).file_name()?.to_str()?;
    if !["git", "git.exe"]
        .iter()
        .any(|git| program.eq_ignore_ascii_case(git))
    {
        return None;
    }

    let mut value_follows = false;
    argv.iter().enumerate().skip(1).find_map(|(i, arg)| {
        if std::mem::take(&mut value_follows) {
            return None;
        }
        value_follows = crate::command_models::git_option_takes_next_word(arg);
        (!arg.starts_with('-')).then_some(i)
    })
}

/// The words alias `name` stands for, read as git reads it with `own`, git and
/// its own options. A shell alias (`!…`) runs a command of its own and stands
/// for none.
fn alias(own: &[String], name: &str) -> Option<Vec<String>> {
    let output = Command::new(&own[0])
        .args(&own[1..])
        .args(["config", "--get", &format!("alias.{name}")])
        .output()
        .ok()?;
    let value = String::from_utf8(output.stdout).ok()?;
    let value = value.trim_end_matches('\n');
    if !output.status.success() || value.starts_with('!') {
        return None;
    }
    shell_words::split(value)
        .ok()
        .filter(|words| !words.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn git(args: &[&str]) -> GitCommand {
        GitCommand::of(args.iter().map(|arg| (*arg).to_owned()).collect()).unwrap()
    }

    fn argv(command: &Command) -> Vec<String> {
        std::iter::once(command.get_program())
            .chain(command.get_args())
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect()
    }

    #[test]
    fn git_lists_paths_from_where_it_ran_unless_told_otherwise() {
        let lists = |command: &str| {
            let argv: Vec<String> = command.split(' ').map(str::to_owned).collect();
            lists_paths_from_where_run(&argv)
        };
        for command in [
            "git ls-files",
            "git -C sub ls-files --others",
            "git ls-files -- --full-name",
            "git ls-tree -r --name-only HEAD",
        ] {
            assert!(lists(command), "{command}");
        }
        for command in [
            "git ls-files --full-name",
            "git ls-tree --name-only --full-tree HEAD",
            "git diff --name-only",
            "ls-files",
        ] {
            assert!(!lists(command), "{command}");
        }
    }

    /// A `git grep` delta tui pages is a git command it can run again, so that it opens search
    /// with that command.
    #[test]
    fn git_grep_is_a_command_delta_tui_can_run_again() {
        let argv: Vec<String> = ["git", "grep", "-n", "zzneedle"].map(str::to_owned).into();
        assert_eq!(pageable_git(argv.clone()), Some(argv));
    }

    /// The line search runs for a `git grep` is the words git was given, as the pipeline app reads
    /// them, so that a pattern with braces is not taken for the shell's syntax.
    #[test]
    fn git_greps_line_has_the_words_git_was_given() {
        let argv: Vec<String> = ["git", "grep", "-n", "x{2}", "a b"]
            .map(str::to_owned)
            .into();
        let line = grep(&argv, "sub/").unwrap();
        let words = crate::pipeline_app::line::parse(&line)
            .unwrap()
            .words
            .unwrap();
        let words: Vec<&str> = words.iter().map(|word| word.value.as_str()).collect();
        assert_eq!(
            words,
            [
                "git",
                "-C",
                "sub",
                "grep",
                "--full-name",
                "-n",
                "x{2}",
                "a b"
            ]
        );
    }

    /// git's `-C` options go, as `GIT_PREFIX` takes them in, but not an option's value or a
    /// subcommand's option spelled the same.
    #[test]
    fn only_gits_own_directory_options_are_removed() {
        for (command, without) in [
            ("git -C sub grep -C 2 x", "git grep -C 2 x"),
            ("git -C a -p -C b diff", "git -p diff"),
            ("git -c -C -C a diff", "git -c -C diff"),
            ("git diff -C", "git diff -C"),
        ] {
            let argv = command.split(' ').map(str::to_owned).collect();
            assert_eq!(without_directories(argv).join(" "), without, "{command}");
        }
    }

    /// A `git -C` piped to gitu by a shell is relative to where the shell ran it.
    #[test]
    fn git_greps_own_directory_is_relative_to_where_it_ran() {
        let argv = ["git", "-C", "..", "grep", "x"].map(str::to_owned);
        assert_eq!(
            grep(&argv, "sub/").unwrap(),
            "git -C sub -C .. grep --full-name x"
        );
        assert_eq!(grep(&argv, "").unwrap(), "git -C .. grep --full-name x");
    }

    /// The command gitu runs, less the options forcing `a/` and `b/` prefixes.
    fn rerun(args: &[&str], context: Option<&str>) -> Vec<String> {
        let mut argv = argv(&git(args).command(context));
        let at = argv
            .windows(DEFAULT_PREFIXES.len())
            .position(|w| w.iter().map(String::as_str).eq(DEFAULT_PREFIXES))
            .unwrap();
        argv.drain(at..at + DEFAULT_PREFIXES.len());
        argv.retain(|arg| arg != "--src-prefix=a/" && arg != "--dst-prefix=b/");
        argv
    }

    /// gitu's prefixes come before any non-option arguments and strip prefix
    /// options from the user's command (before `--`).
    #[test]
    fn asking_again_forces_a_and_b_prefixes() {
        let diff_argv = argv(
            &git(&[
                "git",
                "-c",
                "diff.noprefix=true",
                "diff",
                "--no-prefix",
                "--src-prefix=x/",
                "--dst-prefix",
                "y/",
                "main",
                "--",
                "--no-prefix",
            ])
            .command(None),
        );
        assert_eq!(
            diff_argv,
            [
                "git",
                "-c",
                "color.ui=always",
                "-c",
                "diff.noprefix=true",
                "-c",
                "diff.noprefix=false",
                "-c",
                "diff.mnemonicPrefix=false",
                "-c",
                "diff.srcPrefix=a/",
                "-c",
                "diff.dstPrefix=b/",
                "diff",
                "--no-ext-diff",
                "--src-prefix=a/",
                "--dst-prefix=b/",
                "main",
                "--",
                "--no-prefix"
            ]
        );

        let log_argv = argv(&git(&["git", "log", "README.md"]).command(None));
        assert_eq!(
            log_argv,
            [
                "git",
                "-c",
                "color.ui=always",
                "-c",
                "diff.noprefix=false",
                "-c",
                "diff.mnemonicPrefix=false",
                "-c",
                "diff.srcPrefix=a/",
                "-c",
                "diff.dstPrefix=b/",
                "log",
                "--no-ext-diff",
                "--src-prefix=a/",
                "--dst-prefix=b/",
                "README.md"
            ]
        );
    }

    #[test]
    fn listing_files_puts_options_before_bare_paths_and_drops_format_options() {
        let log_argv =
            argv(&git(&["git", "log", "--oneline", "--format=%H", "README.md"]).listing_files());
        assert_eq!(
            log_argv,
            [
                "git",
                "log",
                "--no-ext-diff",
                "--name-only",
                "--format=",
                "-z",
                "README.md"
            ]
        );
    }

    #[test]
    fn a_git_command_is_recognised_behind_its_own_options() {
        assert_eq!(
            git(&["/usr/bin/git", "-c", "color.diff=always", "diff"]).subcommand(),
            "diff"
        );
        assert_eq!(git(&["git.exe", "show", "HEAD"]).subcommand(), "show");
        assert_eq!(GitCommand::of(vec!["ls".to_owned()]), None);
        assert_eq!(GitCommand::of(vec!["git".to_owned()]), None);
        assert_eq!(
            GitCommand::of(["git", "status"].map(String::from).to_vec()),
            None
        );
    }

    #[test]
    fn only_a_plain_git_status_is_answered_by_the_status_screen() {
        let argv = |args: &[&str]| args.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>();
        assert!(is_status(&argv(&["git", "status"])));
        assert!(is_status(&argv(&["/usr/bin/git", "-C", "dir", "status"])));
        assert!(!is_status(&argv(&["git", "status", "-s"])));
        assert!(!is_status(&argv(&["git", "status", "--", "a"])));
        assert!(!is_status(&argv(&["git", "diff"])));
        assert!(!is_status(&argv(&["ls", "status"])));
    }

    /// Whether a patch is of the working tree, of the index, or of two trees is
    /// what the command says it is.
    #[test]
    fn the_command_says_what_the_patch_is_a_diff_of() {
        assert_eq!(git(&["git", "diff"]).diff_type(), DiffType::WorkdirToIndex);
        assert_eq!(
            git(&["git", "diff", "-U8", "--", "src/lib.rs"]).diff_type(),
            DiffType::WorkdirToIndex
        );
        assert_eq!(
            git(&["git", "diff", "--cached"]).diff_type(),
            DiffType::IndexToTree
        );
        assert_eq!(
            git(&["git", "diff", "main"]).diff_type(),
            DiffType::TreeToTree
        );
        assert_eq!(
            git(&["git", "show", "HEAD"]).diff_type(),
            DiffType::TreeToTree
        );
    }

    /// git takes a value of `-U` or `--unified` only when attached, so the word after a bare one
    /// is part of the question, and stays when the context is replaced.
    #[test]
    fn a_word_after_a_bare_unified_is_kept() {
        assert_eq!(
            git(&["git", "diff", "-U", "HEAD~1"]).line(Some("-U8")),
            "git diff -U8 HEAD~1"
        );
        assert_eq!(
            git(&["git", "diff", "--unified", "main"]).line(Some("-U8")),
            "git diff -U8 main"
        );
    }

    /// What the user is given to edit is the question as gitu is putting it,
    /// less the flags gitu forces on every ask.
    #[test]
    fn the_line_offered_for_editing_is_the_effective_command() {
        assert_eq!(git(&["git", "diff", "main"]).line(None), "git diff main");
        assert_eq!(
            git(&["/usr/bin/git", "-c", "color.ui=always", "diff"]).line(None),
            "git -c color.ui=always diff"
        );
        assert_eq!(
            git(&["git", "diff", "-U10", "main"]).line(Some("-U2")),
            "git diff -U2 main"
        );
        assert_eq!(
            git(&["git", "log", "-p", "--", "a file"]).line(None),
            "git log -p -- 'a file'"
        );
    }

    #[test]
    fn an_edit_may_ask_git_anything_that_only_reports() {
        let edited = |line: &str| {
            git(&["/usr/bin/git", "diff", "main"])
                .edited(line)
                .map(|git| git.line(None))
        };

        assert_eq!(edited("git show HEAD~2").unwrap(), "git show HEAD~2");
        assert_eq!(edited("git log -p -- src").unwrap(), "git log -p -- src");
        assert_eq!(
            edited("git diff main -- ':(top,exclude)*_test.go'").unwrap(),
            "git diff main -- ':(top,exclude)*_test.go'"
        );
    }

    /// The program gitu found is the program gitu runs, whatever the edit says.
    #[test]
    fn an_edit_leaves_the_program_and_gits_own_options_alone() {
        let git = git(&["/usr/bin/git", "-c", "color.ui=always", "diff"]);
        let program = |line: &str| Ok::<_, Error>(git.edited(line)?.argv[0].clone());

        assert_eq!(
            program("git -c color.ui=always show").unwrap(),
            "/usr/bin/git"
        );
        assert!(matches!(
            program("/usr/bin/git -c color.ui=always show"),
            Err(Error::EditedCommandFixed)
        ));
        assert!(matches!(
            program("git show"),
            Err(Error::EditedCommandFixed)
        ));
        assert!(matches!(
            program("git -c color.ui=always --git-dir=/elsewhere show"),
            Err(Error::EditedCommandFixed)
        ));
    }

    /// The held command is re-run on every rebuild, so nothing that writes may
    /// be held.
    #[test]
    fn an_edit_that_would_change_the_repository_is_refused() {
        let git = git(&["git", "diff"]);

        assert!(matches!(
            git.edited("git commit --amend"),
            Err(Error::EditedCommandWontRun(message))
                if message.starts_with("Won't run: the only recognized git subcommands are ")
        ));
        assert!(matches!(
            git.edited("git reset --hard"),
            Err(Error::EditedCommandWontRun(_))
        ));
        assert!(matches!(git.edited("git"), Err(Error::EditedCommandFixed)));
        assert!(matches!(
            git.edited("git diff 'unbalanced"),
            Err(Error::EditedCommandQuotes)
        ));
    }

    /// An option that writes a file, or runs a program, would do it on every rebuild.
    #[test]
    fn an_edit_that_would_write_a_file_is_refused() {
        let git = git(&["git", "diff"]);
        for line in [
            "git diff --output=x",
            "git diff --output x",
            "git log -p --output=x",
            "git show --output=x HEAD",
            "git grep -O a",
            "git grep -Oless a",
            "git grep -nO a",
            "git grep --open-files-in-pager a",
            "git grep --open-files-in-pager=less a",
            "git grep --op a",
            "git reflog expire --all",
            "git reflog delete HEAD@{0}",
            "git reflog drop --all",
            "git reflog write HEAD 1 2 m",
        ] {
            assert!(
                matches!(git.edited(line), Err(Error::EditedCommandWontRun(_))),
                "{line}"
            );
        }
        for line in [
            "git diff -- --output=x",
            "git log -O order",
            "git grep -e O",
            "git grep -eO",
            "git grep --only-matching a",
            "git reflog",
            "git reflog show -p",
        ] {
            assert!(git.edited(line).is_ok(), "{line}");
        }
    }

    /// What delta tui says of an edit it won't run.
    fn refused(git: &GitCommand, line: &str) -> String {
        match git.edited(line) {
            Ok(_) => panic!("{line} runs"),
            Err(error) => error.to_string(),
        }
    }

    /// The command is run again on every refresh, so an edit that writes a file or runs a
    /// program won't run, and says why as a pipeline app says it of a line it won't run.
    #[test]
    fn an_edit_that_writes_or_runs_a_program_says_it_wont_run() {
        let git = git(&["git", "diff"]);
        for (line, why) in [
            ("git diff --output=x", "git diff's --output changes files"),
            ("git log -p --output x", "git log's --output changes files"),
            (
                "git show --output=x HEAD",
                "git show's --output changes files",
            ),
            (
                "git diff --ext-diff",
                "git diff's --ext-diff runs other commands",
            ),
            (
                "git log -p --ext-diff",
                "git log's --ext-diff runs other commands",
            ),
            ("git grep -O a", "git grep's -O runs other commands"),
            (
                "git grep --open-files-in-pager=less a",
                "git grep's --open-files-in-pager runs other commands",
            ),
            (
                "git reflog expire --all",
                "git reflog's expire changes files",
            ),
            (
                "git reflog delete HEAD@{0}",
                "git reflog's delete changes files",
            ),
            (
                "git commit --amend",
                "the only recognized git subcommands are grep, ls-files, diff, log, show, status, \
                 blame, shortlog, reflog and describe",
            ),
        ] {
            assert_eq!(
                refused(&git, line),
                format!("Won't run: {why}. Run it in your shell"),
                "{line}"
            );
        }
    }

    /// An edit runs only if delta tui knows every option in it, as a pipeline app's line does.
    #[test]
    fn an_edit_with_an_option_delta_tui_doesnt_know_wont_run() {
        let git = git(&["git", "diff"]);
        for (line, subcommand, option) in [
            ("git diff --nonsense", "git diff", "--nonsense"),
            ("git log --frob -p", "git log", "--frob"),
            ("git show --outp=x", "git show", "--outp"),
            ("git status --frob", "git status", "--frob"),
        ] {
            assert_eq!(
                refused(&git, line),
                format!(
                    "Won't run: delta tui doesn't know {subcommand}'s option {option}. \
                     Run it in your shell"
                ),
                "{line}"
            );
        }
    }

    /// The edits of everyday use run as they are.
    #[test]
    fn everyday_edits_run() {
        let git = git(&["git", "-c", "color.ui=always", "diff"]);
        for line in [
            "diff -U8 main",
            "diff --cached --stat",
            "diff --staged -M50% --diff-filter=AM --word-diff=color",
            "diff --color-moved=zebra --ignore-all-space --stat=100,40 HEAD~2 HEAD -- src",
            "diff --no-index a b",
            "diff --merge-base main",
            "diff --name-status -R main...HEAD",
            "log -p --stat",
            "log --oneline --graph --decorate --all",
            "log -10 --follow -p -- f",
            "log -n 5 --since=2.weeks --author dan --grep=fix -i",
            "log --first-parent --no-merges main..HEAD",
            "log -S foo --pickaxe-all -G bar",
            "log --format=%H%x00%s --date=iso-strict --abbrev-commit",
            "log -L 1,5:f",
            "log --cc --remerge-diff --diff-merges=first-parent",
            "log --left-right --cherry-pick main...HEAD",
            "log -g",
            "log --textconv -p",
            "show --stat --format=%H HEAD",
            "show -s --pretty=fuller HEAD~1",
            "show --name-only --no-patch HEAD",
            "blame -w -C -C -M f",
            "blame -L 10,20 --porcelain HEAD -- f",
            "status -sb",
            "status --porcelain=v2 -uno",
            "describe --tags --always --dirty",
            "shortlog -sne HEAD",
            "reflog",
            "reflog show -p",
            "reflog list",
            "ls-files -s",
            "grep -n -e foo --and -e bar",
        ] {
            let line = format!("git -c color.ui=always {line}");
            assert!(git.edited(&line).is_ok(), "{line}: {:?}", git.edited(&line));
        }
    }

    /// Every subcommand an edit may ask for runs as delta tui asks it.
    #[test]
    fn every_subcommand_an_edit_may_ask_for_runs() {
        let dir = std::env::temp_dir().join(format!(
            "delta-tui-edited-subcommands-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let run = |args: &[&str]| {
            let output = Command::new("git")
                .args(["-c", "user.name=a", "-c", "user.email=a@a"])
                .args(args)
                .current_dir(&dir)
                .output()
                .unwrap();
            assert!(output.status.success(), "{args:?}: {output:?}");
        };
        run(&["init", "-q"]);
        fs::write(dir.join("f"), "a\n").unwrap();
        run(&["add", "f"]);
        run(&["commit", "-qm", "a"]);
        let lines = [
            "git diff",
            "git show",
            "git log -p",
            "git blame f",
            "git grep a",
            "git shortlog HEAD",
            "git reflog",
            "git ls-files",
            "git describe --always",
            "git status",
        ];
        for subcommand in crate::command_models::modelled_git_subcommands() {
            assert!(
                lines
                    .iter()
                    .any(|line| line.split(' ').nth(1) == Some(subcommand)),
                "{subcommand}"
            );
        }
        for line in lines {
            let output = git(&["git", "diff"])
                .edited(line)
                .unwrap()
                .command(None)
                .current_dir(&dir)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{line}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
        fs::remove_dir_all(&dir).unwrap();
    }

    /// The paths a command asks for are what the user wrote, so they can be
    /// offered back and asked again unchanged.
    #[test]
    fn the_paths_asked_for_round_trip_through_their_patterns() {
        let patterns = ["src", "!*_test.go", ":(top,exclude,literal)a[1].go"].map(String::from);
        let asked = git(&["git", "diff", "main"]).asking_for(&patterns);

        assert_eq!(
            asked.line(None),
            "git diff main -- ':(top)src' ':(top,exclude)*_test.go' ':(top,exclude,literal)a[1].go'"
        );
        assert_eq!(asked.file_patterns(), patterns);
        assert_eq!(asked.asking_for(&asked.file_patterns()), asked);
    }

    /// Asking for other paths replaces the ones asked for before, and asking
    /// for none leaves no `--` behind.
    #[test]
    fn the_paths_asked_for_are_replaced_wholesale() {
        let git = git(&["git", "diff", "-U8", "main", "--", "src"]);

        assert_eq!(
            git.asking_for(&["lib".to_owned()]).line(None),
            "git diff -U8 main -- ':(top)lib'"
        );
        assert_eq!(git.asking_for(&[]).line(None), "git diff -U8 main");
    }

    /// A file is hidden by name, and a name that holds wildcards has to say it
    /// means them literally.
    #[test]
    fn one_file_is_excluded_by_its_own_name() {
        assert_eq!(excluding("src/gen/a.pb.go"), "!src/gen/a.pb.go");
        assert_eq!(
            excluding("src/a[1].go"),
            ":(top,exclude,literal)src/a[1].go"
        );
    }

    #[test]
    fn asking_again_keeps_the_question_and_replaces_the_context() {
        assert_eq!(
            rerun(&["git", "-c", "color.ui=always", "diff", "main"], None),
            [
                "git",
                "-c",
                "color.ui=always",
                "-c",
                "color.ui=always",
                "diff",
                "--no-ext-diff",
                "main"
            ]
        );
        assert_eq!(
            rerun(&["git", "diff", "-U10", "main", "--", "src"], Some("-U2")),
            [
                "git",
                "-c",
                "color.ui=always",
                "diff",
                "--no-ext-diff",
                "-U2",
                "main",
                "--",
                "src"
            ]
        );
        assert_eq!(
            rerun(&["git", "diff", "--unified", "main"], Some("-W")),
            [
                "git",
                "-c",
                "color.ui=always",
                "diff",
                "--no-ext-diff",
                "-W",
                "main"
            ]
        );
        assert_eq!(
            rerun(&["git", "diff", "--function-context"], Some("-U3")),
            [
                "git",
                "-c",
                "color.ui=always",
                "diff",
                "--no-ext-diff",
                "-U3"
            ]
        );
    }

    fn repo_with_aliases(aliases: &[(&str, &str)]) -> temp_dir::TempDir {
        let dir = temp_dir::TempDir::new().unwrap();
        let git = |args: &[&str]| {
            let status = Command::new("git")
                .arg("-C")
                .arg(dir.path())
                .args(args)
                .status()
                .unwrap();
            assert!(status.success());
        };
        git(&["init", "-q"]);
        for (name, value) in aliases {
            git(&["config", &format!("alias.{name}"), value]);
        }
        dir
    }

    fn expanded_in(dir: &temp_dir::TempDir, args: &[&str]) -> Vec<String> {
        let dir = dir.path().to_string_lossy();
        let argv = ["git", "-C", &dir]
            .iter()
            .chain(args)
            .map(|arg| (*arg).to_owned())
            .collect();
        expanded(argv)[3..].to_vec()
    }

    /// git expands an alias in its own process, so the command line gitu finds
    /// is the alias.
    #[test]
    fn an_alias_is_expanded_to_the_command_it_stands_for() {
        let dir = repo_with_aliases(&[("lg", "log --oneline --format='%h %s'")]);
        assert_eq!(
            expanded_in(&dir, &["lg", "-p"]),
            ["log", "--oneline", "--format=%h %s", "-p"]
        );
    }

    #[test]
    fn an_alias_of_an_alias_is_expanded_to_the_command() {
        let dir = repo_with_aliases(&[("l", "lg -p"), ("lg", "log --oneline")]);
        assert_eq!(expanded_in(&dir, &["l"]), ["log", "--oneline", "-p"]);
    }

    #[test]
    fn an_alias_given_on_the_command_line_is_expanded() {
        let dir = repo_with_aliases(&[]);
        assert_eq!(
            expanded_in(&dir, &["-c", "alias.d=diff --cached", "d"]),
            ["-c", "alias.d=diff --cached", "diff", "--cached"]
        );
    }

    /// A shell alias runs a command of its own, which is not git's.
    #[test]
    fn a_shell_alias_is_left_as_it_is() {
        let dir = repo_with_aliases(&[("sh", "!git log")]);
        assert_eq!(expanded_in(&dir, &["sh"]), ["sh"]);
    }

    #[test]
    fn a_subcommand_is_not_looked_up_as_an_alias() {
        let dir = repo_with_aliases(&[("log", "diff")]);
        assert_eq!(expanded_in(&dir, &["log"]), ["log"]);
    }

    #[test]
    fn aliases_that_expand_to_each_other_are_left_as_they_are() {
        let dir = repo_with_aliases(&[("a", "b"), ("b", "a")]);
        assert_eq!(expanded_in(&dir, &["a"]), ["a"]);
    }
}
