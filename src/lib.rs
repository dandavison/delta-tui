pub mod app;
mod bindings;
mod calling_process;
mod capped_input;
pub mod cli;
mod cmd_log;
pub(crate) mod command_models;
pub mod config;
mod config_edit;
mod config_git;
mod config_migrate;
mod diff_renderer;
mod difftastic;
pub mod error;
mod feature_key;
mod file_watcher;
mod pipeline_app;
/// `delta filter`, the filter at the end of a pipeline app's command line.
pub use pipeline_app::filter;
mod git;
mod gitu_diff;
mod inline_image;
mod item_data;
mod items;
mod key_parser;
mod menu;
mod open_session;
mod ops;
mod picker;
mod pr;
mod prompt;
mod rebase_todo;
mod screen;
mod search;
mod show_config;
mod stream;
mod style;
mod template;
pub mod term;
#[cfg(test)]
mod tests;
mod text_area;
mod text_input;
mod threads;
mod ui;

use bindings::Bindings;
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventState, KeyModifiers};
use error::Error;
use git2::Repository;
use items::Item;
use ops::Action;
use std::{
    env,
    io::{self, IsTerminal, Write},
    path::Path,
    rc::Rc,
    sync::Arc,
};
use term::Term;

use crate::capped_input::Capped;
use crate::config::Config;
use crate::screen::pager::Paged;

pub const LOG_FILE_NAME: &str = "delta-tui.log";

//                                An overview of Gitu's ui and terminology:
//
//                Screen (src/screen/*)
//                  │
//                  ▼
//                 ┌──────────────────────────────────────────────────────────────────┐
//        Item───┬─► Branch: master                                                   │
//        Item   └─► Your branch is up to date with 'origin/master'.                  │
//        ...      │                                                                  │
//                 │ Untracked files                                                  │
//                 │ src/tests/rebase.rs                                              │
//                 │                                                                  │
//                 │ Unstaged changes (4)                                             │
//                 │▌modified   src/keybinds.rs…                                      │
//                 │ modified   src/ops/mod.rs…                                       │
//                 │ modified   src/ops/rebase.rs…                                    │
//                 │ modified   src/tests/mod.rs…                                     │
//                 │                                                                  │
//                 │ Stashes                                                          │
//                 │ stash@0 On master: scroll                                        │
//                 │ stash@1 WIP on fix/run-cmd-error-on-bad-exit: 098d14a feat: prom…│
//                 │                                                                  │
//                 │ Recent commits                                                   │
// Ops (src/ops/*) ├──────────────────────────────────────────────────────────────────┤
//       │         │Help                        Submenu      modified   src/keybinds.r│
//       └─────┬───►g Refresh                   h Help       ret Show                 │
//             └───►tab Toggle section          b Branch     K Discard                │
//                 │k p ↑ Move up               c Commit     s Stage                  │
//                 │j n ↓ Move down             f Fetch      u Unstage                │
// Submenu ───────►│C-k C-p C-↑ Move up line    l Log                                 │
//                 │C-j C-n C-↓ Move down line  F Pull                                │
//                 │C-u Half page up            P Push                                │
//                 │C-d Half page down          r Rebase                              │
//                 │y Show refs                 X Reset                               │
//                 │                            z Stash                               │
//                 └──────────────────────────────────────────────────────────────────┘

pub type Res<T> = Result<T, Error>;

/// Run gitu, returning the status to exit with. Run the search command `args` gives as it is, as if
/// delta tui were not there, if it should not open a pipeline app (see [`cli::Args::runs_itself`]),
/// and say how it exited; else `None`. The host calls this before anything else, so that the
/// command starts at once.
pub fn pass_through(args: &cli::Args) -> Option<Res<i32>> {
    let runs = args.runs_itself(io::stdin().is_terminal(), io::stdout().is_terminal())?;
    Some(run_itself(&runs))
}

