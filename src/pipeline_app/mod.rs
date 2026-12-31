//! The pipeline app: a screen for finding something and going to it, with a preview of the selected
//! item above a filtered list, and a command line between them. What it lists, previews and
//! does with an item is an app, a configured live pipeline, defined in config ([`app`]). It is a
//! screen on the stack, so what it opens goes on top of it, and coming back finds it as it was.
//!
//! The line ([`line`]) is a live pipeline: a command, or a source piped through filters, and `|
//! delta filter <terms>`, the filter, edited as plain text. Its command runs again as the line is
//! edited while the line is live, if it is one a pipeline app may run ([`run`]); no other ever
//! runs.
//!
//! [`open`] makes pipeline apps, [`keys`] handles what is pressed in them, [`list`] runs the line's
//! command into the list, [`preview`] renders the selected item's preview, and [`tree`] shows
//! the list's paths as a tree.

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

use crate::{Res, app::App, items::RenderParams, prompt::HistoryKind, term::Term};

pub(crate) mod config;
pub mod filter;
mod keys;
pub(crate) mod line;
pub(crate) mod list;
mod open;
pub(crate) mod palette;
pub(crate) mod preview;
mod replace;
pub(crate) mod run;
pub(crate) mod tree;
mod typed_path;

pub(crate) use config::CHOSEN;
pub(crate) use keys::{handle_key, handle_mouse, paste, printed};
use line::{Line, Parsed};
use list::{Kind, List};
use open::Chooser;

/// `command` with each `{name}` in it filled in from `fields`, quoted for the shell, or the name
/// of one that `fields` lacks.
pub(crate) fn fill(
    command: &str,
    fields: &std::collections::HashMap<String, String>,
) -> Result<String, String> {
    config::fill(command, fields, true)
}

pub(crate) use open::{
    Choice, Chosen, Given, choose, open_app, pipeline_app_screen, screen_to_choose_in,
};
pub(crate) use preview::View;
use preview::{Preview, Wanted};
use run::Job;
use tree::Tree;

/// The rows the list takes, as a share of the terminal's: the rest is the preview's.
const LIST_SHARE: u16 = 30;
const LIST_MIN_ROWS: u16 = 3;

/// Where a pipeline app's items come from.
pub(crate) enum Source {
    /// The line's command, or rows piped in, which the line shows as [`line::STDIN`].
    Line,
    /// A provider's list, given by delta tui: the line is only the filter.
    Provider,
    /// The items a menu asks to choose one of: the line is only the filter.
    Chooser(Chooser),
}

pub(crate) struct PipelineApp {
    /// What the config says this pipeline app is.
    pub(crate) config: config::PipelineAppConfig,
    source: Source,
    /// Whether what opened this pipeline app waits for what is chosen in it (`choose`).
    awaited: bool,
    /// The background of the selected row, if any: that of the line `cat-command` highlights.
    selected_background: Option<crate::style::Color>,
    pub(crate) line: Line,
    /// The line as the pipeline app opened with it, which is not remembered as typed.
    first_line: String,
    /// The line as it is, read: what it runs and filters with, or what is wrong with it.
    parsed: Result<Parsed, run::Refusal>,
    /// Whether the line's command runs again as the line is edited, if a pipeline app may run it:
    /// not over rows piped in until enter runs a command. Typing never makes a line live.
    pub(crate) live: bool,
    /// Whether the line, as it is, runs again as it is edited: live, and with a command a pipeline
    /// app may run, or none.
    pub(crate) runs_live: bool,
    /// What the line runs once no key is waiting, or after the app's debounce, and when.
    due: Option<(Job, Instant)>,
    /// Why the line won't run, while it is live and won't: the list shows it in place of its
    /// rows once typing pauses, as a line that runs would run then.
    refused: Option<Refused>,
    /// The command whose output the list is: what a job ran, or [`line::STDIN`] for rows piped
    /// in.
    listed: Option<String>,
    /// Whether a filter alone is matched exactly, as `pipeline_app-exact` says.
    exact: bool,
    pub(crate) list: List,
    /// The directory the items' paths are from.
    root: PathBuf,
    /// The command models written as data, which a line's commands are checked with.
    models: Rc<crate::command_models::CommandModels>,
    /// The lines typed before, once alt+up has stepped into them.
    history: Option<crate::prompt::History>,
    pub(crate) preview: Preview,
    /// The tree, if it is shown rather than the list.
    pub(crate) tree: Option<Tree>,
    /// The list's version the tree was last made from.
    tree_of: (u64, usize),
}

