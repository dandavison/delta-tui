//! Models of common search and listing commands: from a command line alone, what the command
//! prints, where its search pattern is, and whether it runs other commands or writes files.
//! Models can also be written as data ([`data`]), as delta tui's own filters (sort, head, cut,
//! …) are; a pipeline of modelled commands is checked stage by stage ([`pipeline`]).
//!
//! Each program has a table of its options (one module per program), read by one parser
//! ([`parse`]). An option a table does not have is taken as a flag
//! ([`Model::unknown_options`]), though it might change what the command prints or take the
//! next word as its value. find is the exception: its expression's primaries are open-ended, and
//! only those that change what is printed or run commands are modelled (see [`find`]). Tests
//! check each table against the `--help` of the program installed, where it is installed.
//!
//! Where GNU and BSD versions of a program differ, an option that could make the output not
//! one path or match per row on either is taken to do so. Where they differ in whether an
//! option takes a value, the GNU form is used, and said so in the program's module.

mod data;
mod fd;
mod find;
mod git_blame;
mod git_describe;
mod git_diff;
mod git_grep;
mod git_log;
mod git_ls_files;
mod git_reflog;
mod git_shortlog;
mod git_status;
mod grep;
mod ls;
mod pipeline;
mod rg;
mod usage;

pub(crate) use data::Models;
pub(crate) use pipeline::{CheckedPipeline, Unpiped, check as check_pipeline, check_alone};

use std::path::Path;

/// What a command prints.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Output {
    /// One path per line.
    Paths,
    /// grep-style rows: `path:line:text` (and grep's context and separator lines).
    Matches,
    /// Rows of any kind, paths, search results or text, decided by the first that are not
    /// blank, as an unknown command's are: what a model written as data says it prints with
    /// `output any`, and what a filter such as cut makes of the rows it is piped.
    Any,
    /// Something that is not one path or match per row: help, a version, counts, JSON, a long
    /// listing, NUL-separated paths, rows without file names, a log or a patch, and the like.
    NotRows,
}

/// What a command line does, as far as the finder needs to know.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Model {
    pub(crate) output: Output,
    /// The index in argv of the search pattern, for a command that searches with one: rg's,
    /// grep's and git grep's first positional argument, or the value of the first -e/--regexp
    /// (the index of the value itself, whether given as `-e PAT`, `-ePAT` or `--regexp=PAT`: for
    /// attached forms the index of that argv word), and fd's
    /// pattern positional. None when there is none (rg -f FILE, rg --files, fd with no
    /// pattern, find, ls, git ls-files).
    pub(crate) pattern: Option<usize>,
    /// The first option that makes it run other commands or change files, if any does (fd
    /// -x/--exec/-X/--exec-batch, find -exec/-execdir/-ok/-okdir/-delete/-fprint/-fprint0/
    /// -fprintf/-fls, git grep -O/--open-files-in-pager, git diff's and git log's --output and
    /// --ext-diff, git reflog's expire, delete, drop and write, rg --pre and --hostname-bin,
    /// git's own -c/--config-env/--exec-path/-p).
    pub(crate) side_effect: Option<SideEffect>,
    /// The directory its paths are relative to, relative to where it runs, when that is not
    /// where it runs: `ls src` prints `main.rs` for `src/main.rs`, so Some("src").
    pub(crate) base: Option<String>,
    /// The options it has that this model doesn't know, as a newer version of the program, or a
    /// wrapper of the same name, may have: each is taken as a flag, so `output` may not be what
    /// it prints, and an unknown option taking its value as the next word would be read as a
    /// positional argument.
    pub(crate) unknown_options: Vec<String>,
}

/// An option that makes a command do more than print: run other commands, or change files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SideEffect {
    /// The program, as messages say it: `rg`, `git grep`, or `git` for git's own options.
    pub(crate) program: String,
    /// The option as it is given: `--pre`, `-x`, `-delete`.
    pub(crate) option: String,
    /// Whether it changes files, rather than running other commands.
    pub(crate) changes_files: bool,
}

/// A program modelled here: its name, as a command line runs it (a git subcommand after `git`),
/// and the model of a command line running it, whose arguments to it start at the index given.
struct Modelled {
    name: &'static str,
    model: fn(&[String], usize) -> Result<Model, String>,
}

/// Every program modelled here.
const MODELLED: [Modelled; 15] = [
    Modelled {
        name: "rg",
        model: |argv, _| rg::model(argv),
    },
    Modelled {
        name: "grep",
        model: |argv, _| grep::model(argv),
    },
    Modelled {
        name: "git grep",
        model: git_grep::model,
    },
    Modelled {
        name: "git ls-files",
        model: git_ls_files::model,
    },
    Modelled {
        name: "git diff",
        model: git_diff::model,
    },
    Modelled {
        name: "git log",
        model: git_log::log,
    },
    Modelled {
        name: "git show",
        model: git_log::show,
    },
    Modelled {
        name: "git status",
        model: git_status::model,
    },
    Modelled {
        name: "git blame",
        model: git_blame::model,
    },
    Modelled {
        name: "git shortlog",
        model: git_shortlog::model,
    },
    Modelled {
        name: "git reflog",
        model: git_reflog::model,
    },
    Modelled {
        name: "git describe",
        model: git_describe::model,
    },
    Modelled {
        name: "fd",
        model: |argv, _| fd::model(argv),
    },
    Modelled {
        name: "find",
        model: |argv, _| find::model(argv),
    },
    Modelled {
        name: "ls",
        model: |argv, _| ls::model(argv),
    },
];