/// Run `runs` in place of delta tui: on Unix as the same process, so that its exit code, signals
/// and terminal are its own.
fn run_itself(runs: &cli::PassThrough) -> Res<i32> {
    let mut command = runs
        .process(std::env::var_os("SHELL"))
        .map_err(Error::PipelineApp)?;
    let program = command.get_program().to_string_lossy().into_owned();
    let couldnt = |err: io::Error| Error::PipelineApp(format!("Couldn't run {program}: {err}"));
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        Err(couldnt(command.exec()))
    }
    #[cfg(not(unix))]
    {
        let status = command.status().map_err(couldnt)?;
        Ok(status.code().unwrap_or(1))
    }
}

pub fn run(config: Arc<Config>, args: &cli::Args, term: &mut Term) -> Res<i32> {
    // Before anything that reads the TUI's settings, which refuses an old [delta-tui] section.
    if args.migrate_old_config {
        config_migrate::print()?;
        return Ok(0);
    }
    if args.agent_instructions {
        print!("{}", pr::AGENT_INSTRUCTIONS);
        return Ok(0);
    }
    if let Some(format) = args.show_config {
        let dir = std::env::current_dir().map_err(Error::Term)?;
        let settings = show_config::settings(&config, &dir)?;
        match format {
            cli::ConfigFormat::Text => print!(
                "{}",
                show_config::text(&settings, io::stdout().is_terminal())
            ),
            cli::ConfigFormat::Json => println!(
                "{}",
                serde_json::to_string_pretty(&show_config::json(&settings)).expect("JSON")
            ),
        }
        // As the TUI says when it starts, so that a config can be checked without opening it.
        if let Some(wrong) = show_config::wrong(&config) {
            eprintln!("{wrong}");
            return Ok(1);
        }
        return Ok(0);
    }
    if let Some(cli::DiagramFormat::D2) = args.pr_state_machine_diagram {
        print!("{}", pr::diagram::d2());
        return Ok(0);
    }
    if let Some(cli::Commands::Threads { command }) = &args.command {
        pr::cli::run_threads(
            command,
            open_repo_from_env().ok(),
            Arc::new(pr::github::Gh {
                workdir: std::env::current_dir().map_err(Error::Term)?,
            }),
            &mut io::stdin(),
            &mut io::stdout(),
        )?;
        return Ok(0);
    }
    if let Some(cli::Commands::Review { command }) = &args.command {
        pr::cli::run_pr(
            command,
            open_repo_from_env()?,
            Arc::new(pr::github::Gh {
                workdir: std::env::current_dir().map_err(Error::Term)?,
            }),
            &mut io::stdin(),
            &mut io::stdout(),
        )?;
        return Ok(0);
    }
    if let Some(cli::Commands::Sessions { current }) = &args.command {
        if *current {
            let session = open_session::of_this_process();
            if let Some(session) = &session {
                println!("{session}");
            }
            return Ok(i32::from(session.is_none()));
        }
        let dir = std::env::current_dir().map_err(Error::Term)?;
        let agents = config.resolved(&dir, None)?.general.agents;
        threads::sessions::print(&agents, &dir, &mut io::stdout()).map_err(Error::Term)?;
        return Ok(0);
    }
    if let Some(cli::Commands::Send { agent, session }) = &args.command {
        let dir = std::env::current_dir().map_err(Error::Term)?;
        let agents = config.resolved(&dir, None)?.general.agents;
        let message = io::read_to_string(io::stdin()).map_err(Error::ReadPipedInput)?;
        let out = &mut io::stdout();
        let answered = threads::send::run(&agents, agent, session.clone(), &dir, message, out)?;
        return Ok(i32::from(!answered));
    }
    if let Some(cli::Commands::Acp { agent, command }) = &args.command {
        return open_session::run(*agent, command);
    }
    // An app opened alone may be run for what is chosen in it, as fzf is.
    let captured = match args.app.is_some() && !io::stdout().is_terminal() {
        true => Some(term::draw_on_terminal()?),
        false => None,
    };
    needs_terminal(io::stdout().is_terminal())?;
    // Before anything slower, and before reading the input: the git process on
    // the other end of a pipe exits as soon as its output fits in the pipe, and
    // cannot be found once it has. Reading to EOF is always too late — EOF is
    // git closing the pipe.
    let paging = pages(args, io::stdin().is_terminal());
    let git = paging.then(calling_process::paging_for).flatten();
    log::debug!(
        "Paging the output of {:?}",
        git.as_ref().map(|git| &git.argv)
    );

    log::debug!("Opening repo");
    let repo: Option<Repository> = match &args.file {
        Some(file) => open_repo_for_file(file).ok(),
        None if !needs_repository(args, paging) => open_repo_from_env().ok(),
        None => Some(open_repo_from_env()?),
    };
    let config_dir = match &repo {
        Some(repo) => repo.workdir().unwrap_or(repo.path()).to_path_buf(),
        None => args
            .root
            .clone()
            .or_else(|| {
                args.file
                    .as_deref()
                    .and_then(|f| f.parent())
                    .map(Path::to_path_buf)
            })
            .filter(|p| p.exists())
            .unwrap_or_else(|| std::env::current_dir().unwrap_or_default()),
    };
    let config = Arc::new(config.resolved(&config_dir, None)?);
    // A command line given as one argument that a pipeline app won't run live runs as the user's
    // shell runs it, decided only now, as what a pipeline app runs depends on the command models in
    // the config.
    if let Some(runs) =
        args.line_runs_itself(&command_models::CommandModels::of(&config.general.command_models).0)
    {
        return run_itself(&runs);
    }

    let piped = paging
        .then(|| {
            read_piped_input(
                repo.is_some().then_some(git).flatten(),
                repo.as_ref().and_then(Repository::workdir),
                config.general.max_input_bytes,
            )
        })
        .transpose()?;

    let mut app = app::App::create(
        repo.map(Rc::new),
        term.size().map_err(Error::Term)?,
        args,
        Arc::clone(&config),
        true,
        piped,
    )?;

    let status = run_with_app(&mut app, args, paging, term)?;
    match (app.state.chosen.take(), captured) {
        (Some(chosen), Some(mut out)) => writeln!(out, "{chosen}").map_err(Error::Term)?,
        (Some(chosen), None) => println!("{chosen}"),
        // As fzf exits when it is left.
        (None, Some(_)) => return Ok(130),
        (None, None) => {}
    }
    Ok(status)
}

