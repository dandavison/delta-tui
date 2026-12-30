//! A pipeline app's preview of its selected item, rendered on another thread, so that the pipeline
//! app never waits for it. A preview that arrives for an item the cursor has left is kept for when
//! the cursor comes back, but not shown, and the last preview stays on screen until the next one
//! arrives, or, if that takes longer than [`crate::term::BUSY_DELAY`], until then a spinner and
//! what is being run.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::mpsc;
use std::time::{Instant, SystemTime};

use crate::{
    diff_renderer::Killer,
    items::{RenderParams, RenderedRow},
    screen::{
        Screen,
        pager::{self, RenderedFile},
    },
};

use super::config;

/// How many of a file's lines its preview shows, at most, from its first or from a little above
/// the line it is at: enough to fill any preview, without rendering all of a large file.
pub(crate) const PREVIEW_LINES: usize = 1000;

/// When and how big a file was, to tell whether it has changed since its preview was made.
type Stamp = Option<(SystemTime, u64)>;

fn stamp(path: &Path) -> Stamp {
    let metadata = std::fs::metadata(path).ok()?;
    Some((metadata.modified().ok()?, metadata.len()))
}

/// What the selected item's preview is to show.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub(crate) enum Wanted {
    /// The file at `path`, at `line`.
    File { path: String, line: Option<u32> },
    /// What `command` prints, rendered as markdown if `markdown`.
    Command { command: String, markdown: bool },
}

impl Wanted {
    /// What is run to make the preview: its command, or the file's path.
    pub(crate) fn what(&self) -> &str {
        match self {
            Self::File { path, .. } => path,
            Self::Command { command, .. } => command,
        }
    }

    /// What the preview of `app`, if it has one, shows for the item with `fields`, its paths from
    /// `root`; none for a directory.
    pub(crate) fn of(
        app: &config::PipelineAppConfig,
        fields: &HashMap<String, String>,
        root: &Path,
    ) -> Option<Self> {
        // A row without a field the preview uses, as a row of another kind than the app expects
        // may be (`ls -l`'s in files), has no preview.
        let (command, markdown) = match app.preview.as_ref()? {
            config::Preview::File { path, line } => {
                let path = config::fill(path, fields, false).ok()?;
                let line = match line.as_ref().map(|line| config::fill(line, fields, false)) {
                    Some(Err(_)) => return None,
                    Some(Ok(line)) => line.parse().ok(),
                    None => None,
                };
                // A directory, as `git ls-files` lists a submodule, has no preview, as in the tree.
                if root.join(&path).is_dir() {
                    return None;
                }
                return Some(Self::File { path, line });
            }
            config::Preview::Markdown(command) => (command, true),
            config::Preview::Rows(command) => (command, false),
        };
        let command = config::fill(command, fields, true).ok()?;
        Some(Self::Command { command, markdown })
    }
}

/// A preview as it is drawn.
pub(crate) enum View {
    Screen(Box<Screen>),
    /// Rows drawn as they were printed, from the row `top`, as the mouse wheel scrolled them.
    Rows {
        rows: Rc<[RenderedRow]>,
        top: usize,
    },
    Error(String),
}

/// What a preview renders to, on another thread.
enum Rendered {
    File(RenderedFile),
    Rows(Vec<RenderedRow>),
}

/// A rendered preview as the cache keeps it, shared by each view made from it.
#[derive(Clone)]
enum Content {
    File(Rc<RenderedFile>),
    Rows(Rc<[RenderedRow]>),
}

impl From<Rendered> for Content {
    fn from(rendered: Rendered) -> Self {
        match rendered {
            Rendered::File(file) => Content::File(Rc::new(file)),
            Rendered::Rows(rows) => Content::Rows(rows.into()),
        }
    }
}

/// A preview rendered for a file as it was at `stamp`, or for a command.
#[derive(Clone)]
struct Made {
    stamp: Stamp,
    content: Result<Content, String>,
}

struct Shown {
    wanted: Wanted,
    stamp: Stamp,
    view: View,
    /// Whether it is to be made again, though shown until the new one arrives.
    stale: bool,
}

/// A preview being rendered on another thread.
struct Pending {
    wanted: Wanted,
    stamp: Stamp,
    /// Which render it is, so that what a render killed sends is not taken for a later one's.
    generation: u64,
    killer: Killer,
    started: Instant,
}

