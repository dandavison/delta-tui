use crate::{
    app::App,
    capped_input::Capped,
    cli::Args,
    config::{self, Config, TEST_SEARCH_HIGHLIGHT_BG},
    error::Error,
    key_parser::parse_test_keys,
    screen::pager::Paged,
    term::{Term, TermBackend, TestBuffer},
    tests::{helpers::RepoTestContext, pager::annotating_renderer},
};
use crossterm::event::{Event, KeyEvent, KeyModifiers, MouseButton, MouseEventKind};
use git2::Repository;
use regex::Regex;
use std::{path::PathBuf, rc::Rc, sync::Arc, time::Duration};

use self::buffer::DebugBuffer;

mod buffer;

#[macro_export]
macro_rules! snapshot {
    ($ctx:expr, $keys:expr) => {{
        let mut ctx = $ctx;
        let mut state = ctx.init_app();
        ctx.update(&mut state, keys($keys));
        insta::assert_snapshot!(ctx.redact_buffer());
        state
    }};
}

pub struct TestContext {
    pub term: Term,
    pub dir: PathBuf,
    pub remote_dir: PathBuf,
    pub size: (u16, u16),
    /// Whether gitu starts with `--debug`, showing the commands it runs and
    /// their output, which most tests assert on.
    pub debug: bool,
    config: Arc<Config>,
    /// What the pipeline app on top of the screen stack held after the last update.
    pub(crate) pipeline_app_state: Option<super::pipeline_app::PipelineAppState>,
}

#[macro_export]
macro_rules! setup_clone {
    () => {{ TestContext::setup_clone(function_name!()) }};
}

#[macro_export]
macro_rules! setup_clone_wide {
    () => {{ TestContext::setup_clone_wide(function_name!()) }};
}

impl TestContext {
    pub fn setup_clone(test_name: &str) -> Self {
        Self::setup_clone_sized(test_name, (80, 20))
    }

    /// For tests whose output carries the remote's path. At 80 columns that
    /// wraps on a longer checkout, which shifts every row of the frame and
    /// leaves the path visible past what [`Self::redact_buffer`] blanks.
    pub fn setup_clone_wide(test_name: &str) -> Self {
        Self::setup_clone_sized(test_name, (120, 20))
    }

    pub fn setup_clone_sized(test_name: &str, size: (u16, u16)) -> Self {
        let term = TermBackend::Test {
            buffer: TestBuffer::new(size.0, size.1),
            events: vec![],
        };
        let repo_ctx = RepoTestContext::setup_clone(test_name);
        let config = config::init_test_config().unwrap();
        Self {
            term,
            dir: repo_ctx.dir,
            remote_dir: repo_ctx.remote_dir,
            size,
            debug: true,
            config: Arc::new(config),
            pipeline_app_state: None,
        }
    }

    pub fn config(&mut self) -> &mut Config {
        Arc::get_mut(&mut self.config).unwrap()
    }

    pub fn init_app(&mut self) -> App {
        self.init_app_at_path(self.dir.to_path_buf())
    }

    /// Resolve `self.config` through [`Config::resolved`], matching the real `delta_tui::run`
    /// startup path. Call after configuring host-supplied `diff_renderer` fields to verify they
    /// survive config resolution.
    pub fn resolve_config(&mut self) {
        self.config = Arc::new(self.config.resolved(&self.dir, None).unwrap());
    }

    pub fn init_app_at_path(&mut self, path: PathBuf) -> App {
        self.init_app_with_args(path, Args::default())
    }

    /// Start gitu as git's pager would (`[pager] diff = gitu`), on the
    /// output of `cmd` and knowing that `cmd` is what produced it.
    pub fn init_app_as_pager_of(&mut self, cmd: &[&str]) -> App {
        self.init_app_as_pager_of_at(self.dir.clone(), cmd)
    }

