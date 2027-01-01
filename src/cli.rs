use std::{ffi::OsString, path::PathBuf};

use clap::{FromArgMatches, Parser, Subcommand, error::ErrorKind};

#[derive(Default, Debug, Parser)]
#[command(name = "gitu")]
#[command(flatten_help = true)]
pub struct Args {
    /// The directory delta tui was started in, where a search command given to it runs: the
    /// current directory if not given. Not a command-line option.
    #[arg(skip)]
    pub dir: Option<PathBuf>,
    #[command(subcommand)]
    pub command: Option<Commands>,

    /// Open a file directly in the file view.
    pub file: Option<PathBuf>,

    /// A command whose output lines search opens over: `delta tui -- <command>`, or a command
    /// line given as one argument, which may be a pipeline: `delta tui -- 'rg foo | sort'`.
    #[arg(last = true)]
    pub search: Vec<String>,

    /// Open the pipeline app with this name, such as files or search, alone: closing it quits.
    #[clap(long, conflicts_with_all = ["file", "search"])]
    pub app: Option<String>,

    /// Jump to this 1-based line number when opening a file directly in the file view.
    #[clap(long)]
    pub line: Option<u32>,

    /// Project root directory for workspace threads when opening a file outside a git repository.
    #[clap(long)]
    pub root: Option<PathBuf>,

    /// Send keys on startup (eg: `delta tui -k ll`).
    ///     It is possible to send:
    ///     - single char-keys: a, b, c, ...
    ///     - special keys: <backspace>, <enter>, <up>, <tab>, <delete>, <esc>, ...
    ///     - modifiers: <ctrl+a>, <ctrl+shift+alt+a>, <shift+delete>
    #[clap(short, long, verbatim_doc_comment)]
    pub keys: Option<String>,

    /// Print one frame and exit. Useful for debugging.
    #[clap(long, action)]
    pub print: bool,

    /// Paging a patch piped to delta tui, as git's pager, print it and exit if it
    /// fits on one screen, as less's --quit-if-one-screen.
    #[clap(long, action)]
    pub quit_if_one_screen: bool,

    /// Enable logging to 'delta-tui.log'
    #[clap(long, action)]
    pub log: bool,

    /// Show external command output in the message area.
    #[clap(long, action)]
    pub debug: bool,

    #[clap(long, action)]
    /// Print version
    pub version: bool,

    /// Print instructions for an AI agent on helping a person use delta and delta tui: what they
    /// can do, setting them up and configuring them, and reviewing code with the person, as a
    /// skill: markdown with YAML front matter, which can be saved as a SKILL.md.
    #[clap(long, action)]
    pub agent_instructions: bool,

    /// Print a diagram of the states a PR's reviews go through, locally and on GitHub, in the
    /// format given: d2, to be laid out by d2's TALA engine.
    #[clap(long, value_enum, value_name = "FORMAT")]
    pub pr_state_machine_diagram: Option<DiagramFormat>,

    /// Print every setting the TUI takes from git config's [delta] section, with what it does
    /// and its value here, as git config (the default), or as JSON with `--show-config=json`.
    /// What is wrong with the config, as the TUI says when it starts, goes to stderr, with exit
    /// status 1.
    #[clap(
        long,
        value_enum,
        value_name = "FORMAT",
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "text"
    )]
    pub show_config: Option<ConfigFormat>,

    /// Config file to use
    #[clap(short, long)]
    pub config: Option<PathBuf>,

    /// Print the settings in git config's old [delta-tui] sections as they go in [delta], and
    /// exit. This option is temporary and will be removed.
    #[clap(long, action)]
    pub migrate_old_config: bool,
}

/// `args` parsed by `command`, which is [`Args::command`](clap::CommandFactory::command), changed
/// as the caller likes, with `-h` and `--help` listing the settings the TUI takes from git config
/// after the options. Making the list takes milliseconds, so it is made only when help is printed.
pub fn try_parse_with(
    command: clap::Command,
    args: impl IntoIterator<Item = impl Into<OsString> + Clone>,
) -> Result<Args, clap::Error> {
    let args: Vec<OsString> = args.into_iter().map(Into::into).collect();
    // Parsing builds a command, and a built command has decided whether `--help` says more than
    // `-h`, so the list is added to a copy not yet built.
    match command.clone().try_get_matches_from(&args) {
        Ok(matches) => Args::from_arg_matches(&matches).map(|mut parsed| {
            if let Some(command) = &mut parsed.command {
                command.keep_leading_dashes(&args);
            }
            parsed
        }),
        Err(error) if error.kind() == ErrorKind::DisplayHelp => Err(command
            .after_help(crate::show_config::short_help())
            .after_long_help(crate::show_config::long_help())
            .try_get_matches_from(args)
            .expect_err("help is asked for")),
        Err(error) => Err(error),
    }
}