impl Drop for Pending {
    /// A preview no longer waited for, because the cursor has moved on or the pipeline app has
    /// closed, is not rendered to the end.
    fn drop(&mut self) {
        self.killer.kill();
    }
}

/// A preview rendered on another thread.
struct Arrived {
    generation: u64,
    stamp: Stamp,
    content: Result<Rendered, String>,
}

pub(crate) struct Preview {
    /// The directory the items' paths are from, where commands run.
    root: PathBuf,
    shown: Option<Shown>,
    pending: Option<Pending>,
    /// Each preview as last rendered, by what it shows.
    cache: HashMap<Wanted, Made>,
    generation: u64,
    sender: mpsc::Sender<Arrived>,
    receiver: mpsc::Receiver<Arrived>,
}

impl Preview {
    pub(crate) fn new(root: PathBuf) -> Self {
        let (sender, receiver) = mpsc::channel();
        Self {
            root,
            shown: None,
            pending: None,
            cache: HashMap::new(),
            generation: 0,
            sender,
            receiver,
        }
    }

    /// The preview on screen, if any.
    pub(crate) fn view(&self) -> Option<&View> {
        self.shown.as_ref().map(|shown| &shown.view)
    }

    pub(crate) fn view_mut(&mut self) -> Option<&mut View> {
        self.shown.as_mut().map(|shown| &mut shown.view)
    }

    /// Whether the preview on screen is of a file at a line, where its cursor is, as in the file
    /// view the item opens.
    pub(crate) fn is_at_a_line(&self) -> bool {
        self.shown
            .as_ref()
            .is_some_and(|shown| matches!(shown.wanted, Wanted::File { line: Some(_), .. }))
    }

    /// Whether a preview is being rendered.
    pub(crate) fn is_pending(&self) -> bool {
        self.pending.is_some()
    }

    /// What is being rendered for the selected item, once it has taken longer than
    /// [`crate::term::BUSY_DELAY`], while what is on screen, if anything, is another item's.
    pub(crate) fn loading(&self) -> Option<&Wanted> {
        let pending = self.pending.as_ref()?;
        let another = self
            .shown
            .as_ref()
            .is_none_or(|shown| shown.wanted != pending.wanted);
        (another && pending.started.elapsed() >= crate::term::BUSY_DELAY).then_some(&pending.wanted)
    }

    /// Render `wanted` again when it is next wanted, showing it as it is until then.
    pub(crate) fn make_again(&mut self, wanted: &Wanted) {
        self.cache.remove(wanted);
        if let Some(shown) = &mut self.shown
            && shown.wanted == *wanted
        {
            shown.stale = true;
        }
    }

    /// Show `wanted`: as it is if it is still current, from the cache if that is, or else
    /// rendered on another thread, unless it is being rendered already. With nothing wanted, show
    /// nothing. A preview being rendered for another item is no longer waited for. Returns whether
    /// what is shown changed.
    pub(crate) fn show(
        &mut self,
        wanted: Option<Wanted>,
        repo: Option<&Rc<git2::Repository>>,
        params: &impl std::ops::Deref<Target = RenderParams>,
    ) -> bool {
        let Some(wanted) = wanted else {
            self.pending = None;
            return self.shown.take().is_some();
        };
        let now = match &wanted {
            Wanted::File { path, .. } => stamp(&self.root.join(path)),
            _ => None,
        };
        let shown = |view| Shown {
            wanted: wanted.clone(),
            stamp: now,
            view,
            stale: false,
        };
        if self
            .shown
            .as_ref()
            .is_some_and(|shown| shown.wanted == wanted && shown.stamp == now && !shown.stale)
        {
            self.pending = None;
            return false;
        }
        if let Some(made) = self.cache.get(&wanted).filter(|made| made.stamp == now) {
            self.shown = Some(shown(view(made.content.clone(), &wanted, repo, params)));
            self.pending = None;
            return true;
        }
        if self
            .pending
            .as_ref()
            .is_some_and(|pending| pending.wanted == wanted && pending.stamp == now)
        {
            return false;
        }
        self.render(wanted, now, repo, params);
        false
    }