/// What enter on a path typed in the tree did.
#[derive(Clone, Copy, PartialEq)]
enum Entered {
    WentTo,
    CreatedDirectory,
    CreatedFile,
}

/// Why a live line won't run, and whether the list shows it yet.
struct Refused {
    message: String,
    /// When the list is to show it, once no key is waiting.
    due: Instant,
    shown: bool,
}

/// How a pipeline app starts.
pub(crate) struct Start {
    pub(crate) source: Source,
    pub(crate) line: Line,
    pub(crate) live: bool,
    pub(crate) list: List,
    pub(crate) listed: Option<String>,
    pub(crate) exact: bool,
    pub(crate) root: PathBuf,
    pub(crate) models: Rc<crate::command_models::CommandModels>,
}

impl PipelineApp {
    /// The pipeline app `app` is, starting as `start` says.
    pub(crate) fn new(config: config::PipelineAppConfig, start: Start) -> Self {
        let mut pipeline_app = Self {
            source: start.source,
            awaited: false,
            selected_background: None,
            first_line: start.line.text().to_owned(),
            parsed: Err(run::Refusal::Line(String::new())),
            line: start.line,
            live: start.live,
            runs_live: false,
            due: None,
            refused: None,
            listed: start.listed,
            exact: start.exact,
            list: start.list,
            preview: Preview::new(start.root.clone()),
            root: start.root,
            models: start.models,
            history: None,
            tree: None,
            tree_of: (0, 0),
            config,
        };
        pipeline_app.line_changed();
        pipeline_app
    }

    pub(crate) fn name(&self) -> &str {
        &self.config.name
    }

    /// The filter's terms, as the line has them.
    pub(crate) fn filter(&self) -> &str {
        self.parsed
            .as_ref()
            .ok()
            .and_then(|parsed| parsed.filter.as_ref())
            .map_or("", |filter| filter.terms.as_str())
    }

    /// The line read: a command and its filter, or, where the items are given, the filter alone.
    fn parse(&self) -> Result<Parsed, run::Refusal> {
        match self.source {
            Source::Line => line::parse(self.line.text()),
            Source::Provider | Source::Chooser(_) => {
                Ok(line::filter_alone(self.line.text(), self.exact))
            }
        }
    }

    /// The line's text changed: read it again, filter the list by its filter, and run its
    /// command once it is due, if it runs live.
    fn line_changed(&mut self) {
        self.parsed = self.parse();
        if let Ok(parsed) = &self.parsed {
            let (terms, exact) = parsed
                .filter
                .as_ref()
                .map_or(("", false), |filter| (filter.terms.as_str(), filter.exact));
            self.list.set_filter(terms, exact);
        }
        self.runs_live = false;
        self.due = None;
        let refused = self.refused.take();
        if !self.live || !matches!(self.source, Source::Line) {
            return;
        }
        let parsed = match &self.parsed {
            Ok(parsed) => parsed,
            Err(why) => {
                self.refuse(refused, why.clone());
                return;
            }
        };
        // The filter alone changed: the line runs what the list last ran.
        if self.listed.as_deref() == Some(parsed.command.as_str()) {
            self.runs_live = self
                .list
                .job()
                .is_some_and(|job| job.exec != run::Exec::Nothing);
            return;
        }
        match run::live(
            parsed,
            &self.config.pipeline,
            self.config.runs_empty,
            &self.models,
        ) {
            Ok(job) => {
                // A line that runs nothing, as an empty one or an app's with nothing in place of
                // its query, is not shown as running.
                self.runs_live = job
                    .as_ref()
                    .is_some_and(|job| job.exec != run::Exec::Nothing);
                self.due = job.map(|job| (job, Instant::now() + self.config.debounce));
            }
            Err(refusal) => self.refuse(refused, refusal),
        }
    }

    /// The live line won't run, as `refusal` says, where `before` is why the line before it
    /// wouldn't: the list says so once typing pauses, or at once if it says why the line before
    /// wouldn't, so that the rows do not come and go as a line that won't run is edited. A line
    /// that is unfinished is still being typed: the list keeps its rows, and only enter says why.
    fn refuse(&mut self, before: Option<Refused>, refusal: run::Refusal) {
        if matches!(refusal, run::Refusal::Unfinished(_)) {
            return;
        }
        let shown = before.is_some_and(|before| before.shown);
        self.refused = Some(Refused {
            message: refusal.message(),
            due: Instant::now() + self.config.debounce,
            shown,
        });
    }

    /// Why the line won't run, once the list shows it in place of its rows.
    pub(crate) fn refusal(&self) -> Option<&str> {
        self.refused
            .as_ref()
            .filter(|refused| refused.shown)
            .map(|refused| refused.message.as_str())
    }