/// The names of the executables modelled here, as a sentence lists them: `rg, grep, git, …,
/// find and ls`.
pub(crate) fn modelled() -> String {
    sentence(&executables(), "and")
}

/// The names of the programs that can start a pipeline, those modelled here and then those of
/// `models`, as a sentence lists them.
pub(crate) fn sources(models: &Models) -> String {
    let mut names = executables();
    names.extend(models.sources());
    sentence(&names, "and")
}

/// The executables of the programs modelled here, git once for all its subcommands (which
/// [`Unchecked::Subcommand`] lists).
fn executables() -> Vec<&'static str> {
    let mut names: Vec<&str> = vec![];
    for modelled in &MODELLED {
        let name = modelled.name.split(' ').next().expect("a name");
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

/// The git subcommands modelled here, as a sentence lists them: `grep, ls-files, …`.
pub(crate) fn git_subcommands() -> String {
    sentence(&modelled_git_subcommands().collect::<Vec<_>>(), "and")
}

/// The git subcommands modelled here.
pub(crate) fn modelled_git_subcommands() -> impl Iterator<Item = &'static str> {
    MODELLED
        .iter()
        .filter_map(|modelled| modelled.name.strip_prefix("git "))
}

/// `names` as a sentence lists them, the last after `and` (`a, b and c`).
fn sentence(names: &[&str], and: &str) -> String {
    match names.split_last() {
        Some((last, [])) => (*last).to_owned(),
        Some((last, rest)) => format!("{} {and} {last}", rest.join(", ")),
        None => String::new(),
    }
}

/// Whether `program` is one modelled here, which a model written as data can't replace.
fn is_built_in(program: &str) -> bool {
    program == "git"
        || program == "fdfind"
        || MODELLED.iter().any(|modelled| modelled.name == program)
}

/// The model of `argv`, if its program is one modelled here ([`MODELLED`], with fdfind as fd;
/// the program as [`program`] has it, so `/usr/bin/rg` is rg and `./rg` is not), or what is
/// wrong: an option missing its value, as `Err("rg's -A needs a value")`. An option the model
/// doesn't know is taken as a flag (`Model::unknown_options`). `None` for any other program
/// (including a git subcommand not modelled here).
pub(crate) fn model(argv: &[String]) -> Option<Result<Model, String>> {
    let program = match program(argv.first()?)? {
        "fdfind" => "fd",
        program => program,
    };
    let (name, start) = match program {
        "git" => {
            let at = crate::calling_process::subcommand_at(argv)?;
            (format!("git {}", argv[at]), at + 1)
        }
        program => (program.to_owned(), 1),
    };
    let modelled = MODELLED.iter().find(|modelled| modelled.name == name)?;
    let model = (modelled.model)(argv, start);
    if program != "git" {
        return Some(model);
    }
    Some(model.and_then(|mut model| {
        let own = parse(&GIT, &argv[..start - 1], 1)?;
        // git's own options come first.
        model.side_effect = own.side_effect.or(model.side_effect);
        model.unknown_options.extend(own.unknown_options);
        Ok(model)
    }))
}

/// The name of the program `word`, a command line's first word, runs: its file name (without
/// `.exe` on Windows), if `word` is a name alone, found on `PATH` when it runs, or an absolute
/// path, as `/usr/bin/rg`. A relative path, such as `./rg` or `scripts/ls.sh`, is a file of the
/// project's, and no program's.
pub(crate) fn program(word: &str) -> Option<&str> {
    let name = file_name(word)?;
    let alone = name == word || cfg!(windows) && word.strip_suffix(".exe") == Some(name);
    (alone || Path::new(word).has_root()).then_some(name)
}

/// The name of the program whose file is `word`: its file name, without `.exe` on Windows.
fn file_name(word: &str) -> Option<&str> {
    let name = Path::new(word).file_name()?.to_str()?;
    Some(match cfg!(windows) {
        true => name.strip_suffix(".exe").unwrap_or(name),
        false => name,
    })
}

/// Whether `word` is one of git's own options that takes the next word as its value, as `-C`
/// does.
pub(crate) fn git_option_takes_next_word(word: &str) -> bool {
    GIT.all()
        .any(|opt| opt.value == Value::Required && opt.names().any(|name| name == word))
}