#[derive(Debug, Subcommand)]
pub enum Commands {
    Show {
        reference: String,
    },
    /// Interactively rebase onto <upstream>, editing the instruction list in delta tui.
    Rebase {
        upstream: String,
    },
    /// Edit a `git rebase -i` instruction list, for use as GIT_SEQUENCE_EDITOR:
    ///     GIT_SEQUENCE_EDITOR='delta tui sequence-editor' git rebase -i <upstream>
    #[clap(verbatim_doc_comment)]
    SequenceEditor {
        file: PathBuf,
    },
    Blame {
        file: String,
        #[clap(short, long)]
        rev: Option<String>,
    },
    /// Read and write line-anchored comment threads on workspace files or a PR, for scripts and
    /// agents. Pass --workspace or --root <dir> to target workspace files, or --head/--base (or
    /// neither, inside a git repo) to target the current branch's PR.
    Threads {
        #[command(subcommand)]
        command: ThreadsCommand,
    },
    /// Review operations (checkpoints, walkthroughs, and syncing with a GitHub PR).
    Review {
        #[command(subcommand)]
        command: ReviewCommand,
    },
    /// Be an agent whose sessions can be open in a terminal, for the setting `agent`, as in
    /// `agent = claude delta tui acp claude`.
    ///
    /// It speaks the Agent Client Protocol on stdin and stdout. A message to a session that is open
    /// in a terminal is sent there, and the answer read from its transcript. Any other is answered
    /// by the agent's own ACP command, which is given after `--` if it is not the usual one.
    Acp {
        agent: crate::open_session::Agent,
        #[arg(last = true)]
        command: Vec<String>,
    },
    /// List the sessions of the agents in the setting `agent`, and a new one of each, as lines of
    /// JSON, for the pipeline app `sessions`, which chooses the one a message is sent to.
    Sessions {
        /// Print only the id of the session of Claude Code, Antigravity or Codex that this command
        /// is run in, or fail if it is run in none.
        #[clap(long)]
        current: bool,
    },
    /// Send the message on stdin to a session of an agent in the setting `agent`, as delta tui does,
    /// and print what comes of it, for other programs.
    ///
    /// It prints lines of JSON as they come, each with a `type`: `session`, with the `session` it
    /// is in; `waiting`, while the session answers another message; `progress`, with all the agent
    /// is saying now as `body`; and last `reply` or `failed`, with it or why as `body`. It fails if
    /// there is no reply. An agent that isn't open elsewhere works in the current directory.
    Send {
        /// The agent's name.
        agent: String,
        /// The id of the session, or a new one if none is given.
        #[clap(long)]
        session: Option<String>,
    },
    /// Search with rg: `delta tui rg <pattern>` opens search with this command.
    #[command(disable_help_flag = true)]
    Rg {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Search with git grep: `delta tui git grep <pattern>` opens search with this command.
    #[command(disable_help_flag = true)]
    Git {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Search with grep: `delta tui grep -rn <pattern> .` opens search with this command.
    #[command(disable_help_flag = true)]
    Grep {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Find files with fd: `delta tui fd <pattern>` opens search with this command.
    #[command(disable_help_flag = true)]
    Fd {
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
}

/// What delta tui runs in its place, as if it were not there (see [`Args::runs_itself`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PassThrough {
    /// A program and its arguments.
    Command(Vec<String>),
    /// A command line, run by the user's shell.
    Line(String),
}

impl PassThrough {
    /// The process that runs it, where `shell` is the user's shell (`$SHELL`), or what is wrong.
    pub(crate) fn process(&self, shell: Option<OsString>) -> Result<std::process::Command, String> {
        match self {
            PassThrough::Command(argv) => {
                let mut process = std::process::Command::new(&argv[0]);
                process.args(&argv[1..]);
                Ok(process)
            }
            PassThrough::Line(line) => {
                let shell = shell.filter(|shell| !shell.is_empty()).ok_or_else(|| {
                    format!("Couldn't run {line}: SHELL is not set. Set it to your shell")
                })?;
                let mut process = std::process::Command::new(shell);
                process.arg("-c").arg(line);
                Ok(process)
            }
        }
    }
}

impl Args {
    /// The command line search runs, given after `--` or as a search subcommand, or what is
    /// wrong with it.
    pub(crate) fn search_command(&self) -> Option<Result<String, String>> {
        if let Some(line) = self.given_line() {
            return Some(Ok(line.to_owned()));
        }
        if !self.search.is_empty() {
            return Some(Ok(crate::pipeline_app::line::join(&self.search)));
        }
        self.command.as_ref().and_then(Commands::search_command)
    }

    /// The command line given as one argument after `--`, as in `delta tui -- 'rg foo | sort'`,
    /// read as a pipeline app's line is; more arguments are a command's words.
    fn given_line(&self) -> Option<&str> {
        match self.search.as_slice() {
            [line] => Some(line),
            _ => None,
        }
    }

    /// The search command given, as `delta tui rg …`, `delta tui -- <command>` and the like, to run
    /// as it is, as if delta tui were not there: when stdin or stdout is not a terminal, so that it
    /// reads, writes and exits as it would; when delta tui knows it prints something other than
    /// paths or search results, such as its help or counts; and when delta tui can't be sure it
    /// only reads (see [`crate::command_models::check`]), as a pipeline app runs only commands it
    /// knows only read. So an alias such as `rg='delta tui rg'` changes only what rg does in a
    /// terminal when it lists rows. A command line given as one argument runs as the user's shell
    /// runs it: here when stdin or stdout is not a terminal, and otherwise as
    /// [`Args::line_runs_itself`] decides, once the config, which has the command models, is read.
    pub fn runs_itself(
        &self,
        stdin_is_terminal: bool,
        stdout_is_terminal: bool,
    ) -> Option<PassThrough> {
        if let Some(line) = self.given_line() {
            return (!stdin_is_terminal || !stdout_is_terminal)
                .then(|| PassThrough::Line(line.to_owned()));
        }
        let argv = match self.command.as_ref() {
            _ if !self.search.is_empty() => self.search.clone(),
            // A command delta tui refuses, as `git log`, is not run.
            Some(command) if command.search_command()?.is_ok() => command.argv()?,
            _ => return None,
        };
        let lists_rows = || {
            crate::command_models::check(&argv)
                .is_ok_and(|checked| checked.model.output != crate::command_models::Output::NotRows)
        };
        (!stdin_is_terminal || !stdout_is_terminal || !lists_rows())
            .then_some(PassThrough::Command(argv))
    }

    /// The command line given as one argument, to run as the user's shell runs it, in a
    /// terminal, if a pipeline app won't run it live with `models`, the command models written as
    /// config, or it prints something other than rows, as [`Args::runs_itself`] decides for a
    /// command given as words.
    pub(crate) fn line_runs_itself(
        &self,
        models: &crate::command_models::CommandModels,
    ) -> Option<PassThrough> {
        let line = self.given_line()?;
        let lists_rows = crate::pipeline_app::line::parse(line)
            .ok()
            .and_then(|parsed| {
                crate::pipeline_app::run::live(&parsed, "", false, models)
                    .ok()
                    .flatten()
            })
            .and_then(|job| job.model)
            .is_some_and(|model| model.output != crate::command_models::Output::NotRows);
        (!lists_rows).then(|| PassThrough::Line(line.to_owned()))
    }

    /// Whether delta tui opens a pipeline app: over a search command, or one named with --app.
    pub(crate) fn opens_pipeline_app(&self) -> bool {
        self.search_command().is_some() || self.app.is_some()
    }
}

impl Commands {
    /// Put back the `--` that clap drops when it comes first among a search subcommand's
    /// arguments, as in `delta tui rg -- -c`, where it says that `-c` is the pattern: `args`,
    /// the command line parsed, ends with the subcommand's name, `--`, then its arguments.
    fn keep_leading_dashes(&mut self, args: &[OsString]) {
        let (Commands::Rg { args: kept }
        | Commands::Git { args: kept }
        | Commands::Grep { args: kept }
        | Commands::Fd { args: kept }) = self
        else {
            return;
        };
        let dropped = args.len() > kept.len()
            && args[args.len() - kept.len() - 1] == "--"
            && args[args.len() - kept.len()..]
                .iter()
                .zip(kept.iter())
                .all(|(arg, kept)| arg == kept.as_str());
        if dropped {
            kept.insert(0, "--".to_owned());
        }
    }

    /// The command line of a search subcommand, `rg …`, `git …`, `grep …` or `fd …`.
    fn argv(&self) -> Option<Vec<String>> {
        let (program, args) = match self {
            Commands::Rg { args } => ("rg", args),
            Commands::Git { args } => ("git", args),
            Commands::Grep { args } => ("grep", args),
            Commands::Fd { args } => ("fd", args),
            _ => return None,
        };
        Some(
            std::iter::once(program.to_owned())
                .chain(args.iter().cloned())
                .collect(),
        )
    }

    /// The command line search runs, if this is a command search runs, or what is wrong with it.
    pub(crate) fn search_command(&self) -> Option<Result<String, String>> {
        let argv = self.argv()?;
        if argv[0] == "git" && argv.get(1).map(String::as_str) != Some("grep") {
            return Some(Err(
                "delta tui git runs only git grep: run delta tui git grep <pattern>".to_owned(),
            ));
        }
        Some(Ok(crate::pipeline_app::line::join(argv)))
    }
}

/// The side of a PR's diff a line is on: the new file's, or the old file's, for a removed line.
#[derive(Clone, Copy, Debug, clap::ValueEnum)]
pub enum ReviewSide {
    New,
    Old,
}

/// The formats `--show-config` can print.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum ConfigFormat {
    Text,
    Json,
}

/// The formats `--pr-state-machine-diagram` can print.
#[derive(Clone, Copy, Debug, clap::ValueEnum)]
pub enum DiagramFormat {
    D2,
}

#[derive(Debug, Subcommand)]
pub enum ThreadsCommand {
    /// Edit a comment, with its new text read from stdin: a local comment, or your own comment in
    /// a review on GitHub, which is edited there and fetched again.
    Edit {
        /// The comment's id, as `delta tui threads show` prints it.
        comment: String,
        /// Change it although it is in a submitted review on GitHub, which others see.
        #[clap(long)]
        publish: bool,
        /// Target the current git worktree's workspace threads.
        #[clap(long, conflicts_with_all = ["root", "head", "base"])]
        workspace: bool,
        /// Target workspace threads for the given project root directory (works outside git).
        #[clap(long, conflicts_with_all = ["head", "base"])]
        root: Option<PathBuf>,
        #[clap(long)]
        head: Option<String>,
        #[clap(long)]
        base: Option<String>,
    },
    /// Delete a local comment, or your own reply in a review on GitHub. A thread's first comment
    /// can't be deleted while the thread has replies.
    Delete {
        /// The comment's id, as `delta tui threads show` prints it.
        comment: String,
        /// Delete it although it is in a submitted review on GitHub, which others see.
        #[clap(long)]
        publish: bool,
        /// Target the current git worktree's workspace threads.
        #[clap(long, conflicts_with_all = ["root", "head", "base"])]
        workspace: bool,
        /// Target workspace threads for the given project root directory (works outside git).
        #[clap(long, conflicts_with_all = ["head", "base"])]
        root: Option<PathBuf>,
        #[clap(long)]
        head: Option<String>,
        #[clap(long)]
        base: Option<String>,
    },
    /// Print threads as markdown: each thread's file and line, the lines it is on, and its
    /// comments, with their ids.
    Show {
        /// Print workspace threads as JSON: each thread's id, file, the line it is on now (`null`
        /// once it has gone), what an agent is doing about it (`agent`: a message `waiting` for an
        /// agent, or an agent `working` on one, with when it was `active` last and its
        /// `progress`), and comments, with whether each is an agent's progress. The format may
        /// change between versions.
        #[clap(long)]
        json: bool,
        /// Target the current git worktree's workspace threads.
        #[clap(long, conflicts_with_all = ["root", "head", "base"])]
        workspace: bool,
        /// Target workspace threads for the given project root directory (works outside git).
        #[clap(long, conflicts_with_all = ["head", "base"])]
        root: Option<PathBuf>,
        #[clap(long)]
        head: Option<String>,
        #[clap(long)]
        base: Option<String>,
    },
    /// Comment on a line, a file, or the whole review/workspace, with the comment read from stdin.
    Comment {
        /// The file's path, relative to the project root / repository root. Omit to create a
        /// whole-review (or whole-workspace) local-only thread.
        #[clap(long)]
        path: Option<String>,
        /// Comment on the PR's GitHub description instead of a file (always local-only).
        #[clap(long, conflicts_with_all = ["path", "commit", "workspace", "root"])]
        pr_body: bool,
        /// Comment on a commit (by OID or git revision; always local-only in workspace threads).
        #[clap(long, conflicts_with_all = ["path", "pr_body", "line", "head", "base", "draft"])]
        commit: Option<String>,
        /// The line number (1-based). Omit to create a file-scoped (or whole-description) thread.
        #[clap(long)]
        line: Option<u32>,
        #[clap(long, value_enum, default_value_t = ReviewSide::New)]
        side: ReviewSide,
        /// The name of the agent writing the comment, shown with it.
        #[clap(long)]
        agent: Option<String>,
        /// Where the agent runs, such as its tmux pane, for `{agent-session}`.
        #[clap(long, requires = "agent")]
        agent_session: Option<String>,
        /// Make the comment local-only: sync never posts it to GitHub.
        #[clap(long, conflicts_with = "draft")]
        local: bool,
        /// Put the comment in your PR draft review, which sync posts to GitHub.
        #[clap(long)]
        draft: bool,
        /// Then send an agent a message asking it to respond to the thread, as saving a comment
        /// with a message does in delta tui. The comment is local-only unless `--draft` is given.
        /// The message waits for `threads listen`: no agent is started.
        #[clap(long)]
        message: bool,
        /// Target the current git worktree's workspace threads.
        #[clap(long, conflicts_with_all = ["root", "head", "base"])]
        workspace: bool,
        /// Target workspace threads for the given project root directory (works outside git).
        #[clap(long, conflicts_with_all = ["head", "base"])]
        root: Option<PathBuf>,
        #[clap(long)]
        head: Option<String>,
        #[clap(long)]
        base: Option<String>,
    },
    /// Import threads as JSON from stdin into workspace threads (default) or a PR (when
    /// --head/--base is given). Re-importing with the same ids updates without duplicating.
    Import {
        /// Default file path (relative to the project root) for threads that omit `path`.
        #[clap(long)]
        path: Option<String>,
        /// Target the current git worktree's workspace threads.
        #[clap(long, conflicts_with_all = ["root", "head", "base"])]
        workspace: bool,
        /// Target workspace threads for the given project root directory (works outside git).
        #[clap(long, conflicts_with_all = ["head", "base"])]
        root: Option<PathBuf>,
        #[clap(long)]
        head: Option<String>,
        #[clap(long)]
        base: Option<String>,
    },
    /// Reply to a thread, with the reply read from stdin.
    Reply {
        /// The thread's id, as `delta tui threads show` prints it. With none, the reply answers
        /// the latest message about the whole PR or workspace, and shows in the bottom bar.
        thread: Option<String>,
        /// The name of the agent writing the reply, shown with it.
        #[clap(long)]
        agent: Option<String>,
        /// Where the agent runs, such as its tmux pane, for `{agent-session}`.
        #[clap(long, requires = "agent")]
        agent_session: Option<String>,
        /// Make the reply local-only: sync never posts it to GitHub.
        #[clap(long, conflicts_with = "draft")]
        local: bool,
        /// Put the reply in your PR draft review, which sync posts to GitHub.
        #[clap(long)]
        draft: bool,
        /// Then send an agent a message asking it to respond to the thread, as saving a reply
        /// with a message does in delta tui. The reply is local-only unless `--draft` is given.
        /// The message waits for `threads listen`: no agent is started.
        #[clap(long)]
        message: bool,
        /// Target the current git worktree's workspace threads.
        #[clap(long, conflicts_with_all = ["root", "head", "base"])]
        workspace: bool,
        /// Target workspace threads for the given project root directory (works outside git).
        #[clap(long, conflicts_with_all = ["head", "base"])]
        root: Option<PathBuf>,
        #[clap(long)]
        head: Option<String>,
        #[clap(long)]
        base: Option<String>,
    },
    /// Show an agent's progress, read from stdin: on a thread as its unfinished comment there, or,
    /// with no thread, on a message about the whole PR or workspace in the bottom bar. Each
    /// progress replaces the last, and the agent's reply replaces it.
    Progress {
        /// The thread's id, as `delta tui threads show` prints it.
        thread: Option<String>,
        /// Clear the progress on a message about the whole PR or workspace from the bottom bar.
        #[clap(long, conflicts_with = "thread")]
        done: bool,
        /// The name of the agent writing the progress, shown with it.
        #[clap(long)]
        agent: Option<String>,
        /// Where the agent runs, such as its tmux pane, for `{agent-session}`.
        #[clap(long, requires = "agent")]
        agent_session: Option<String>,
        /// Target the current git worktree's workspace threads.
        #[clap(long, conflicts_with_all = ["root", "head", "base"])]
        workspace: bool,
        /// Target workspace threads for the given project root directory (works outside git).
        #[clap(long, conflicts_with_all = ["head", "base"])]
        root: Option<PathBuf>,
        #[clap(long)]
        head: Option<String>,
        #[clap(long)]
        base: Option<String>,
    },
    /// Wait for messages to agents, which the person sends in delta tui with `@`, print them, and
    /// exit. Each message is printed once, to the agent it is for.
    Listen {
        /// The name of the agent listening, which no other agent listening here can have. delta tui
        /// shows it.
        #[clap(long)]
        agent: Option<String>,
        /// The id of the agent session you are, which the person chooses to send you a message.
        /// Needed where delta can't find it, as it does for Claude Code, Antigravity and Codex.
        #[clap(long)]
        agent_session: Option<String>,
        /// Listen only to the current git worktree's workspace threads.
        #[clap(long, conflicts_with_all = ["root", "head", "base"])]
        workspace: bool,
        /// Listen only to workspace threads for the given project root directory (works outside
        /// git).
        #[clap(long, conflicts_with_all = ["head", "base"])]
        root: Option<PathBuf>,
        #[clap(long)]
        head: Option<String>,
        #[clap(long)]
        base: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
pub enum ReviewCommand {
    /// Copy the reviews of the branch's GitHub PR, as you see them, into the local PR, replacing
    /// the copy fetched before. Local comments, draft or local-only, are not changed.
    Fetch {
        #[clap(long)]
        head: Option<String>,
        #[clap(long)]
        base: Option<String>,
    },
    /// Sync reviews with GitHub: copy GitHub's reviews into the local PR, and add every draft
    /// comment to your pending review there. With no draft comments, it only copies GitHub's
    /// reviews. Local-only comments are never posted. It never pushes or pulls: the branch must be
    /// where GitHub has it, and otherwise it says which command makes them agree.
    Sync {
        /// Create a draft PR on GitHub if the branch has none. A PR makes the branch visible to
        /// everyone who can see the repository.
        #[clap(long)]
        create_pr: bool,
        #[clap(long)]
        head: Option<String>,
        #[clap(long)]
        base: Option<String>,
    },
    /// Move a local comment to local-only, which sync never posts, or to your draft review, which
    /// sync posts to GitHub.
    Move {
        /// The comment's id, as `delta tui threads show` prints it.
        comment: String,
        /// Move it to local-only.
        #[clap(long, conflicts_with = "draft", required_unless_present = "draft")]
        local: bool,
        /// Move it to your draft review, which is started if you have none.
        #[clap(long)]
        draft: bool,
        #[clap(long)]
        head: Option<String>,
        #[clap(long)]
        base: Option<String>,
    },
    /// Manage guided walkthrough chapters on the review.
    Walkthrough {
        #[clap(subcommand)]
        command: WalkthroughCommand,
    },
    /// Report live progress on the review (e.g. while writing a review or walkthrough), or clear
    /// it with --done. Reads stdin when no message is given.
    Progress {
        /// Progress text; reads stdin when omitted.
        #[clap(conflicts_with = "done")]
        message: Option<String>,
        /// Mark the active progress done and clear the status bar.
        #[clap(long)]
        done: bool,
        /// The name of the agent reporting progress.
        #[clap(long)]
        agent: Option<String>,
        #[clap(long)]
        head: Option<String>,
        #[clap(long)]
        base: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
pub enum WalkthroughCommand {
    /// Validate a walkthrough JSON manifest (from stdin or --file) and attach it as a chapter.
    /// Every +/- line in the commit range must be covered exactly once.
    Set {
        /// Cover changes since this revision (`<rev>..HEAD`).
        #[clap(long)]
        from: Option<String>,
        /// Read the manifest JSON from this file instead of stdin.
        #[clap(long)]
        file: Option<String>,
        /// Overwrite an existing chapter for the exact same commit range (preserving its id and
        /// comments).
        #[clap(long)]
        replace: bool,
        /// The name of the agent that wrote this walkthrough.
        #[clap(long)]
        agent: Option<String>,
        #[clap(long)]
        head: Option<String>,
        #[clap(long)]
        base: Option<String>,
    },
    /// Print the PR's walkthrough chapters.
    Show {
        #[clap(long)]
        head: Option<String>,
        #[clap(long)]
        base: Option<String>,
    },
    /// Remove all walkthrough chapters, or one chapter by --id.
    Clear {
        /// Remove only the chapter with this id.
        #[clap(long)]
        id: Option<String>,
        #[clap(long)]
        head: Option<String>,
        #[clap(long)]
        base: Option<String>,
    },
}

#[cfg(test)]
mod tests {
    use super::{Args, PassThrough};
    use clap::{CommandFactory, Parser};

    /// `delta tui <args>`, parsed.
    fn parsed(args: &[&str]) -> Args {
        crate::cli::try_parse_with(
            Args::command(),
            std::iter::once("gitu").chain(args.iter().copied()),
        )
        .unwrap()
    }

    /// What `delta tui <args>` runs itself, as if delta tui were not there, given whether stdin
    /// and stdout are terminals.
    fn runs_itself(args: &[&str], stdin: bool, stdout: bool) -> Option<PassThrough> {
        parsed(args).runs_itself(stdin, stdout)
    }

    fn argv(words: &[&str]) -> Option<PassThrough> {
        Some(PassThrough::Command(
            words.iter().map(|word| (*word).to_owned()).collect(),
        ))
    }

    fn line(line: &str) -> Option<PassThrough> {
        Some(PassThrough::Line(line.to_owned()))
    }

    /// The command models delta tui ships.
    fn shipped_models() -> crate::command_models::CommandModels {
        crate::command_models::CommandModels::of(
            &crate::config::Config::default().general.command_models,
        )
        .0
    }

    /// A command line given as one argument after `--`, whose output is redirected or whose
    /// input is piped, runs as the user's shell runs it, so that `delta tui -- 'a | b'` in a
    /// script does what the shell would. In a terminal, what runs it is decided once the models
    /// written as config are read.
    #[test]
    fn a_command_line_given_not_in_a_terminal_runs_in_the_shell() {
        for (stdin, stdout) in [(true, false), (false, true), (false, false)] {
            assert_eq!(
                runs_itself(&["--", "rg foo | sort"], stdin, stdout),
                line("rg foo | sort")
            );
            assert_eq!(runs_itself(&["--", "ls"], stdin, stdout), line("ls"));
        }
        assert_eq!(runs_itself(&["--", "rg foo | sort"], true, true), None);
    }

    /// In a terminal, a command line given that a pipeline app won't run live, or that prints
    /// something other than rows, runs as the user's shell runs it, as a command given as words
    /// does.
    #[test]
    fn a_command_line_given_that_a_pipeline_app_wont_run_runs_in_the_shell() {
        let models = shipped_models();
        for given in [
            "fd | sort -r",
            "rg foo | cut -c1-40",
            "fd | delta filter a",
            "ls 'a b'",
        ] {
            assert_eq!(
                parsed(&["--", given]).line_runs_itself(&models),
                None,
                "{given}"
            );
        }
        for given in [
            "fd | xargs rm",
            "rg foo > out",
            "rg -c foo | sort",
            "fd | sort -o out",
            "rg 'foo",
            "delta filter a",
        ] {
            assert_eq!(
                parsed(&["--", given]).line_runs_itself(&models),
                line(given),
                "{given}"
            );
        }
        // A command given as words is decided by `runs_itself` alone.
        assert_eq!(parsed(&["--", "ls", "a"]).line_runs_itself(&models), None);
        assert_eq!(parsed(&["rg", "foo"]).line_runs_itself(&models), None);
    }

    /// A command line runs as `$SHELL -c <line>`; with no SHELL, it doesn't run.
    #[test]
    fn a_command_line_runs_in_the_users_shell() {
        let process = PassThrough::Line("rg foo | sort".to_owned())
            .process(Some("/bin/zsh".into()))
            .unwrap();
        assert_eq!(process.get_program(), "/bin/zsh");
        assert_eq!(
            process.get_args().collect::<Vec<_>>(),
            ["-c", "rg foo | sort"]
        );
        assert_eq!(
            PassThrough::Line("rg foo | sort".to_owned())
                .process(None)
                .unwrap_err(),
            "Couldn't run rg foo | sort: SHELL is not set. Set it to your shell"
        );
    }

    /// A search command whose output is redirected, or whose input is piped, runs as it would
    /// without delta tui: an alias such as `rg='delta tui rg'` changes only what is drawn in a
    /// terminal.
    #[test]
    fn a_search_command_not_in_a_terminal_runs_itself() {
        for (stdin, stdout) in [(true, false), (false, true), (false, false)] {
            assert_eq!(
                runs_itself(&["rg", "-n", "x"], stdin, stdout),
                argv(&["rg", "-n", "x"])
            );
            assert_eq!(runs_itself(&["fd", "x"], stdin, stdout), argv(&["fd", "x"]));
            assert_eq!(
                runs_itself(&["grep", "-rn", "x", "."], stdin, stdout),
                argv(&["grep", "-rn", "x", "."])
            );
            assert_eq!(
                runs_itself(&["git", "grep", "x"], stdin, stdout),
                argv(&["git", "grep", "x"])
            );
            assert_eq!(
                runs_itself(&["--", "ls", "-l"], stdin, stdout),
                argv(&["ls", "-l"])
            );
        }
        assert_eq!(runs_itself(&["rg", "x"], true, true), None);
        assert_eq!(runs_itself(&["--", "ls"], true, true), None);
        // A `--` among the arguments, first or later, is kept.
        assert_eq!(
            runs_itself(&["rg", "--", "-c"], false, false),
            argv(&["rg", "--", "-c"])
        );
        assert_eq!(
            runs_itself(&["rg", "-n", "--", "-c"], false, false),
            argv(&["rg", "-n", "--", "-c"])
        );
    }

    /// In a terminal, a command that prints something other than rows, such as its help, or that
    /// delta tui can't be sure only reads, runs as it is, as a pipeline app runs only commands it
    /// knows only read: an alias such as `fd='delta tui fd'` still gives fd's help, and `fd -x`
    /// runs.
    #[test]
    fn a_command_that_prints_no_rows_or_may_do_more_than_read_runs_itself() {
        for args in [
            &["rg", "--help"][..],
            &["rg", "-c", "x"],
            &["fd", "-x", "rm"],
            &["rg", "--no-such-option", "x"],
            &["--", "sh", "-c", "echo x"],
            &["--", "touch", "x"],
        ] {
            let command = args.strip_prefix(&["--"][..]).unwrap_or(args);
            assert_eq!(runs_itself(args, true, true), argv(command), "{args:?}");
        }
        assert_eq!(runs_itself(&["rg", "-i", "x"], true, true), None);
    }

    /// `--log` writes to `delta-tui.log`, and `--help` says so.
    #[test]
    fn the_log_is_delta_tui_log() {
        assert_eq!(crate::LOG_FILE_NAME, "delta-tui.log");
        let help = Args::try_parse_from(["gitu", "--help"])
            .unwrap_err()
            .to_string();
        assert!(help.contains("'delta-tui.log'"), "{help}");
    }

    /// The help, with the list of settings, calls the program `delta tui`, not gitu. It may
    /// still name the environment variables and the config file that keep gitu's names.
    #[test]
    fn the_help_says_delta_tui_not_gitu() {
        let command = || Args::command().name("delta tui").bin_name("delta tui");
        for args in [
            &["delta tui", "--help"][..],
            &["delta tui", "-h"],
            &["delta tui", "rebase", "--help"],
        ] {
            let help = super::try_parse_with(command(), args)
                .unwrap_err()
                .to_string();
            let without_kept_names = help
                .replace("GITU_", "")
                .replace("~/.config/gitu/config.toml", "");
            let mentions: Vec<&str> = without_kept_names
                .lines()
                .filter(|line| line.to_lowercase().contains("gitu"))
                .collect();
            assert!(mentions.is_empty(), "{args:?}:\n{}", mentions.join("\n"));
        }
    }
}