    /// Edit the line as `key` says.
    fn key(&mut self, key: crossterm::event::KeyEvent) {
        if self.line.key(key) {
            self.line_changed();
        }
    }

    /// Insert `text` at the text cursor.
    fn paste(&mut self, text: &str) {
        if self.line.paste(text) {
            self.line_changed();
        }
    }

    /// Run the line's command if it is due to, or, with `now`, if it is to run at all; or show
    /// why it won't run, if that is due to be shown.
    fn run_if_due(&mut self, now: bool) {
        if let Some(refused) = &mut self.refused
            && (now || Instant::now() >= refused.due)
        {
            refused.shown = true;
        }
        if self
            .due
            .as_ref()
            .is_some_and(|(_, due)| now || Instant::now() >= *due)
            && let Some((job, _)) = self.due.take()
        {
            self.start(job);
        }
    }

    fn start(&mut self, job: Job) {
        self.listed = Some(job.text.clone());
        self.list.run(job);
    }

    /// Whether the list is the output of the line's command as it is, or is to be once a run
    /// that is due has run.
    fn is_current(&self) -> bool {
        match &self.parsed {
            Ok(parsed) => {
                self.listed.as_deref() == Some(parsed.command.as_str())
                    || self.due.is_some()
                    || !matches!(self.source, Source::Line)
            }
            Err(_) => false,
        }
    }

    /// Run the line's command, as enter does, making the line live; or what is wrong with the
    /// line, or why its command won't run.
    fn submit(&mut self) -> Result<(), String> {
        // The list says why the line won't run, as enter does.
        if let Some(refused) = &mut self.refused {
            refused.shown = true;
        }
        let parsed = self.parsed.clone().map_err(|why| why.message())?;
        if parsed.command == line::STDIN && self.listed.as_deref() == Some(line::STDIN) {
            return Ok(());
        }
        let job = run::live(
            &parsed,
            &self.config.pipeline,
            self.config.runs_empty,
            &self.models,
        )
        .map_err(|refusal| refusal.message())?;
        self.live = true;
        if let Some(job) = job {
            self.start(job);
        }
        self.line_changed();
        Ok(())
    }

    /// Move the text cursor to the line's next tab stop, or with `back` the one before, going
    /// round: in a live line, the end of the command and of the filter's terms
    /// ([`line::Parsed::stops`]).
    fn move_to_stop(&mut self, back: bool) {
        let Ok(parsed) = &self.parsed else {
            return;
        };
        if !self.live {
            return;
        }
        let stops = parsed.stops();
        let at = self.line.position();
        let to = match back {
            false => stops.iter().find(|&&stop| stop > at).or(stops.first()),
            true => stops.iter().rev().find(|&&stop| stop < at).or(stops.last()),
        };
        if let Some(&to) = to {
            self.line.move_to(to);
        }
    }

    fn history_kind(&self) -> HistoryKind {
        HistoryKind::PipelineApp(self.config.name.clone(), "line")
    }

    /// The line to remember as typed, if it was edited.
    fn typed_to_remember(&self) -> Option<(HistoryKind, String)> {
        let text = self.line.text();
        (text != self.first_line && !text.trim().is_empty())
            .then(|| (self.history_kind(), text.to_owned()))
    }

    /// The fields of the selected item, with what was chosen in the app before this one as
    /// `chosen`: in the tree, a file's path as `text` and as `file`, with
    /// no line, and nothing for a directory. None while the list says why the line won't run in
    /// place of its rows.
    fn selected_fields(&self) -> Option<HashMap<String, String>> {
        let mut fields = match &self.tree {
            None if self.refusal().is_some() => None,
            Some(tree) => tree
                .selected_path()
                .filter(|path| !path.ends_with('/'))
                .map(|path| {
                    [
                        ("text".to_owned(), path.clone()),
                        ("file".to_owned(), path),
                        ("line".to_owned(), String::new()),
                    ]
                    .into()
                }),
            None => self.list.selected_item().map(|item| item.fields.clone()),
        }?;
        if let Some(chosen) = &self.config.chosen {
            fields.insert("chosen".to_owned(), chosen.clone());
        }
        Some(fields)
    }

    /// What the selected item's preview is to show, if the app has a preview and an item is
    /// selected.
    fn wanted(&self) -> Option<Wanted> {
        Wanted::of(&self.config, &self.selected_fields()?, &self.root)
    }