/// git's own options, before its subcommand.
const GIT: Program = Program {
    name: "git",
    shared: &[],
    options: &[
        valued("-C"),
        valued("--git-dir"),
        valued("--work-tree"),
        valued("--namespace"),
        flag("-P --no-pager"),
        flag("--bare"),
        flag("--literal-pathspecs"),
        flag("--glob-pathspecs"),
        flag("--noglob-pathspecs"),
        flag("--icase-pathspecs"),
        flag("--no-optional-locks"),
        flag("--no-replace-objects"),
        flag("--no-lazy-fetch"),
        flag("--no-advice"),
        // Config can name programs git runs, such as a pager; so can these.
        valued("-c").to(Effect::RunsCommands),
        valued("--config-env").to(Effect::RunsCommands),
        optional("--exec-path").to(Effect::RunsCommands),
        flag("-p --paginate").to(Effect::RunsCommands),
    ],
    abbreviations: false,
    operators: &[],
};

impl SideEffect {
    /// What it does, as a sentence says it after the option: `runs other commands`.
    pub(crate) fn does(&self) -> &'static str {
        match self.changes_files {
            true => "changes files",
            false => "runs other commands",
        }
    }
}

impl Model {
    fn new(output: Output) -> Self {
        Self {
            output,
            pattern: None,
            side_effect: None,
            base: None,
            unknown_options: vec![],
        }
    }
}

/// A command line that runs without the user's say, as it only reads: the argv to run, with
/// options the program would read from its config given in it, and its model.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Checked {
    pub(crate) argv: Vec<String>,
    pub(crate) model: Model,
}

/// Why a command may not run without the user's say.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Unchecked {
    /// Its program is not one modelled here.
    Program,
    /// It is git, and its subcommand is not one modelled here.
    Subcommand,
    /// An option the model of `program` (as messages say it: `rg`, `git grep`) doesn't know.
    UnknownOption { program: String, option: String },
    /// An argument more than the model of `program`, written as config, takes.
    UnknownArgument { program: String, argument: String },
    /// An option that runs other commands or changes files.
    SideEffect(SideEffect),
    /// What is wrong with the command line, which no shell would run as meant: an option
    /// missing its value, as `rg's -A needs a value`.
    Wrong(String),
    /// What rg's config gives that delta tui can't be sure only reads, as `rg's config gives
    /// --pre=sh, which runs other commands`.
    Config(String),
    /// rg's config can't be read.
    Unread(String),
}

/// `argv` checked to only read, so that it may run again on every edit of a finder's line, or
/// why it may not: a program delta tui has no model of, an option its model doesn't know, or
/// one that runs other commands or changes files. What runs is what was checked: rg's config,
/// from `RIPGREP_CONFIG_PATH`, is checked too, and given in the argv to run, after
/// `--no-config`; and a grep or git grep is given `-n` if it needs it (see [`numbered`]).
pub(crate) fn check(argv: &[String]) -> Result<Checked, Unchecked> {
    checked(argv, rg_config())
}

/// [`check`], without giving a grep line numbers: the check of a git command the pager runs
/// again on every refresh, whose output is shown as git prints it.
pub(crate) fn check_as_given(argv: &[String]) -> Result<Checked, Unchecked> {
    checked_as_given(argv, rg_config())
}

/// "Won't run: " and `why`, and, if the user's shell would run it, to run it there: what a
/// finder says of a line it won't run, and the pager of an edit of its command.
pub(crate) fn wont_run(why: &str, in_shell: bool) -> String {
    match in_shell {
        true => format!("Won't run: {why}. Run it in your shell"),
        false => format!("Won't run: {why}"),
    }
}

impl Unchecked {
    /// What is said of a command that won't run (see [`wont_run`]): what is wrong, without the
    /// command, which is on screen.
    pub(crate) fn message(&self) -> String {
        let (why, in_shell) = match self {
            Unchecked::Program => (
                format!("the only recognized executables are {}", modelled()),
                true,
            ),
            Unchecked::Subcommand => (
                format!(
                    "the only recognized git subcommands are {}",
                    git_subcommands()
                ),
                true,
            ),
            Unchecked::UnknownOption { program, option } => (
                format!("delta tui doesn't know {program}'s option {option}"),
                true,
            ),
            Unchecked::UnknownArgument { program, argument } => (
                format!("delta tui doesn't know {program}'s argument {argument}"),
                true,
            ),
            Unchecked::SideEffect(side_effect) => (
                format!(
                    "{}'s {} {}",
                    side_effect.program,
                    side_effect.option,
                    side_effect.does()
                ),
                true,
            ),
            Unchecked::Config(why) => (why.clone(), true),
            Unchecked::Wrong(why) | Unchecked::Unread(why) => (why.clone(), false),
        };
        wont_run(&why, in_shell)
    }
}

/// The text of rg's config file, from `RIPGREP_CONFIG_PATH`, if there is one, or why it can't
/// be read.
fn rg_config() -> Option<Result<String, String>> {
    std::env::var_os("RIPGREP_CONFIG_PATH").map(|path| {
        std::fs::read_to_string(&path)
            .map_err(|e| format!("couldn't read rg's config {}: {e}", path.to_string_lossy()))
    })
}