    pub fn init_app_as_pager_of_at(&mut self, path: PathBuf, cmd: &[&str]) -> App {
        let text = crate::tests::helpers::run(&path, cmd);
        let paged = self.piped(
            text,
            Some(cmd.iter().map(|arg| (*arg).to_owned()).collect()),
        );
        self.init_app_paged_at(path, paged)
    }

    /// [`Self::init_app_as_pager_of`], with `cmd` run in `dir`, a directory of
    /// the repository.
    pub fn init_app_as_pager_of_in(&mut self, dir: PathBuf, cmd: &[&str]) -> App {
        let text = crate::tests::helpers::run(&dir, cmd);
        let prefix = dir.strip_prefix(&self.dir).unwrap().to_str().unwrap();
        let paged = Paged {
            prefix: format!("{prefix}/"),
            ..self.piped(
                text,
                Some(cmd.iter().map(|arg| (*arg).to_owned()).collect()),
            )
        };
        self.init_app_paged(paged)
    }

    /// [`Self::init_app_as_pager_of`], drawing the first screen while the rest
    /// is still being drawn, as gitu does outside tests.
    pub fn init_app_streaming_as_pager_of(&mut self, cmd: &[&str]) -> App {
        let text = crate::tests::helpers::run(&self.dir, cmd);
        let paged = self.piped(
            text,
            Some(cmd.iter().map(|arg| (*arg).to_owned()).collect()),
        );
        self.init_app_streaming(Args::default(), Some(paged))
    }

    /// [`Self::init_app_with_args`], drawing the first screen while the rest
    /// is still being drawn, as gitu does outside tests.
    pub fn init_app_streaming_with_args(&mut self, args: Args) -> App {
        self.init_app_streaming(args, None)
    }

    fn init_app_streaming(&mut self, args: Args, paged: Option<Paged>) -> App {
        let args = Args {
            debug: self.debug,
            ..args
        };
        let mut app = App::create(
            Some(Rc::new(Repository::open(&self.dir).unwrap())),
            self.size,
            &args,
            Arc::clone(&self.config),
            true,
            paged,
        )
        .unwrap();
        app.state.github = std::sync::Arc::new(crate::tests::helpers::github::NoGitHub);

        app.redraw_now(&mut self.term).unwrap();
        app
    }

    /// Start gitu on piped text no command of git's is known to have produced.
    pub fn init_app_with_patch(&mut self, patch: String) -> App {
        let paged = self.piped(patch, None);
        self.init_app_paged(paged)
    }

    /// Start gitu, as git's pager, on paths git listed where it ran: `prefix`, relative to the
    /// repository's root, where git runs its pager.
    pub fn init_app_with_paths_git_listed_in(&mut self, prefix: &str, paths: String) -> App {
        let paged = Paged {
            prefix: prefix.to_owned(),
            ..self.piped(paths, None)
        };
        self.init_app_paged(paged)
    }

    /// `text` as gitu reads it from a pipe: up to the byte limit in config.
    fn piped(&self, text: String, git_argv: Option<Vec<String>>) -> Paged {
        let input = Capped::read(text.as_bytes(), self.config.general.max_input_bytes).unwrap();
        Paged {
            text: input.text,
            truncated: input.truncated,
            git_argv,
            prefix: String::new(),
        }
    }

    fn init_app_paged(&mut self, paged: Paged) -> App {
        self.init_app_paged_at(self.dir.clone(), paged)
    }

    fn init_app_paged_at(&mut self, path: PathBuf, paged: Paged) -> App {
        self.init_app_inner(path, Args::default(), Some(paged))
    }

    /// Start gitu as one of its subcommands would (`gitu sequence-editor …`).
    pub fn init_app_with_args(&mut self, path: PathBuf, args: Args) -> App {
        self.init_app_inner(path, args, None)
    }

    /// Start gitu with `args`, paging `patch` piped to it.
    pub fn init_app_with_patch_and_args(&mut self, args: Args, patch: String) -> App {
        let paged = self.piped(patch, None);
        self.init_app_inner(self.dir.clone(), args, Some(paged))
    }