    /// Render `wanted`, of a file as it was at `now`, on another thread, in place of any being
    /// rendered.
    fn render(
        &mut self,
        wanted: Wanted,
        now: Stamp,
        repo: Option<&Rc<git2::Repository>>,
        params: &RenderParams,
    ) {
        self.generation += 1;
        let generation = self.generation;
        let killer = Killer::default();
        self.pending = Some(Pending {
            wanted: wanted.clone(),
            stamp: now,
            generation,
            killer: killer.clone(),
            started: Instant::now(),
        });
        let sender = self.sender.clone();
        let root = self.root.clone();
        // The pipeline app may have closed by the time it arrives.
        let send = move |stamp, content| {
            let _ = sender.send(Arrived {
                generation,
                stamp,
                content,
            });
        };
        match wanted {
            Wanted::File { path, line } => {
                let disk_path = root.join(&path);
                let lines = PREVIEW_LINES.max(line.unwrap_or(0) as usize + PREVIEW_LINES / 10);
                let renderer = pager::file_renderer(
                    &params.config,
                    repo.map(Rc::as_ref),
                    params,
                    &disk_path,
                    &path,
                    Some(lines),
                    line,
                );
                std::thread::spawn(move || {
                    let stamp = stamp(&disk_path);
                    let content = pager::render_file(renderer, &disk_path, &path, lines, &killer);
                    send(stamp, content.map(Rendered::File));
                });
            }
            Wanted::Command { command, markdown } => {
                let markdown = markdown.then(|| {
                    (
                        params.config.general.markdown_renderer.clone(),
                        params.width(),
                        params.features.to_vec(),
                    )
                });
                std::thread::spawn(move || {
                    send(None, run_preview(&command, &root, markdown, &killer));
                });
            }
        }
    }

    /// Take the previews that have arrived, showing the one `wanted`, and say whether it was.
    pub(crate) fn take_arrived(
        &mut self,
        wanted: Option<&Wanted>,
        repo: Option<&Rc<git2::Repository>>,
        params: &impl std::ops::Deref<Target = RenderParams>,
    ) -> bool {
        let mut shown = false;
        while let Ok(arrived) = self.receiver.try_recv() {
            let Some(pending) = self
                .pending
                .take_if(|pending| pending.generation == arrived.generation)
            else {
                continue;
            };
            let made = Made {
                stamp: arrived.stamp,
                content: arrived.content.map(Content::from),
            };
            self.cache.insert(pending.wanted.clone(), made.clone());
            if wanted == Some(&pending.wanted) {
                self.shown = Some(Shown {
                    view: view(made.content, &pending.wanted, repo, params),
                    wanted: pending.wanted.clone(),
                    stamp: made.stamp,
                    stale: false,
                });
                shown = true;
            }
        }
        shown
    }
}

/// Run a preview's `command` in `root`, and render what it prints as markdown with `markdown`'s
/// renderer, width and features if given.
fn run_preview(
    command: &str,
    root: &Path,
    markdown: Option<(crate::config::MarkdownRenderer, usize, Vec<String>)>,
    killer: &Killer,
) -> Result<Rendered, String> {
    let mut cmd = Command::new("sh");
    cmd.arg("-c").arg(command).current_dir(root);
    let output = crate::diff_renderer::run_command(cmd, None, killer)
        .map_err(|failure| failure.of_command(command))?;
    let output = match markdown {
        None => output,
        Some((renderer, width, features)) => renderer
            .render(
                &output,
                width,
                "",
                crate::config::MarkdownSubject::Comment,
                &features,
            )
            .unwrap_or_else(|| Err("No markdown renderer is set".to_owned()))?,
    };
    let rows = crate::diff_renderer::parse_ansi_lines(&output)
        .lines
        .iter()
        .map(crate::items::rendered_spans)
        .collect();
    Ok(Rendered::Rows(rows))
}

/// The view of `content`, the preview `wanted`: a file's at its line.
fn view(
    content: Result<Content, String>,
    wanted: &Wanted,
    repo: Option<&Rc<git2::Repository>>,
    params: &RenderParams,
) -> View {
    match content {
        Err(message) => View::Error(message),
        Ok(Content::Rows(rows)) => View::Rows { rows, top: 0 },
        Ok(Content::File(file)) => {
            let screen = pager::rendered(repo.cloned(), params.clone(), file);
            match screen {
                Ok(mut screen) => {
                    // As fzf's preview does, a long line is cut, each line taking one row.
                    screen.cut_rows = true;
                    if let Wanted::File {
                        line: Some(line), ..
                    } = wanted
                    {
                        screen.select_matching(crate::ops::pr::is_new_line(*line));
                    }
                    View::Screen(Box::new(screen))
                }
                Err(error) => View::Error(error.to_string()),
            }
        }
    }
}