/// [`check`], with rg's config file's text, if there is one.
fn checked(
    argv: &[String],
    rg_config: Option<Result<String, String>>,
) -> Result<Checked, Unchecked> {
    checked_as_given(&numbered(argv), rg_config)
}

/// [`checked`], without giving a grep line numbers.
fn checked_as_given(
    argv: &[String],
    rg_config: Option<Result<String, String>>,
) -> Result<Checked, Unchecked> {
    let program = argv.first().map_or("", String::as_str);
    let unmodelled = match self::program(program) {
        Some("git") => Unchecked::Subcommand,
        _ => Unchecked::Program,
    };
    let model = model(argv).ok_or(unmodelled)?.map_err(Unchecked::Wrong)?;
    if let Some(option) = model.unknown_options.first() {
        let name = match crate::calling_process::subcommand_at(argv) {
            Some(at) => format!("{program} {}", argv[at]),
            None => program.to_owned(),
        };
        return Err(Unchecked::UnknownOption {
            program: name,
            option: option.clone(),
        });
    }
    if let Some(side_effect) = model.side_effect {
        return Err(Unchecked::SideEffect(side_effect));
    }
    let reads_config =
        self::program(program) == Some("rg") && !argv.iter().any(|arg| arg == "--no-config");
    let Some(config) = rg_config.filter(|_| reads_config) else {
        return Ok(Checked {
            argv: argv.to_vec(),
            model,
        });
    };
    let given = rg_config_arguments(&config.map_err(Unchecked::Unread)?);
    // The config's options are checked as they are read, so that what is wrong is said of the
    // words that make it so.
    let mut good = 0;
    for read in 1..=given.len() {
        let words = [&argv[..1], &given[..read]].concat();
        match self::model(&words) {
            Some(Ok(model)) if model.side_effect.is_some() || !model.unknown_options.is_empty() => {
                return Err(Unchecked::Config(format!(
                    "rg's config gives {}, which {}",
                    given[good..read].join(" "),
                    match model.side_effect {
                        Some(side_effect) => side_effect.does(),
                        None => "delta tui doesn't know",
                    }
                )));
            }
            Some(Ok(_)) => good = read,
            _ => {}
        }
    }
    let argv = [
        &argv[..1],
        &["--no-config".to_owned()],
        &given[..],
        &argv[1..],
    ]
    .concat();
    let model = self::model(&argv)
        .expect("rg is modelled")
        .map_err(|error| Unchecked::Wrong(format!("with rg's config, {error}")))?;
    // An option at the config's end that takes a value takes the line's first word.
    if model.side_effect.is_some() || !model.unknown_options.is_empty() {
        return Err(Unchecked::Config(format!(
            "rg's config ends with {}, which takes the line's next word as its value",
            given.last().map_or("", String::as_str),
        )));
    }
    Ok(Checked { argv, model })
}

/// `argv`, with `-n` added if it is a grep or git grep printing matches without line numbers,
/// as rows without a line can be neither previewed nor opened at their match. `-n` goes before
/// the rest of grep's or git grep's arguments, so before any `--` and the pattern. git's
/// `grep.lineNumber` may already give line numbers; `-n` then changes nothing. A command with an
/// option its model doesn't know is left as it is, as what it prints is not known.
pub(crate) fn numbered(argv: &[String]) -> Vec<String> {
    let mut argv = argv.to_vec();
    if let Some(at) = needs_line_numbers_at(&argv) {
        argv.insert(at, "-n".to_owned());
    }
    argv
}

/// Where `-n` goes in `argv`, if it is a grep or git grep printing matches without line numbers:
/// at the start of grep's or git grep's own arguments.
fn needs_line_numbers_at(argv: &[String]) -> Option<usize> {
    let model = model(argv)?.ok()?;
    if model.output != Output::Matches || !model.unknown_options.is_empty() {
        return None;
    }
    let (table, start) = match program(&argv[0])? {
        "grep" => (&grep::GREP, 1),
        "git" => (
            &git_grep::GIT_GREP,
            crate::calling_process::subcommand_at(argv)? + 1,
        ),
        _ => return None,
    };
    let parsed = parse(table, argv, start).ok()?;
    let numbered = ["-n", "--no-line-number"]
        .iter()
        .any(|option| parsed.has(option));
    (!numbered).then_some(start)
}

/// The arguments rg's config file `text` gives: one a line, as rg reads it, without blank lines
/// and comments.
fn rg_config_arguments(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(str::to_owned)
        .collect()
}

/// Whether an option takes a value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Value {
    No,
    /// Attached (`-A3`, `--context=3`) or the next word.
    Required,
    /// Only attached (`-O<pager>`, `--color=always`): a next word is not its value.
    Optional,
}

/// What giving an option does to the model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Effect {
    No,
    Paths,
    NotRows,
    RunsCommands,
    ChangesFiles,
    /// Its value is a search pattern (`-e`).
    Pattern,
    /// Patterns are read from a file (`-f`), so no positional argument is a pattern.
    PatternFile,
    /// The rest of argv, up to a `;`, is a command it runs (fd's `-x`).
    Command,
}