pub(crate) fn run_with_app(
    app: &mut app::App,
    args: &cli::Args,
    paging: bool,
    term: &mut Term,
) -> Res<i32> {
    if paging && !args.print && args.keys.is_none() && app.is_empty()? {
        return Ok(app.state.exit_code);
    }

    if args.quit_if_one_screen && paging && app.print_if_one_screen(term)? {
        return Ok(app.state.exit_code);
    }

    if args.print {
        return run_app(app, args, term);
    }

    term.setup_term().map_err(Error::Term)?;
    let result = run_app(app, args, term);
    term.reset_term().map_err(Error::Term)?;
    result
}

/// gitu draws on its output, which must be a terminal.
pub(crate) fn needs_terminal(stdout_is_terminal: bool) -> Res<()> {
    if stdout_is_terminal {
        Ok(())
    } else {
        Err(Error::NotATerminal)
    }
}

/// Whether gitu browses a patch on stdin, as git's pager, rather than opening
/// the status view or a subcommand's screen.
pub(crate) fn pages(args: &cli::Args, stdin_is_terminal: bool) -> bool {
    args.command.is_none()
        && args.file.is_none()
        && !args.opens_pipeline_app()
        && !stdin_is_terminal
}

/// Whether delta tui, started with `args`, needs a git repository: all but a search command, a
/// an app and what is piped to it do.
pub(crate) fn needs_repository(args: &cli::Args, paging: bool) -> bool {
    !paging && !args.opens_pipeline_app()
}

/// Discover the git repository containing `file`, falling back to the current directory.
fn open_repo_for_file(file: &std::path::Path) -> Res<Repository> {
    let abs = if file.is_absolute() {
        file.to_path_buf()
    } else {
        std::env::current_dir().map_err(Error::Term)?.join(file)
    };
    let search_from = abs.parent().filter(|p| p.exists()).unwrap_or(&abs);
    Repository::discover(search_from)
        .or_else(|_| open_repo_from_env())
        .map_err(|e| {
            Error::LocalPr(format!(
                "Couldn't open repository for {}: {e}",
                file.display()
            ))
        })
}