    /// Start gitu outside a git repository (e.g. `delta tui <file>`).
    pub fn init_app_without_repo(&mut self, args: Args) -> App {
        self.init_app_without_repo_paged(args, None)
    }

    /// Start gitu paging a patch outside a git repository (e.g. `diff -u a b | delta tui`).
    pub fn init_app_with_patch_without_repo(&mut self, args: Args, patch: String) -> App {
        let paged = self.piped(patch, None);
        self.init_app_without_repo_paged(args, Some(paged))
    }

    fn init_app_without_repo_paged(&mut self, args: Args, paged: Option<Paged>) -> App {
        let args = Args {
            debug: self.debug,
            ..args
        };
        let mut app = App::create(
            None,
            self.size,
            &args,
            Arc::clone(&self.config),
            false,
            paged,
        )
        .unwrap();
        app.redraw_now(&mut self.term).unwrap();
        app
    }

    /// The app started with `args` in the repository at `path`, or why it could not start.
    pub fn try_init_app_with_args(&mut self, path: PathBuf, args: Args) -> crate::Res<App> {
        let args = Args {
            debug: self.debug,
            ..args
        };
        App::create(
            Some(Rc::new(Repository::open(path).unwrap())),
            self.size,
            &args,
            Arc::clone(&self.config),
            false,
            None,
        )
    }

    fn init_app_inner(&mut self, path: PathBuf, args: Args, paged: Option<Paged>) -> App {
        let args = Args {
            debug: self.debug,
            ..args
        };
        let mut app = App::create(
            Some(Rc::new(Repository::open(path).unwrap())),
            self.size,
            &args,
            Arc::clone(&self.config),
            false,
            paged,
        )
        .unwrap();

        app.redraw_now(&mut self.term).unwrap();
        app
    }

    /// Resize the terminal to each of `sizes` in turn, as dragging a window's edge does, and
    /// tell the app of each.
    pub fn resize(&mut self, app: &mut App, sizes: &[(u16, u16)]) {
        self.resize_with_events(app, *sizes.last().unwrap(), sizes);
    }

    /// Make the terminal `size`, and tell the app of `reported` sizes, which may lag behind it,
    /// as when a window is dragged faster than its resizes are read.
    pub fn resize_with_events(&mut self, app: &mut App, size: (u16, u16), reported: &[(u16, u16)]) {
        let TermBackend::Test { buffer, .. } = &mut self.term else {
            unreachable!();
        };
        *buffer = TestBuffer::new(size.0, size.1);
        self.size = size;
        let events = reported.iter().map(|&(w, h)| Event::Resize(w, h)).collect();
        self.update(app, events);
    }

    pub fn update(&mut self, app: &mut App, new_events: Vec<Event>) {
        let TermBackend::Test { events, .. } = &mut self.term else {
            unreachable!();
        };

        events.extend(new_events.into_iter().rev());

        let result = app.run(&mut self.term, Duration::ZERO);
        assert!(app.state.quit || matches!(result, Err(Error::NoMoreEvents)));
        self.pipeline_app_state = super::pipeline_app::PipelineAppState::of(app);
    }

    /// Update, as a tick does, until `done` holds of the screen, and return the screen. Fails
    /// after 10s.
    pub fn wait_for(&mut self, app: &mut App, done: impl Fn(&str) -> bool) -> String {
        self.wait_for_state(app, |screen, _| done(screen))
    }