/// An option of a program: its names, space-separated (`"-e --regexp"`), whether it takes a
/// value, and what giving it does.
#[derive(Debug)]
struct Opt {
    names: &'static str,
    value: Value,
    effect: Effect,
}

const fn flag(names: &'static str) -> Opt {
    Opt {
        names,
        value: Value::No,
        effect: Effect::No,
    }
}

const fn valued(names: &'static str) -> Opt {
    Opt {
        names,
        value: Value::Required,
        effect: Effect::No,
    }
}

const fn optional(names: &'static str) -> Opt {
    Opt {
        names,
        value: Value::Optional,
        effect: Effect::No,
    }
}

impl Opt {
    const fn to(self, effect: Effect) -> Opt {
        Opt { effect, ..self }
    }

    fn names(&self) -> impl Iterator<Item = &'static str> {
        self.names.split_whitespace()
    }

    fn longs(&self) -> impl Iterator<Item = &'static str> {
        self.names().filter_map(|name| name.strip_prefix("--"))
    }

    fn has_short(&self, c: char) -> bool {
        self.names().any(|name| {
            let mut chars = name.chars();
            chars.next() == Some('-') && chars.next() == Some(c) && chars.next().is_none()
        })
    }
}

/// A program's options, as [`parse`] reads them.
struct Program {
    /// As errors say it: `rg`, `git grep`.
    name: &'static str,
    options: &'static [Opt],
    /// Tables of options it shares with other programs, read after its own, as git log reads
    /// git's diff and revision options.
    shared: &'static [&'static [Opt]],
    /// Whether a long option may be shortened to a prefix that only it has, as getopt and git
    /// allow.
    abbreviations: bool,
    /// Words that are neither options nor positional arguments (git grep's `(` and `)`).
    operators: &'static [&'static str],
}

impl Program {
    /// Its options: its own, then those it shares.
    fn all(&self) -> impl Iterator<Item = &'static Opt> + use<> {
        let (own, shared) = (self.options, self.shared);
        own.iter()
            .chain(shared.iter().flat_map(|table| table.iter()))
    }

    /// The option `-c`, if the model knows it.
    fn short(&self, c: char) -> Option<&'static Opt> {
        self.all().find(|opt| opt.has_short(c))
    }

    /// The option `--name`, or the one option it is the start of where the program accepts
    /// abbreviations, if the model knows it; an abbreviation of more than one option is one the
    /// program refuses, and is not known.
    fn long(&self, name: &str) -> Option<&'static Opt> {
        if let Some(opt) = self.all().find(|o| o.longs().any(|l| l == name)) {
            return Some(opt);
        }
        let mut prefixed = self
            .all()
            .filter(|opt| self.abbreviations && opt.longs().any(|l| l.starts_with(name)));
        match (prefixed.next(), prefixed.next()) {
            (Some(opt), None) => Some(opt),
            _ => None,
        }
    }

    #[cfg(test)]
    fn knows(&self, option: &str) -> bool {
        match option.strip_prefix("--") {
            Some(long) => self.all().any(|o| o.longs().any(|l| l == long)),
            None => option
                .strip_prefix('-')
                .and_then(|short| short.chars().next())
                .is_some_and(|c| self.short(c).is_some()),
        }
    }
}

/// What [`parse`] found in a command line.
#[derive(Debug, Default)]
struct Parsed {
    /// The indexes in argv of the positional arguments.
    positionals: Vec<usize>,
    /// The options given, each with its value, in order.
    given: Vec<(&'static Opt, Option<String>)>,
    /// The index in argv of the first value of an option whose effect is [`Effect::Pattern`].
    pattern: Option<usize>,
    pattern_file: bool,
    paths: bool,
    not_rows: bool,
    /// The first option given that runs other commands.
    side_effect: Option<SideEffect>,
    /// The options that are not ones the model knows (see [`Model::unknown_options`]).
    unknown_options: Vec<String>,
}

impl Parsed {
    /// Whether the option with `name` (one of its names, as `"-l"` or `"--count"`) was given.
    fn has(&self, name: &str) -> bool {
        self.given
            .iter()
            .any(|(opt, _)| opt.names().any(|n| n == name))
    }

    /// The last value given to the option with `name`.
    fn value(&self, name: &str) -> Option<&str> {
        self.given
            .iter()
            .rev()
            .find(|(opt, _)| opt.names().any(|n| n == name))
            .and_then(|(_, value)| value.as_deref())
    }

    /// What it prints, if not `default`: not rows if any option says so, else paths if any
    /// option says so.
    fn output(&self, default: Output) -> Output {
        if self.not_rows {
            Output::NotRows
        } else if self.paths {
            Output::Paths
        } else {
            default
        }
    }

    /// The model of what it prints, if not `default` (see [`Parsed::output`]).
    fn model(&self, default: Output) -> Model {
        Model {
            side_effect: self.side_effect.clone(),
            unknown_options: self.unknown_options.clone(),
            ..Model::new(self.output(default))
        }
    }