fn run_app(app: &mut app::App, args: &cli::Args, term: &mut Term) -> Res<i32> {
    if let Some(keys_string) = &args.keys {
        let ("", keys) = key_parser::parse_keys(keys_string).expect("Couldn't parse keys") else {
            panic!("Couldn't parse keys");
        };

        replay_keys(app, term, keys_to_events(&keys), !args.print)?;
    }

    app.redraw_now(term)?;

    if args.print {
        return Ok(app.state.exit_code);
    }

    let ran = app.run(term, app::TICK);
    let stopped = app.stop_agents();
    ran?;
    stopped?;

    Ok(app.state.exit_code)
}

/// Handle `events`, keys given on the command line, as typed keys are handled: when `draw`, with
/// the screen drawn before each, so that a menu one opens shows, as does what one is busy with,
/// over the screen rather than a blank one. `--print` draws only the frame after them.
pub(crate) fn replay_keys(
    app: &mut app::App,
    term: &mut Term,
    events: Vec<event::Event>,
    draw: bool,
) -> Res<()> {
    for event in events {
        if draw {
            app.redraw_now(term)?;
        }
        app.handle_event(term, event)?;
    }
    Ok(())
}

/// What git piped to us as its pager, alongside the command already found to
/// have produced it.
fn read_piped_input(
    git: Option<calling_process::Found>,
    workdir: Option<&Path>,
    limit: u64,
) -> Res<Paged> {
    let git_prefix = || env::var("GIT_PREFIX").unwrap_or_default();
    let prefix = match &git {
        Some(git) if git.runs_pager => git_prefix(),
        Some(_) => current_prefix(workdir),
        // Looked for only where it makes a difference: git ran somewhere other than the root.
        None if !git_prefix().is_empty() && calling_process::pages_paths_from_where_git_ran() => {
            git_prefix()
        }
        None => String::new(),
    };
    paged(io::stdin(), git.map(|git| git.argv), prefix, limit)
}

/// What git piped, unless gitu found the command that produced it: then gitu
/// asks git again itself (see [`screen::pager`]), and reading the output would
/// only wait for git to write what is discarded. git, left blocked on a full
/// pipe, ends with SIGPIPE when gitu exits, as it does when less quits early.
fn paged(
    input: impl io::Read,
    git_argv: Option<Vec<String>>,
    prefix: String,
    limit: u64,
) -> Res<Paged> {
    let input = match git_argv {
        Some(_) => Capped::default(),
        None => Capped::read(input, limit).map_err(Error::ReadPipedInput)?,
    };
    Ok(Paged {
        text: input.text,
        truncated: input.truncated,
        git_argv,
        prefix,
    })
}

/// The current directory relative to `workdir` (see [`calling_process::GitCommand::prefix`]): in a shell
/// pipeline, gitu runs where git did.
fn current_prefix(workdir: Option<&Path>) -> String {
    let relative = || {
        let dir = env::current_dir().ok()?.canonicalize().ok()?;
        let root = workdir?.canonicalize().ok()?;
        Some(dir.strip_prefix(root).ok()?.to_str()?.to_owned())
    };
    match relative() {
        Some(dir) if !dir.is_empty() => format!("{dir}/"),
        _ => String::new(),
    }
}

fn open_repo_from_env() -> Res<Repository> {
    match Repository::open_from_env() {
        Ok(repo) => Ok(repo),
        Err(err) => Err(Error::OpenRepo(err)),
    }
}

fn keys_to_events(keys: &[(KeyModifiers, KeyCode)]) -> Vec<Event> {
    keys.iter()
        .map(|(mods, key)| {
            Event::Key(KeyEvent {
                code: *key,
                modifiers: *mods,
                kind: event::KeyEventKind::Press,
                state: KeyEventState::NONE,
            })
        })
        .collect::<Vec<_>>()
}