    /// [`Self::wait_for`], with `done` given the app too.
    pub fn wait_for_state(&mut self, app: &mut App, done: impl Fn(&str, &App) -> bool) -> String {
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            self.update(app, vec![Event::FocusGained]);
            let screen = self.redact_buffer();
            if done(&screen, app) {
                return screen;
            }
            assert!(std::time::Instant::now() < deadline, "{screen}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// The text of each frame drawn so far.
    pub fn frames(&self) -> &[String] {
        let TermBackend::Test { buffer, .. } = &self.term else {
            unreachable!();
        };
        &buffer.frames
    }

    /// The text of every search match marked on screen, in reading order.
    pub fn highlighted(&self) -> Vec<String> {
        let TermBackend::Test { buffer, .. } = &self.term else {
            unreachable!();
        };

        let mut marked: Vec<String> = vec![];
        let mut last = None;

        for (i, cell) in buffer.cells.iter().enumerate() {
            if cell.bg != TEST_SEARCH_HIGHLIGHT_BG {
                continue;
            }

            match last {
                Some(before) if before + 1 == i && i % buffer.width as usize != 0 => {
                    marked.last_mut().unwrap().push_str(&cell.symbol)
                }
                _ => marked.push(cell.symbol.clone()),
            }

            last = Some(i);
        }

        marked
    }

    /// The line being typed, with `|` where the cursor is drawn: what the user
    /// can see of where their next character will land.
    pub fn prompt_line(&self) -> String {
        let TermBackend::Test { buffer, .. } = &self.term else {
            unreachable!();
        };
        let row = buffer.height - 1;

        let mut line = String::new();
        for column in 0..buffer.width {
            let cell = &buffer.cells[row as usize * buffer.width as usize + column as usize];
            // The terminal's cursor is before the cell it is on.
            if buffer.text_cursor == Some((column, row)) {
                line.push('|');
            }
            line.push_str(&cell.symbol);
        }

        line.trim_end().to_owned()
    }

    pub fn redact_buffer(&self) -> String {
        let TermBackend::Test { buffer, .. } = &self.term else {
            unreachable!();
        };
        let mut debug_output = format!("{:?}", DebugBuffer(buffer));

        // The fixtures' commit dates are fixed, so their age grows as time
        // passes. Only its width, which the layout depends on, is kept.
        redact_all(&mut debug_output, r"(\d+[mhdwMy]) \|");
        // Before 2.56, git blame reserved a column for the boundary mark `^` even
        // when no line shows one, so its hashes are a character longer. Rows are
        // kept as git 2.56 writes them, whichever git drew them.
        debug_output = Regex::new(r"(?m)^(.*?\b[0-9a-f]{7})[0-9a-f]( \(Author Name .*?)\|$")
            .unwrap()
            .replace_all(&debug_output, "$1$2 |")
            .into_owned();

        debug_output
    }

    /// Where the terminal's own cursor is shown, and the cell there, if it is shown.
    pub fn text_cursor(&self) -> Option<((u16, u16), crate::term::TestCell)> {
        let TermBackend::Test { buffer, .. } = &self.term else {
            unreachable!();
        };
        let (x, y) = buffer.text_cursor?;
        Some((
            (x, y),
            buffer.cells[y as usize * buffer.width as usize + x as usize].clone(),
        ))
    }

    /// Every row as it stands on the terminal, links and all.
    pub fn physical_screen(&self) -> String {
        let TermBackend::Test { buffer, .. } = &self.term else {
            unreachable!();
        };

        buffer
            .cells
            .chunks(buffer.width as usize)
            .map(|row| {
                row.iter()
                    .map(|cell| cell.symbol.as_str())
                    .collect::<String>()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// The renderer tests draw through, as `delta --gitu` draws through delta:
/// [`annotating_renderer`], or with `GITU_TEST_RENDERER=delta` the `delta` on
/// `PATH`, set up to write the same bytes.
pub(crate) fn renderer() -> Vec<String> {
    match std::env::var("GITU_TEST_RENDERER").as_deref() {
        Err(_) => annotating_renderer(),
        Ok("delta") => [
            "delta",
            "--no-gitconfig",
            "--detect-dark-light=never",
            "--keep-plus-minus-markers",
            "--commit-regex=^(▸|commit )",
            "--commit-style=raw",
            "--commit-decoration-style=none",
            "--file-style=normal",
            "--file-decoration-style=none",
            "--hunk-header-style=raw",
            "--hunk-header-decoration-style=none",
            "--minus-style=normal",
            "--minus-emph-style=normal",
            "--minus-empty-line-marker-style=normal",
            "--plus-style=normal",
            "--plus-emph-style=normal",
            "--plus-empty-line-marker-style=normal",
            "--zero-style=normal",
            "--whitespace-error-style=normal",
            "--syntax-theme=none",
            "--tabs=0",
        ]
        .map(String::from)
        .to_vec(),
        Ok(other) => panic!("GITU_TEST_RENDERER={other}: expected delta or unset"),
    }
}

/// The command search's rows are drawn with, as `delta tui` sets it: a stand-in for delta that runs
/// the command it is given, or with `--input-from <command>` reads grep rows on its input, and
/// marks each `path:line:text` row with its file and line, in magenta as delta draws a path,
/// leaving a row without a `:` as it is, exiting as the command did, or with
/// `GITU_TEST_RENDERER=delta` the `delta` on `PATH`.
pub(crate) fn grep_renderer() -> Vec<String> {
    match std::env::var("GITU_TEST_RENDERER").as_deref() {
        Err(_) => [
            "sh",
            "-c",
            r#"if [ "$1" = rg ]; then shift; set -- rg -n --no-heading --with-filename "$@"; fi
out=$(mktemp)
if [ "$1" = --input-from ]; then cat > "$out"; status=0; else "$@" > "$out"; status=$?; fi
awk 'BEGIN{bs=sprintf("%c",92);osc="\033]1717;1";st="\033" bs}
{i=index($0,":");if(i==0){print;next};path=substr($0,1,i-1);rest=substr($0,i+1)
if(match(rest,/^[0-9]+:/))printf "%s;c;%s;;%s%s\033[35m%s\033[0m:%s\n",osc,substr(rest,1,RLENGTH-1),path,st,path,rest
else printf "%s;f;;;%s%s\033[35m%s\033[0m:%s\n",osc,path,st,path,rest}' "$out"
rm -f "$out"; exit $status"#,
            "fake-delta",
        ]
        .map(String::from)
        .to_vec(),
        Ok(_) => [
            "delta",
            "--no-gitconfig",
            "--paging=never",
            "--grep-output-type=classic",
        ]
        .map(String::from)
        .to_vec(),
    }
}

/// Replaces every capture with `_`, so that what was redacted stays visible.
fn redact_all(debug_output: &mut String, regex: &str) {
    let re = Regex::new(regex).unwrap();
    let ranges = re
        .captures_iter(debug_output)
        .map(|caps| caps.get(1).unwrap().range())
        .collect::<Vec<_>>();

    for range in ranges.into_iter().rev() {
        let placeholder = "_".repeat(range.len());
        debug_output.replace_range(range, &placeholder);
    }
}

pub fn keys(input: &str) -> Vec<Event> {
    let ("", keys) = parse_test_keys(input).unwrap() else {
        unreachable!();
    };

    keys.into_iter()
        .map(|(mods, key)| Event::Key(KeyEvent::new(key, mods)))
        .collect()
}

pub fn mouse_event(x: u16, y: u16, mouse_button: MouseButton) -> Event {
    Event::Mouse(crossterm::event::MouseEvent {
        kind: crossterm::event::MouseEventKind::Down(mouse_button),
        column: x,
        row: y.saturating_sub(1),
        modifiers: KeyModifiers::NONE,
    })
}

pub fn mouse_scroll_event(x: u16, y: u16, scroll_up: bool) -> Event {
    Event::Mouse(crossterm::event::MouseEvent {
        kind: if scroll_up {
            MouseEventKind::ScrollUp
        } else {
            MouseEventKind::ScrollDown
        },
        column: x,
        row: y,
        modifiers: KeyModifiers::NONE,
    })
}