    /// The model of a command that searches with a pattern (rg, grep, git grep): the first
    /// `-e`'s value, else none if patterns come from a file, else the first positional. Also
    /// returns the positionals that are not the pattern.
    fn searching(&self, output: Output) -> (Model, &[usize]) {
        let mut model = self.model(output);
        let operands = if let Some(at) = self.pattern {
            model.pattern = Some(at);
            &self.positionals[..]
        } else if self.pattern_file {
            &self.positionals[..]
        } else {
            model.pattern = self.positionals.first().copied();
            self.positionals.get(1..).unwrap_or_default()
        };
        (model, operands)
    }

    /// Take in `opt`, an option of `program` given as `option`, with `value` and the index in
    /// argv of the word it is in, if it takes one.
    fn apply(
        &mut self,
        program: &Program,
        opt: &'static Opt,
        option: &str,
        value: Option<(usize, String)>,
    ) {
        match opt.effect {
            Effect::No => {}
            Effect::Paths => self.paths = true,
            Effect::NotRows => self.not_rows = true,
            Effect::RunsCommands | Effect::Command | Effect::ChangesFiles => {
                self.side_effect.get_or_insert_with(|| SideEffect {
                    program: program.name.to_owned(),
                    option: option.to_owned(),
                    changes_files: opt.effect == Effect::ChangesFiles,
                });
            }
            Effect::Pattern => {
                if let Some((at, _)) = &value {
                    self.pattern.get_or_insert(*at);
                }
            }
            Effect::PatternFile => self.pattern_file = true,
        }
        self.given.push((opt, value.map(|(_, value)| value)));
    }
}

/// Reads `argv` from `start` as `program`'s options and positional arguments. Options may come
/// after positional arguments; `--` ends the options.
fn parse(program: &Program, argv: &[String], start: usize) -> Result<Parsed, String> {
    let mut parsed = Parsed::default();
    let mut options_end = false;
    let mut i = start;
    while i < argv.len() {
        let word = &argv[i];
        i += 1;
        if program.operators.contains(&word.as_str()) && !options_end {
            continue;
        }
        if options_end || word == "-" || !word.starts_with('-') {
            parsed.positionals.push(i - 1);
            continue;
        }
        if word == "--" {
            options_end = true;
            continue;
        }
        let (opt, option, value) = if let Some(long) = word.strip_prefix("--") {
            let (name, attached) = match long.split_once('=') {
                Some((name, value)) => (name, Some(value)),
                None => (long, None),
            };
            let Some(opt) = program.long(name) else {
                parsed.unknown_options.push(format!("--{name}"));
                continue;
            };
            let value = match (opt.value, attached) {
                (Value::No, Some(_)) => {
                    return Err(format!("{}'s --{name} takes no value", program.name));
                }
                (_, Some(value)) => Some((i - 1, value.to_owned())),
                (Value::Required, None) => Some(next_value(program, argv, &mut i, word)?),
                (Value::No | Value::Optional, None) => None,
            };
            (opt, format!("--{name}"), value)
        } else {
            let cluster = &word[1..];
            let mut last = None;
            for (at, c) in cluster.char_indices() {
                let Some(opt) = program.short(c) else {
                    parsed.unknown_options.push(format!("-{c}"));
                    continue;
                };
                let rest = &cluster[at + c.len_utf8()..];
                let option = format!("-{c}");
                if opt.value == Value::No {
                    if rest.is_empty() {
                        last = Some((opt, option, None));
                    } else {
                        parsed.apply(program, opt, &option, None);
                    }
                    continue;
                }
                let value = if !rest.is_empty() {
                    Some((i - 1, rest.to_owned()))
                } else if opt.value == Value::Required {
                    Some(next_value(program, argv, &mut i, &option)?)
                } else {
                    None
                };
                last = Some((opt, option, value));
                break;
            }
            match last {
                Some(last) => last,
                None => continue,
            }
        };
        parsed.apply(program, opt, &option, value);
        if opt.effect == Effect::Command {
            while i < argv.len() {
                i += 1;
                if argv[i - 1] == ";" {
                    break;
                }
            }
        }
    }
    Ok(parsed)
}

/// The word after an option that takes it as its value, as [`Parsed::apply`] takes it.
fn next_value(
    program: &Program,
    argv: &[String],
    i: &mut usize,
    option: &str,
) -> Result<(usize, String), String> {
    let value = argv
        .get(*i)
        .ok_or_else(|| format!("{}'s {option} needs a value", program.name))?;
    *i += 1;
    Ok((*i - 1, value.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The model of `command`, split as the shell splits it.
    pub(super) fn model_of(command: &str) -> Option<Result<Model, String>> {
        model(&shell_words::split(command).unwrap())
    }

    pub(super) fn ok(command: &str) -> Model {
        model_of(command)
            .unwrap_or_else(|| panic!("{command} is not modelled"))
            .unwrap_or_else(|e| panic!("{command}: {e}"))
    }

    pub(super) fn err(command: &str) -> String {
        model_of(command)
            .unwrap_or_else(|| panic!("{command} is not modelled"))
            .expect_err(command)
    }

    /// A model printing `output`, with the pattern at `pattern`.
    pub(super) fn printing(output: Output, pattern: Option<usize>) -> Model {
        Model {
            pattern,
            ..Model::new(output)
        }
    }

    /// What `program args` prints, stdout and stderr together, if it is installed. Without it,
    /// a test that needs it checks nothing, unless `GITU_REQUIRE_COMMANDS` is set and the
    /// program is rg or fd.
    pub(super) fn help(program: &str, args: &[&str]) -> Option<String> {
        match std::process::Command::new(program).args(args).output() {
            Ok(output) => Some(
                String::from_utf8_lossy(&output.stdout).into_owned()
                    + &String::from_utf8_lossy(&output.stderr),
            ),
            Err(_) => {
                assert!(
                    std::env::var_os("GITU_REQUIRE_COMMANDS").is_none()
                        || !["rg", "fd"].contains(&program),
                    "{program} is not installed"
                );
                None
            }
        }
    }

    /// Every `--long` option in `text`.
    pub(super) fn long_options(text: &str) -> Vec<String> {
        let mut options: Vec<String> = text
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '-'))
            .filter_map(|word| {
                let name = word.strip_prefix("--")?;
                let name = name.trim_end_matches('-');
                (name.starts_with(|c: char| c.is_ascii_alphanumeric())).then(|| format!("--{name}"))
            })
            .collect();
        options.sort();
        options.dedup();
        options
    }

    /// The options in the usage git prints for `git <subcommand> -h`: each line's leading words
    /// that start with `-`, with `--[no-]name` as both `--name` and `--no-name`.
    pub(super) fn git_options(help: &str) -> Vec<String> {
        let mut options = vec![];
        for line in help.lines() {
            for word in line.split_whitespace() {
                let word = word.trim_end_matches(',');
                if !word.starts_with('-') {
                    break;
                }
                let (negatable, word) = match word.strip_prefix("--[no-]") {
                    Some(name) => (true, format!("--{name}")),
                    None => (false, word.to_owned()),
                };
                let name = word.split(['[', '=']).next().unwrap();
                if name == "-NUM" {
                    continue;
                }
                if negatable {
                    options.push(format!("--no-{}", &name[2..]));
                }
                options.push(name.to_owned());
            }
        }
        options
    }

    /// Fails naming every one of `options` that `table` does not know.
    pub(super) fn assert_knows(table: &Program, options: &[String]) {
        let unknown: Vec<&String> = options.iter().filter(|o| !table.knows(o)).collect();
        assert!(
            unknown.is_empty(),
            "{} options missing from its table: {unknown:?}",
            table.name
        );
    }

    pub(super) fn argv(command: &str) -> Vec<String> {
        shell_words::split(command).unwrap()
    }

    fn check_with(command: &str, rg_config: Option<&str>) -> Result<Vec<String>, Unchecked> {
        checked(&argv(command), rg_config.map(|text| Ok(text.to_owned()))).map(|c| c.argv)
    }

    #[test]
    fn a_command_that_only_reads_passes_as_it_is() {
        for command in [
            "rg -e foo",
            "rg -c foo",
            "fd -e rs",
            "git -C sub grep -n foo",
            "ls -l src",
        ] {
            assert_eq!(check_with(command, None), Ok(argv(command)), "{command}");
        }
    }

    fn side_effect(program: &'static str, option: &str, changes_files: bool) -> Unchecked {
        Unchecked::SideEffect(SideEffect {
            program: program.to_owned(),
            option: option.to_owned(),
            changes_files,
        })
    }

    #[test]
    fn a_command_delta_tui_cannot_be_sure_only_reads_fails() {
        for (command, why) in [
            ("vim foo", Unchecked::Program),
            ("git commit", Unchecked::Subcommand),
            ("git --version", Unchecked::Subcommand),
            (
                "rg --frob foo",
                Unchecked::UnknownOption {
                    program: "rg".to_owned(),
                    option: "--frob".to_owned(),
                },
            ),
            ("fd -x rm", side_effect("fd", "-x", false)),
            ("find . -delete", side_effect("find", "-delete", true)),
            (
                "git -c core.pager=x grep foo",
                side_effect("git", "-c", false),
            ),
            (
                "git --paginate grep -O foo",
                side_effect("git", "--paginate", false),
            ),
            ("git grep -Ovim foo", side_effect("git grep", "-O", false)),
            (
                "rg -A",
                Unchecked::Wrong("rg's -A needs a value".to_owned()),
            ),
            (
                "rg --hidden=x foo",
                Unchecked::Wrong("rg's --hidden takes no value".to_owned()),
            ),
        ] {
            assert_eq!(check_with(command, None), Err(why), "{command}");
        }
    }

    #[test]
    fn the_programs_modelled_are_listed_as_a_sentence_lists_them() {
        assert_eq!(modelled(), "rg, grep, git, fd, find and ls");
        assert_eq!(
            git_subcommands(),
            "grep, ls-files, diff, log, show, status, blame, shortlog, reflog and describe"
        );
    }

    /// grep's and git grep's match rows without line numbers have no line to preview or open at,
    /// so `-n` is added to what runs, where it is an option of grep's or git grep's own: before
    /// any `--` and the pattern.
    #[test]
    fn a_grep_printing_matches_without_line_numbers_runs_with_them() {
        for (command, runs) in [
            ("git grep foo", "git grep -n foo"),
            ("git grep -i foo", "git grep -n -i foo"),
            (
                "git -C sub grep foo -- src",
                "git -C sub grep -n foo -- src",
            ),
            (
                "git grep -e foo --and -e bar",
                "git grep -n -e foo --and -e bar",
            ),
            ("git grep -C3 foo HEAD~1", "git grep -n -C3 foo HEAD~1"),
            ("grep -r foo .", "grep -n -r foo ."),
            ("grep -ri -- -foo .", "grep -n -ri -- -foo ."),
            ("grep foo a b", "grep -n foo a b"),
        ] {
            assert_eq!(check_with(command, None), Ok(argv(runs)), "{command}");
        }
    }

    /// A grep or git grep already given line numbers, or printing no match rows, runs as it is.
    #[test]
    fn a_grep_with_line_numbers_or_without_match_rows_runs_as_it_is() {
        for command in [
            "git grep -n foo",
            "git grep -in foo",
            "git grep -n5 foo",
            "git grep --line-number foo",
            "git grep --line foo",
            "git grep --no-line-number foo",
            "git grep -l foo",
            "git grep -L foo",
            "git grep --name-only foo",
            "git grep --files-with-matches foo",
            "git grep -c foo",
            "git grep --count foo",
            "git grep -q foo",
            "grep -rn foo .",
            "grep -r --line-number foo .",
            "grep -rl foo .",
            "grep -rL foo .",
            "grep -r --files-with-matches foo .",
            "grep -rc foo .",
            "grep -r --count foo .",
            "grep -rq foo .",
            // Rows without file names.
            "grep foo a",
            "rg foo",
            "git ls-files",
        ] {
            assert_eq!(check_with(command, None), Ok(argv(command)), "{command}");
        }
    }

    /// The model is of what runs, so its pattern is where the pattern is in that argv.
    #[test]
    fn the_model_of_a_grep_given_line_numbers_is_of_what_runs() {
        let checked = checked(&argv("git grep foo"), None).unwrap();
        assert_eq!(checked.model.pattern, Some(3));
        assert_eq!(checked.argv[3], "foo");
    }

    #[test]
    fn rgs_config_is_checked_and_given_in_the_argv() {
        let config = "--smart-case\n  # a comment\n\n  --hidden  \n";
        assert_eq!(
            check_with("rg -e foo", Some(config)),
            Ok(argv("rg --no-config --smart-case --hidden -e foo"))
        );
        assert_eq!(
            check_with("rg -e foo", Some("--pre=sh\n")),
            Err(Unchecked::Config(
                "rg's config gives --pre=sh, which runs other commands".to_owned()
            ))
        );
        assert_eq!(
            check_with("rg -e foo", Some("--frob\n")),
            Err(Unchecked::Config(
                "rg's config gives --frob, which delta tui doesn't know".to_owned()
            ))
        );
        assert_eq!(
            check_with("rg --no-config foo", Some("--pre=sh\n")),
            Ok(argv("rg --no-config foo"))
        );
        assert_eq!(
            checked(
                &argv("rg foo"),
                Some(Err("couldn't read rg's config x: gone".to_owned()))
            ),
            Err(Unchecked::Unread(
                "couldn't read rg's config x: gone".to_owned()
            ))
        );
        // Only rg reads it.
        assert_eq!(check_with("fd foo", Some("--pre=sh\n")), Ok(argv("fd foo")));
    }

    /// An option at the end of rg's config that takes a value takes the line's first word.
    #[test]
    fn rgs_config_ending_in_an_option_that_runs_a_command_fails() {
        for option in ["--pre", "--hostname-bin"] {
            let result = check_with("rg sh foo", Some(&format!("{option}\n")));
            assert!(result.is_err(), "{option}: {result:?}");
        }
    }

    #[test]
    fn other_programs_are_not_modelled() {
        assert_eq!(model_of("vim foo"), None);
        assert_eq!(model_of("git commit"), None);
        assert_eq!(model_of("git -C sub push -f"), None);
    }

    #[test]
    fn a_program_is_matched_by_its_file_name() {
        assert_eq!(ok("/usr/bin/rg foo"), printing(Output::Matches, Some(1)));
    }

    #[test]
    fn a_file_of_the_project_named_like_a_program_is_not_modelled() {
        for command in [
            "./rg foo",
            "./ls.sh",
            "scripts/find.py .",
            "bin/fd x",
            "./git.sh grep x",
        ] {
            assert_eq!(model_of(command), None, "{command}");
        }
    }
}