    /// Switch between the list and the tree, changing how the files are gone through but not
    /// which is selected. Returns what could not be read of the directories unfolded.
    fn toggle_tree(&mut self) -> Vec<String> {
        if let Some(tree) = self.tree.take() {
            // Back in the list, on the entry the tree's cursor is on, if the list has it.
            if let Some(path) = tree.selected_path() {
                self.list.select(&path);
                if let Some(dir) = path.strip_suffix('/') {
                    self.list.select(dir);
                }
            }
            return vec![];
        }
        // The tree is of the files the rows lead to.
        if !matches!(self.list.kind(), Some(Kind::Paths | Kind::Matches)) {
            return vec![];
        }
        let Some(mut path) = self.list.selected_item().map(|item| item.path().to_owned()) else {
            return vec![];
        };
        if !path.ends_with('/') && self.root.join(&path).is_dir() {
            path.push('/');
        }
        // Not moving anywhere: the tree unfolded down to the selected entry, on it.
        let (tree, unreadable) = Tree::at(&path, self.list.paths(), self.root.clone());
        self.tree = Some(tree);
        self.tree_of = self.list.version();
        unreadable
    }

    /// The path typed in the tree, from the tree's root, and whether it is on disk; or why it
    /// can't be gone to.
    fn typed_path(&self) -> Result<(String, bool), String> {
        let path = self.tree.as_ref().unwrap().typed.path()?;
        let on_disk = self.root.join(&path).exists();
        Ok((path, on_disk))
    }

    /// enter on `path`, typed in the tree: go to it if it is on disk, else create it, a directory
    /// if it ends in `/`, shown unfolded, else an empty file, in directories made as needed.
    /// Returns what was done, and what could not be read of the directories unfolded; or why it
    /// couldn't be created, keeping what is typed.
    fn enter_typed_path(&mut self, mut path: String) -> Result<(Entered, Vec<String>), String> {
        let tree = self.tree.as_mut().unwrap();
        let on_disk = self.root.join(&path);
        let entered = if on_disk.exists() {
            if on_disk.is_dir() && !path.ends_with('/') {
                path.push('/');
            }
            Entered::WentTo
        } else if path.ends_with('/') {
            std::fs::create_dir_all(&on_disk)
                .map_err(|e| format!("Couldn't create {path}: {e}"))?;
            Entered::CreatedDirectory
        } else {
            create(&on_disk).map_err(|e| format!("Couldn't create {path}: {e}"))?;
            Entered::CreatedFile
        };
        tree.typed.clear();
        let unfold = entered == Entered::CreatedDirectory;
        let unreadable = tree.go_to(&path, unfold, self.list.paths());
        self.tree_of = self.list.version();
        Ok((entered, unreadable))
    }

    /// Whether the selected item is a directory the tree can show, which enter unfolds there,
    /// having no file to open.
    fn selected_is_directory(&self) -> bool {
        self.tree.is_none()
            && matches!(self.list.kind(), Some(Kind::Paths | Kind::Matches))
            && self
                .list
                .selected_item()
                .is_some_and(|item| self.root.join(item.path()).is_dir())
    }

    /// Make the tree's entries again from the list. Returns what could not be read of the
    /// directories unfolded.
    fn refresh_tree(&mut self) -> Vec<String> {
        self.tree_of = self.list.version();
        match &mut self.tree {
            Some(tree) => tree.refresh(self.list.paths()),
            None => vec![],
        }
    }

    /// What was done while away may have changed what the list lists, and what the selected
    /// item's preview shows: the list's command runs again, and a command's preview of the
    /// selected item is rendered again. A file's preview is rendered again only if the file
    /// changed.
    pub(crate) fn came_back(&mut self) {
        self.list.rerun();
        if let Some(wanted @ Wanted::Command { .. }) = self.wanted() {
            self.preview.make_again(&wanted);
        }
    }

    /// The style of the selected row: the screens' selected-line style, with the background of
    /// the line `cat-command` highlights, as in rgi.
    pub(crate) fn selected_style(&self, config: &crate::config::Config) -> crate::style::Style {
        let mut style = crate::style::Style::from(&config.style.selection_line);
        if let Some(bg) = self.selected_background {
            style.bg = Some(bg);
        }
        style
    }

    /// Whether the app has a preview: without one, the screen under the pipeline app is drawn in
    /// its place.
    pub(crate) fn has_preview(&self) -> bool {
        self.config.preview.is_some()
    }

    /// Whether a preview is being rendered, the list is being filled, the line's command is to
    /// run, or the list is to say why it won't.
    fn is_waiting(&self) -> bool {
        self.preview.is_pending()
            || self.list.is_busy()
            || self.due.is_some()
            || self.refused.as_ref().is_some_and(|refused| !refused.shown)
    }

    /// Show the line `step` lines along the history, if stepping through it.
    fn step_history(&mut self, step: isize) {
        let Some(history) = &mut self.history else {
            return;
        };
        let text = history.step(self.line.text(), step).to_owned();
        let end = text.chars().count();
        self.line = Line::new(text, end, None);
        self.line_changed();
    }
}

/// Make the empty file `path`, and any directories it is in.
fn create(path: &std::path::Path) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map(|_| ())
}

/// How many rows of a list are kept in view above and below the cursor, where the list is tall
/// enough: fzf's `--scroll-off` and its default.
const SCROLL_OFF: usize = 3;

/// The first of `count` items to show in `rows`, the first shown before having been `first`: as
/// in fzf, the list moves only as far as keeps the cursor in view with [`SCROLL_OFF`] rows
/// around it (or half the rows, in a short list), and never past its end.
pub(crate) fn scrolled(first: usize, cursor: usize, count: usize, rows: usize) -> usize {
    if rows == 0 || count <= rows {
        return 0;
    }
    let around = SCROLL_OFF.min(rows / 2);
    let mut first = first;
    // Rows enough above the cursor, then below it, which wins where both cannot be had.
    first = first.min(cursor.saturating_sub(around));
    first = first.max((cursor + around + 1).saturating_sub(rows));
    first.min(count - rows)
}

/// The rows of a terminal `rows` high that a pipeline app's list takes, and those left for the
/// preview above it, after the input row, the lines above and below it, and `below` rows of
/// panels.
pub(crate) fn rows(rows: u16, below: u16) -> (u16, u16) {
    let list = (rows * LIST_SHARE / 100).max(LIST_MIN_ROWS);
    let preview = rows.saturating_sub(list + 3 + below);
    (list, preview)
}

/// The pipeline app on top of the screen stack, if one is.
fn pipeline_app_mut(app: &mut App) -> Option<&mut PipelineApp> {
    app.state.screens.last_mut()?.pipeline_app.as_deref_mut()
}

/// The params a preview of `size` renders with: the width of the terminal and the rows the
/// preview has of it.
fn preview_params(app: &App, size: (u16, u16)) -> RenderParams {
    let (_, preview_rows) = rows(size.1, 0);
    app.render_params((size.0, preview_rows))
}

/// Take the previews that have arrived and, if `settled`, with no keys waiting to be handled,
/// run the command if it is due to and start the selected item's preview.
pub(crate) fn update(app: &mut App, term: &Term, settled: bool) -> Res<()> {
    if pipeline_app_mut(app).is_none() {
        return Ok(());
    }
    let size = term.size().map_err(crate::error::Error::Term)?;
    let repo: Option<Rc<git2::Repository>> = app.state.repo.clone();
    // Taken from its screen until it is updated, so that the params can be made from the app
    // meanwhile.
    let mut taken = app.screen_mut().pipeline_app.take().unwrap();
    let pipeline_app = &mut *taken;
    // Made only if a preview is rendered or shown, as making them reads the user's config.
    let params = std::cell::LazyCell::new(|| preview_params(app, size));
    // Whether something shown may change without an event: what is waited for before this update,
    // so that what its end changes is drawn, or after it. A list not yet matched is one.
    let changing =
        |pipeline_app: &PipelineApp| pipeline_app.is_waiting() || !pipeline_app.list.is_settled();
    let was_changing = changing(pipeline_app);
    if settled {
        pipeline_app.run_if_due(false);
    }
    pipeline_app.list.tick();
    // What can't be read of a directory was said as it was unfolded.
    if pipeline_app.tree.is_some() && pipeline_app.tree_of != pipeline_app.list.version() {
        pipeline_app.refresh_tree();
    }
    let wanted = pipeline_app.wanted();
    let arrived = pipeline_app
        .preview
        .take_arrived(wanted.as_ref(), repo.as_ref(), &params);
    let shown = settled && pipeline_app.preview.show(wanted, repo.as_ref(), &params);
    let redraw = arrived || shown || was_changing || changing(pipeline_app);
    drop(params);
    app.screen_mut().pipeline_app = Some(taken);
    if redraw {
        app.stage_redraw();
    }
    Ok(())
}

/// Whether the pipeline app on top of the screen stack is waiting for a preview, its list or a run.
pub(crate) fn is_waiting(app: &App) -> bool {
    app.state
        .screens
        .last()
        .and_then(|screen| screen.pipeline_app.as_deref())
        .is_some_and(PipelineApp::is_waiting)
}
