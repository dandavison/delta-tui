//! The screen gitu shows as git's pager: a patch that arrived on stdin rather than
//! one gitu asked git for.
//!
//! Set as git's pager, gitu is handed the very bytes `git diff` / `git show`
//! produce, so the patch text is the source of truth exactly as it is
//! everywhere else — the difference is only where it came from. git colours
//! what it writes to a pager, so the text is stripped of ANSI before it is
//! parsed; the colours in the view are the renderer's, applied afterwards.

use super::{Items, Screen, streamed_items};
use crate::style::{Modifier, Style};
use crate::{
    Res,
    calling_process::{GitCommand, Stat},
    config::{Config, FileFoldedStyle, StartFolded},
    error::Error,
    git::diff::{Diff, DiffType, Display},
    gitu_diff,
    item_data::ItemData,
    items::{self, Item, RenderParams},
    stream::{Input, Snapshot, Stream, Streams},
};
use git2::Repository;
use regex::Regex;
use std::{cell::RefCell, rc::Rc, sync::Arc};

/// What git handed gitu as its pager: its output, and the argv of the command
/// that produced it where gitu could find it.
pub struct Paged {
    pub text: String,
    pub git_argv: Option<Vec<String>>,
    /// Where git ran the command, relative to the repository's root (see
    /// [`GitCommand::prefix`]). With no `git_argv`, set only if `text` is paths git listed
    /// relative to there.
    pub prefix: String,
    /// Whether reading the input stopped at the byte limit rather than at its
    /// end (see [`crate::capped_input::Capped`]).
    pub truncated: bool,
}

/// The view of what git piped, or of the command git ran, with the workspace's threads where it
/// shows the working tree or commits.
pub(crate) fn create(
    repo: Option<Rc<Repository>>,
    workspace_root: Option<std::path::PathBuf>,
    params: RenderParams,
    paged: Paged,
) -> Res<Screen> {
    let source = Source::of(paged, &params.config.general.hide);
    let threads = if let Some(repo) = repo.as_deref() {
        if repo.workdir().is_some()
            && let Some(git) = source.git_command()
        {
            let git = git.borrow();
            if git.is_workdir_diff(repo) {
                Some(crate::ops::pr::open_workspace_threads(repo)?)
            } else if git.is_commit_view() {
                Some(crate::ops::pr::open_commit_threads(repo, git.is_log())?)
            } else {
                None
            }
        } else {
            None
        }
    } else if matches!(source, Source::Patch { .. })
        && let Some(root) = workspace_root
    {
        Some(crate::ops::pr::open_workspace_threads_for_root(root)?)
    } else {
        None
    };
    of_source(repo, params, source, threads)
}

/// A screen showing the file at `disk_path` whole (displayed as `display_path`), as a patch every
/// line of which is context, so that its lines are numbered and take `threads` as a diff's do.
/// Works with or without a git repository.
pub(crate) fn whole(
    repo: Option<Rc<Repository>>,
    params: RenderParams,
    disk_path: std::path::PathBuf,
    display_path: String,
    threads: Rc<crate::threads::OpenThreads>,
) -> Res<Screen> {
    let source = Source::File {
        disk_path,
        display_path,
    };
    of_source(repo, params, source, Some(threads))
}

/// A file's first lines, as rendered on another thread for a pipeline app's preview: the patch the
/// rendered rows stand for, and what the renderer printed.
pub(crate) struct RenderedFile {
    pub(crate) patch: String,
    pub(crate) rendered: Result<String, String>,
}

/// The first `lines` of the file at `disk_path`, rendered as the file view renders it, for a
/// pipeline app's preview. It runs on another thread, so it takes only what can be sent there: the
/// [`file_renderer`] the main thread chose for it.
pub(crate) fn render_file(
    renderer: FileRenderer,
    disk_path: &std::path::Path,
    display_path: &str,
    lines: usize,
    killer: &crate::diff_renderer::Killer,
) -> Result<RenderedFile, String> {
    let raw = whole_file_content(disk_path, display_path).map_err(|e| e.to_string())?;
    let raw: String = raw
        .lines()
        .take(lines)
        .map(|line| format!("{line}\n"))
        .collect();
    let patch = whole_file_patch(display_path, &raw);
    let rendered = renderer.render(&raw, &patch, display_path, killer);
    Ok(RenderedFile { patch, rendered })
}

/// What renders a file whole: chosen, and its command built, on the main thread, to be run there
/// or on another.
pub(crate) enum FileRenderer {
    Markdown {
        renderer: crate::config::MarkdownRenderer,
        width: usize,
        features: Vec<String>,
    },
    /// `cat-command`.
    Command(std::process::Command),
    /// The diff renderer, given the file as a patch.
    Patch(std::process::Command),
    None,
}

impl FileRenderer {
    /// What renders `raw`, the text of the file `display_path`, whose patch is `patch`.
    fn render(
        self,
        raw: &str,
        patch: &str,
        display_path: &str,
        killer: &crate::diff_renderer::Killer,
    ) -> Result<String, String> {
        match self {
            FileRenderer::Markdown {
                renderer,
                width,
                features,
            } => renderer
                .render(
                    raw,
                    width,
                    display_path,
                    crate::config::MarkdownSubject::File,
                    &features,
                )
                .unwrap_or_else(|| Err("the markdown renderer is not set".to_owned())),
            FileRenderer::Command(command) => {
                crate::diff_renderer::run_renderer(command, None, killer)
            }
            FileRenderer::Patch(command) => {
                crate::diff_renderer::run_renderer(command, Some(patch), killer)
            }
            FileRenderer::None => Err("no renderer for files is set".to_owned()),
        }
    }
}

/// What renders the file `display_path` at `disk_path` whole, as the file view and a pipeline app's
/// preview do, asking for only its first `lines` if given, and with the line `highlight`
/// highlighted.
pub(crate) fn file_renderer(
    config: &Config,
    repo: Option<&Repository>,
    params: &RenderParams,
    disk_path: &std::path::Path,
    display_path: &str,
    lines: Option<usize>,
    highlight: Option<u32>,
) -> FileRenderer {
    // A line to highlight is in the file's source, so markdown is shown as source then.
    if highlight.is_none()
        && crate::diff_renderer::is_markdown_path(display_path)
        && !params.features.iter().any(|f| f == "-render-markdown")
        && config.general.markdown_renderer.is_set()
    {
        return FileRenderer::Markdown {
            renderer: config.general.markdown_renderer.clone(),
            width: params.width(),
            features: params.features.to_vec(),
        };
    }
    let dir = repo.and_then(|r| r.workdir());
    let renderer = &config.general.diff_renderer;
    if let Some(command) = crate::diff_renderer::file_renderer_command(
        &renderer.cat_command,
        params,
        dir,
        display_path,
        disk_path,
        lines,
        highlight,
    ) {
        return FileRenderer::Command(command);
    }
    match crate::diff_renderer::renderer_command(&renderer.command, params, dir) {
        Some(command) => FileRenderer::Patch(command),
        None => FileRenderer::None,
    }
}

/// The file view's rows for `file`, rendered ahead of time (see [`render_file`]).
pub(crate) fn rendered(
    repo: Option<Rc<Repository>>,
    params: RenderParams,
    file: Rc<RenderedFile>,
) -> Res<Screen> {
    of_source(repo, params, Source::Rendered(file), None)
}

fn of_source(
    repo: Option<Rc<Repository>>,
    params: RenderParams,
    source: Source,
    threads: Option<Rc<crate::threads::OpenThreads>>,
) -> Res<Screen> {
    let starts_folded = params.config.general.start_folded == StartFolded::On;
    let git_command = source.git_command();
    let screen_repo = repo.clone();

    let mut screen = Screen::streamed(
        params,
        threads,
        Box::new(move |params: RenderParams| {
            // The config in force when the rows are built, which follows the features in force.
            let config = Arc::clone(&params.config);
            if params.streaming {
                source.first_items(&config, repo.as_ref(), &params)
            } else {
                source
                    .items(&config, repo.as_deref(), &params)
                    .map(Items::from)
            }
        }),
    )?;
    screen.git_command = git_command;
    let lazy_difftastic = starts_folded
        || screen
            .git_command
            .as_ref()
            .is_some_and(|git| git.borrow().stat() == Stat::Folded);
    if lazy_difftastic && let Some(screen_repo) = screen_repo {
        screen.enable_lazy_difftastic(screen_repo);
    }
    // With its files folded there is no hunk to start on; the first file is
    // where the one wanted is chosen from.
    if !matches!(screen.get_selected_item().data, ItemData::Hunk { .. }) {
        screen.select_matching(|data| matches!(data, ItemData::Delta { .. }));
    }

    Ok(screen)
}

/// The view `git show <reference>` gives with gitu as git's pager.
pub(crate) fn show(repo: Rc<Repository>, params: RenderParams, reference: &str) -> Res<Screen> {
    let git_argv = ["git", "show"]
        .into_iter()
        .chain(params.config.general.show_args.iter().map(String::as_str))
        .chain([reference])
        .map(String::from)
        .collect();
    live(repo, params, git_argv)
}

/// The view `git log` gives with gitu as git's pager: of `revs`, or of `HEAD`
/// if there are none, at most `limit` commits, and only those whose message
/// matches `msg_regex`.
pub(crate) fn log(
    repo: Rc<Repository>,
    params: RenderParams,
    limit: usize,
    revs: Vec<String>,
    msg_regex: Option<&Regex>,
) -> Res<Screen> {
    let mut git_argv: Vec<String> = ["git", "log"]
        .into_iter()
        .map(String::from)
        .chain(params.config.general.log_args.iter().cloned())
        .collect();
    // "No limit" is `u32::MAX`, which git rejects as not an integer; leaving the
    // option off is what an unrepresentable limit means anyway.
    if let Ok(limit) = i32::try_from(limit) {
        git_argv.push(format!("-n{limit}"));
    }
    if let Some(regex) = msg_regex {
        git_argv.push("--extended-regexp".into());
        git_argv.push(format!("--grep={regex}"));
    }
    git_argv.extend(revs);
    live(repo, params, git_argv)
}

/// The view of a git command gitu runs itself, as though git had been run with
/// gitu as its pager.
pub(crate) fn live(
    repo: Rc<Repository>,
    params: RenderParams,
    git_argv: Vec<String>,
) -> Res<Screen> {
    live_in(repo, params, git_argv, String::new())
}

/// A review's screen, with its threads, switching between its full diff, its since-last-reviewed
/// diff, and its guided walkthrough view on rebuild.
pub(crate) fn review(
    repo: Rc<Repository>,
    params: RenderParams,
    pr: Rc<crate::pr::OpenThreads>,
    git_argv: Vec<String>,
) -> Res<Screen> {
    let git = GitCommand::of(git_argv)
        .ok_or_else(|| Error::LocalPr("Invalid git diff command".into()))?;
    let mut patterns = git.file_patterns();
    patterns.extend(
        params
            .config
            .general
            .hide
            .iter()
            .map(|glob| format!("!{glob}")),
    );
    let source = Source::Pr {
        pr: Rc::clone(&pr),
        git: Rc::new(RefCell::new(git.asking_for(&patterns))),
    };
    let mut screen = of_source(Some(repo), params, source, Some(pr))?;
    // A review starts on its first file, not on the first hunk as other diffs do, with the PR's
    // title and description above it in view when they fit.
    screen.select_matching_from_top(|data| matches!(data, ItemData::Delta { .. }));
    Ok(screen)
}

/// [`live`], for a command run in `prefix` (see [`GitCommand::prefix`]).
pub(crate) fn live_in(
    repo: Rc<Repository>,
    params: RenderParams,
    git_argv: Vec<String>,
    prefix: String,
) -> Res<Screen> {
    create(
        Some(repo),
        None,
        params,
        Paged {
            text: String::new(),
            git_argv: Some(git_argv),
            prefix,
            truncated: false,
        },
    )
}

/// Read the UTF-8 contents of `disk_path`. A missing, binary, or non-UTF-8 file is an error, as it
/// has no lines to show.
fn whole_file_content(disk_path: &std::path::Path, display_path: &str) -> Res<String> {
    let bytes = match std::fs::read(disk_path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(Error::LocalPr(format!(
                "{display_path} does not exist on disk"
            )));
        }
        Err(e) => return Err(Error::LocalPr(format!("Couldn't read {display_path}: {e}"))),
    };
    if bytes.iter().take(8000).any(|&b| b == 0) {
        return Err(Error::LocalPr(format!(
            "{display_path} is binary, which can't be opened"
        )));
    }
    String::from_utf8(bytes).map_err(|_| {
        Error::LocalPr(format!(
            "{display_path} is not UTF-8, which can't be opened"
        ))
    })
}

/// Format `text` at `path` as a unified diff every line of which is context.
fn whole_file_patch(path: &str, text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let mut patch = format!("diff --git a/{path} b/{path}\n--- a/{path}\n+++ b/{path}\n");
    if !lines.is_empty() {
        patch += &format!("@@ -1,{n} +1,{n} @@\n", n = lines.len());
        for line in lines {
            patch += " ";
            patch += line;
            patch += "\n";
        }
    }
    patch
}

/// Where the rows come from each time the screen is rebuilt.
enum Source {
    /// A question git can be put again, gitu having found the command that
    /// produced the patch. Asking again is what makes it a live view — staging
    /// a hunk changes what it shows — and the question itself can be edited,
    /// so what comes back is classified afresh on every ask.
    Live { git: Rc<RefCell<GitCommand>> },
    /// A patch gitu found no command for: a saved patch file, another repo's,
    /// one piped in from a process already gone. It stays as it came, and gitu
    /// structures it.
    Patch { text: String, truncated: bool },
    /// Output with no diff in it: a log, a blame, a grep, a man page. gitu has
    /// no structure of its own to impose, so the renderer draws it and what it
    /// says about the rows it drew decides what they are.
    Unstructured { text: String, truncated: bool },
    /// The file at `disk_path` whole, displayed as `display_path`, read again on each refresh.
    File {
        disk_path: std::path::PathBuf,
        display_path: String,
    },
    /// A file's first lines, rendered ahead of time for a pipeline app's preview.
    Rendered(Rc<RenderedFile>),
    /// A PR screen that renders either its full diff, its since-last-reviewed diff, or its
    /// guided walkthrough chapters depending on `pr.view`.
    Pr {
        pr: Rc<crate::pr::OpenThreads>,
        git: Rc<RefCell<GitCommand>>,
    },
}

impl Source {
    /// The command gitu found is what the patch is: it says what the patch is a
    /// diff of, and so which ops it admits (see [`DiffType`]), and it can be
    /// put again. Without one, the patch stays as it came and gitu structures
    /// whatever of it is a diff.
    ///
    /// The files the user has said to `hide` are dropped from the question
    /// before it is first asked, so the command holds them like any other
    /// pathspec: `:` shows them, and `&` takes them back.
    fn of(paged: Paged, hide: &[String]) -> Self {
        if let Some(git) = paged.git_argv.and_then(GitCommand::of) {
            let git = git.run_in(paged.prefix);
            let mut patterns = git.file_patterns();
            patterns.extend(hide.iter().map(|glob| format!("!{glob}")));

            return Source::Live {
                git: Rc::new(RefCell::new(git.asking_for(&patterns))),
            };
        }

        let file_diffs = gitu_diff::Parser::new(&crate::diff_renderer::strip_ansi(&paged.text))
            .parse_diff()
            .unwrap_or_default();

        if file_diffs.is_empty() {
            return Source::Unstructured {
                text: paged.text,
                truncated: paged.truncated,
            };
        }

        Source::Patch {
            text: paged.text,
            truncated: paged.truncated,
        }
    }

    /// The command being asked, where there is one to edit.
    fn git_command(&self) -> Option<Rc<RefCell<GitCommand>>> {
        match self {
            Source::Live { git, .. } | Source::Pr { git, .. } => Some(Rc::clone(git)),
            Source::Patch { .. }
            | Source::Unstructured { .. }
            | Source::File { .. }
            | Source::Rendered(_) => None,
        }
    }

    /// All of the rows, once the renderer has drawn all of them.
    fn items(
        &self,
        config: &Config,
        repo: Option<&Repository>,
        params: &RenderParams,
    ) -> Res<Vec<Item>> {
        let (stream, shape) = self.start(config, repo, params)?;
        stream.wait_for(usize::MAX);
        built(config, repo, params, &shape, stream.snapshot())
    }

    /// The rows as soon as the renderer has drawn two screenfuls of them, as a
    /// pager shows the first screen of a pipeline, and all of them once it has
    /// drawn the rest.
    fn first_items(
        &self,
        config: &Arc<Config>,
        repo: Option<&Rc<Repository>>,
        params: &RenderParams,
    ) -> Res<Items> {
        let (stream, shape) = self.start(config, repo.map(Rc::as_ref), params)?;
        let (config, repo, built_params) = (Arc::clone(config), repo.cloned(), params.clone());
        streamed_items(Streams(vec![stream]), params, move |mut snapshots| {
            built(
                &config,
                repo.as_deref(),
                &built_params,
                &shape,
                snapshots.remove(0),
            )
        })
    }

    /// Start the output through the renderer: the command put again, or the
    /// text that arrived.
    fn start(
        &self,
        config: &Config,
        repo: Option<&Repository>,
        params: &RenderParams,
    ) -> Res<(Stream, Shape)> {
        let (input, shape, difftastic) = match self {
            Source::Live { git } => {
                let repo = repo.ok_or(Error::NoRepoWorkdir)?;
                let git = git.borrow();
                let stat = git.stat();
                // A diffstat gitu counts is shown as the files of the patch
                // headed by their stat rows, so the patch alone is what is
                // asked for.
                let mut command = match stat {
                    Stat::No => git.command(params.context.as_deref()),
                    Stat::Git => git.command(None),
                    Stat::WithPatch | Stat::Folded => {
                        git.as_patch().command(params.context.as_deref())
                    }
                };
                let workdir = repo.workdir().ok_or(Error::NoRepoWorkdir)?;
                command.current_dir(workdir.join(git.prefix()));
                let difftastic = if params.difftastic
                    && stat == Stat::No
                    && (config.general.start_folded != StartFolded::On || params.difftastic_all)
                {
                    Some(crate::difftastic::Options::of(params, repo))
                } else {
                    None
                };
                let shape = Shape::Diff {
                    diff_type: git.diff_type(),
                    named_commit: true,
                    show_commit: git.show_commit(repo),
                    stat,
                    truncated: false,
                    whole_file: false,
                    images_in: None,
                    log: git.subcommand() == "log",
                };
                (Input::Command(command), shape, difftastic)
            }
            Source::Patch { text, truncated } => {
                let shape = Shape::Diff {
                    diff_type: DiffType::TreeToTree,
                    named_commit: false,
                    show_commit: None,
                    stat: Stat::No,
                    truncated: *truncated,
                    whole_file: false,
                    images_in: None,
                    log: false,
                };
                (Input::Text(text.clone()), shape, None)
            }
            Source::File {
                disk_path,
                display_path,
            } => {
                let raw = whole_file_content(disk_path, display_path)?;
                let patch = whole_file_patch(display_path, &raw);
                let renderer =
                    file_renderer(config, repo, params, disk_path, display_path, None, None);
                match renderer {
                    // The diff renderer streams the patch, as it does a diff's.
                    FileRenderer::Patch(_) | FileRenderer::None => {
                        (Input::Text(patch), whole_file_shape(None), None)
                    }
                    renderer => {
                        let images_in = match renderer {
                            FileRenderer::Markdown { .. }
                                if config.general.inline_images
                                    == crate::config::InlineImages::Sixel =>
                            {
                                disk_path.parent().map(std::path::Path::to_owned)
                            }
                            _ => None,
                        };
                        let rendered = renderer.render(
                            &raw,
                            &patch,
                            display_path,
                            &crate::diff_renderer::Killer::default(),
                        );
                        let stream = Stream::from_rendered(patch, rendered);
                        return Ok((stream, whole_file_shape(images_in)));
                    }
                }
            }
            Source::Rendered(file) => {
                let stream = Stream::from_rendered(file.patch.clone(), file.rendered.clone());
                return Ok((stream, whole_file_shape(None)));
            }
            Source::Unstructured { text, truncated } => (
                Input::Text(text.clone()),
                Shape::Rows {
                    truncated: *truncated,
                },
                None,
            ),
            Source::Pr { pr, git } => {
                let pr_state = pr.pr().expect("Source::Pr has PrState");
                match pr_state.view.get() {
                    crate::pr::PrView::Full => {
                        return Source::Live {
                            git: Rc::clone(git),
                        }
                        .start(config, repo, params);
                    }
                    crate::pr::PrView::Walkthrough => {
                        let repo = repo.ok_or(Error::NoRepoWorkdir)?;
                        let chapters = pr_state.walkthroughs.borrow().clone();
                        let (patch, emitted) =
                            crate::pr::walkthrough::build_combined_diff(repo, &chapters);
                        *pr_state.walkthrough_spans.borrow_mut() = emitted
                            .iter()
                            .map(|e| {
                                let chapter = &chapters[e.chapter_i];
                                let span = &chapter.steps[e.step_i].spans[e.span_i];
                                crate::pr::WalkthroughSpan {
                                    chapter_id: chapter.id.clone(),
                                    step_i: e.step_i,
                                    span_i: e.span_i,
                                    path: span.path.clone(),
                                }
                            })
                            .collect();
                        let shape = Shape::Walkthrough {
                            pr: Rc::clone(pr),
                            chapters,
                            emitted,
                        };
                        (Input::Text(patch), shape, None)
                    }
                }
            }
        };

        let renderer = (!config.general.diff_renderer.command.is_empty())
            .then(|| {
                crate::diff_renderer::renderer_command(
                    &config.general.diff_renderer.command,
                    params,
                    None,
                )
            })
            .flatten();
        let stream = Stream::start_with_difftastic(
            input,
            renderer,
            config.general.max_input_bytes,
            difftastic,
        )
        .map_err(Error::GitDiff)?;
        Ok((stream, shape))
    }
}

/// The shape of a file whole (see [`Source::File`]), whose images in `images_in` are drawn.
fn whole_file_shape(images_in: Option<std::path::PathBuf>) -> Shape {
    Shape::Diff {
        diff_type: DiffType::TreeToTree,
        named_commit: false,
        show_commit: None,
        stat: Stat::No,
        truncated: false,
        whole_file: true,
        images_in,
        log: false,
    }
}

/// What the output is taken to be, and what is said about it besides.
enum Shape {
    /// A patch, or what may be one: what the command put again says is
    /// classified on every ask.
    Diff {
        diff_type: DiffType,
        /// Whether its first line names the commit it is of, as `git show`'s
        /// does.
        named_commit: bool,
        /// Resolved commit OID for `git show` when a custom `--pretty`/`--format` omits the
        /// default `commit <oid>` header line.
        show_commit: Option<String>,
        /// The diffstat the command asks for.
        stat: Stat,
        /// Whether the input it came from was already cut short.
        truncated: bool,
        /// Whether it is a file whole (see [`Source::File`]), which is never folded or headed by
        /// a stat row, as it is the one file, and has no changes.
        whole_file: bool,
        /// The directory a markdown file's images are in, for a file whole whose images are
        /// drawn (see [`crate::inline_image`]).
        images_in: Option<std::path::PathBuf>,
        /// Whether it is a `git log`, whose commits the renderer is expected to mark.
        log: bool,
    },
    /// Output with no diff in it, which the renderer draws.
    Rows { truncated: bool },
    /// Synthesized walkthrough diff rendered through delta and wrapped with chapter/step headers.
    Walkthrough {
        pr: Rc<crate::pr::OpenThreads>,
        chapters: Vec<crate::pr::walkthrough::Walkthrough>,
        emitted: Vec<crate::pr::walkthrough::EmittedSpan>,
    },
}

/// The rows for what the output and the renderer have produced so far.
fn built(
    config: &Config,
    repo: Option<&Repository>,
    params: &RenderParams,
    shape: &Shape,
    snapshot: Snapshot,
) -> Res<Vec<Item>> {
    if let Shape::Walkthrough {
        pr,
        chapters,
        emitted,
    } = shape
    {
        let repo = repo.ok_or(Error::NoRepoWorkdir)?;
        let diff_shape = Shape::Diff {
            diff_type: DiffType::TreeToTree,
            named_commit: false,
            show_commit: None,
            stat: Stat::No,
            truncated: false,
            whole_file: false,
            images_in: None,
            log: false,
        };
        let diff_items = built(config, Some(repo), params, &diff_shape, snapshot)?;
        let dir = repo.workdir().unwrap_or(repo.path());
        let options = crate::ops::pr::comment_options(pr, config, dir, &params.features);
        return Ok(super::threads::build_walkthrough_items(
            diff_items, emitted, chapters, pr, repo, params, &options,
        ));
    }
    if let Some(refused) = snapshot.refused {
        return Err(Error::GitRefusedTheCommand(refused));
    }
    let limit = config.general.max_input_bytes;
    // Without a renderer, or with one that failed, the text is drawn as it
    // arrived.
    let drawn = snapshot.rendered.as_deref().unwrap_or(&snapshot.text);

    // A renderer that failed has drawn nothing; what it failed to draw is
    // shown as it arrived, under what went wrong.
    let failed = snapshot.renderer_failed.clone();
    let (mut items, truncated) = match shape {
        Shape::Rows { truncated } => (rows(repo, drawn), *truncated),
        Shape::Walkthrough { .. } => unreachable!("handled above"),
        Shape::Diff {
            diff_type,
            named_commit,
            show_commit,
            stat,
            truncated,
            whole_file,
            images_in,
            log: _,
        } => {
            let mut items = Vec::new();
            let headed_by_stat = !whole_file
                && (stat.is_counted()
                    || config.general.file_folded_style == FileFoldedStyle::Diffstat);
            let start_folded = config.general.start_folded;
            // Files folded to stat rows are shown before the renderer reaches
            // them; other files are not, and only what the renderer has taken
            // need be parsed. Whether `auto` folds depends on every file there
            // is so far.
            let stat_folded =
                *stat == Stat::Folded || (start_folded == StartFolded::On && headed_by_stat);
            let input = if snapshot.done || stat_folded || start_folded == StartFolded::Auto {
                &snapshot.text
            } else {
                snapshot.taken()
            };
            // The output arrives coloured; the parser reads none of it through
            // the escapes.
            let text = crate::diff_renderer::strip_ansi(input);
            let file_diffs = gitu_diff::Parser::new(&text)
                .parse_patches()
                .unwrap_or_default();
            // What came back has no diff in it: a log, a blame, a grep, a man
            // page. gitu has no structure of its own to impose, so the renderer
            // draws it.
            let patches = items::patches_of(&text, &file_diffs);
            // `git diff --stat` is the patch with its files folded, as a patch
            // is with `start_folded`: always, or with `auto`, a log of patches,
            // or a patch of more than one file that does not fit on the screen.
            // One that has not all arrived is taken not to fit.
            let fold = *stat == Stat::Folded
                || (!whole_file
                    && match start_folded {
                        StartFolded::On => true,
                        StartFolded::Off => false,
                        StartFolded::Auto => {
                            patches.len() > 1
                                || (file_diffs.len() > 1
                                    && (!snapshot.done
                                        || drawn.lines().count() > params.size.1 as usize))
                        }
                    });
            if file_diffs.is_empty() {
                items.extend(rows(repo, drawn));
            } else if patches.len() > 1 {
                // A log of patches. A renderer that does not say which of its
                // rows are which leaves gitu nothing to place them by.
                items.extend(
                    snapshot
                        .rendered
                        .as_deref()
                        .zip(repo)
                        .and_then(|(rendered, repo)| {
                            items::log_of_patches_items(
                                config,
                                params,
                                repo,
                                patches,
                                rendered,
                                snapshot.done,
                                diff_type,
                                stat.is_counted(),
                                fold,
                            )
                        })
                        .unwrap_or_else(|| rows(repo, drawn)),
                );
            } else {
                let diff = Rc::new(Diff {
                    file_diffs,
                    diff_type: diff_type.clone(),
                    commit: named_commit
                        .then(|| commit_named_by(&text).or_else(|| show_commit.clone()))
                        .flatten(),
                    display: (!snapshot.stands_for.is_empty()).then(|| Display {
                        text: String::new(),
                        stands_for: snapshot.stands_for,
                    }),
                    text,
                });
                let folded_to_stat_rows = fold && headed_by_stat;
                let drawn = items::drawn_diff_items(
                    config,
                    params,
                    &diff,
                    snapshot.rendered.as_deref(),
                    !snapshot.done && !folded_to_stat_rows,
                    0,
                    fold,
                );
                if let Some(preamble) = preamble(&snapshot.text, &diff.text) {
                    items.extend(items::plain_rows(&render(config, params, &preamble)));
                }
                let drawn = if *whole_file {
                    let mut in_hunk_header = false;
                    drawn
                        .into_iter()
                        .filter(|item| {
                            if matches!(item.data, crate::item_data::ItemData::Hunk { .. }) {
                                in_hunk_header = true;
                                return false;
                            }
                            if in_hunk_header {
                                if item.unselectable
                                    && matches!(item.data, crate::item_data::ItemData::Raw(_))
                                {
                                    return false;
                                }
                                in_hunk_header = false;
                            }
                            !(item.unselectable && item.depth == 1 && item.decorates_next)
                        })
                        .collect()
                } else {
                    drawn
                };
                let drawn = if *whole_file
                    && crate::diff_renderer::is_markdown_path(&crate::pr::file_path(&diff, 0))
                {
                    items::nest_under_markdown_details(
                        items::nest_under_markdown_headings(drawn, &diff),
                        &diff,
                    )
                } else {
                    drawn
                };
                let drawn = match images_in {
                    // An empty file has no hunk, and no images.
                    Some(dir) if diff.file_diffs.first().is_some_and(|f| !f.hunks.is_empty()) => {
                        crate::inline_image::with_images(
                            drawn,
                            diff.hunk_content(0, 0),
                            dir,
                            params.size,
                            config,
                        )?
                    }
                    _ => drawn,
                };
                items.extend(if headed_by_stat {
                    items::headed_by_counted_stat(drawn, params.width(), true)
                } else {
                    drawn
                });
            }
            (items, *truncated)
        }
    };

    items.extend(truncated_rows(truncated || snapshot.truncated, limit));
    // A log the renderer drew without marking a commit has no commit to open.
    let unmarked = matches!(shape, Shape::Diff { log: true, .. })
        && snapshot.done
        && snapshot.rendered.is_some()
        && !items.is_empty()
        && !items
            .iter()
            .any(|item| matches!(item.data, crate::item_data::ItemData::Commit { .. }));
    if let Some(failed) = failed {
        items.insert(0, items::error_row(config, failed));
    } else if unmarked {
        items.insert(
            0,
            items::error_row(
                config,
                format!("No commits found: {}", super::UNMARKED_COMMITS_HINT),
            ),
        );
    }
    Ok(items)
}

/// One line saying that what is shown is not all of the output, for output that
/// stopped at the byte limit rather than at its end. It goes last, where the
/// reading stops: nobody who does not get that far needs to be told. What is
/// past the limit was not read, so there is nothing to say about how much of it
/// there was.
fn truncated_rows(truncated: bool, limit: u64) -> Vec<Item> {
    if !truncated {
        return Vec::new();
    }

    vec![dim_row(format!(
        "input truncated at {limit} bytes (delta.max-input-bytes)"
    ))]
}

/// A row of gitu's own, saying something about the view rather than being part
/// of it.
fn dim_row(text: String) -> Item {
    Item {
        unselectable: true,
        rendered: Some(Rc::new(
            vec![(
                text,
                Style {
                    add_modifier: Modifier::DIM,
                    ..Style::new()
                },
            )]
            .into(),
        )),
        ..Default::default()
    }
}

/// Text the renderer drew, which gitu does not structure. A renderer that says
/// which commit a row belongs to has turned it into a log; one that says
/// nothing has just drawn it.
fn rows(repo: Option<&Repository>, drawn: &str) -> Vec<Item> {
    repo.and_then(|repo| items::rendered_log_items(repo, drawn))
        .unwrap_or_else(|| items::plain_rows(drawn))
}

/// The commit a patch from `git show` is of, named in its first line.
fn commit_named_by(text: &str) -> Option<String> {
    let id = text
        .lines()
        .next()?
        .strip_prefix("commit ")?
        .split_whitespace()
        .next()?;

    id.chars()
        .all(|c| c.is_ascii_hexdigit())
        .then(|| id.to_owned())
}

/// What a patch opens with before its first file's diff, in the colours it
/// arrived with: the commit it is of, or a diffstat. It belongs to no file, so
/// gitu has no structure to give it. A patch whose first line already begins a
/// file's diff opens with none. `plain` is `coloured` without its colours,
/// line for line.
fn preamble(coloured: &str, plain: &str) -> Option<String> {
    let end = match plain.find("\ndiff --git ") {
        Some(i) if !plain.starts_with("diff --git ") => i + 1,
        _ => return None,
    };
    let lines = plain[..end].lines().count();
    Some(coloured.split_inclusive('\n').take(lines).collect())
}

/// `text` as the renderer draws it, or as it arrived when there is no renderer
/// to draw it — which is also how output that already came through one keeps
/// the records it came with.
fn render(config: &Config, params: &RenderParams, text: &str) -> String {
    if config.general.diff_renderer.command.is_empty() {
        return text.to_owned();
    }

    // A renderer that fails here fails on the rest of the view too, which says
    // so.
    crate::diff_renderer::run(
        &config.general.diff_renderer.command,
        Some(text),
        params,
        None,
    )
    .ok()
    .flatten()
    .unwrap_or_else(|| text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config;
    use crate::item_data::ItemData;
    use crate::repo_setup_clone;
    use crate::tests::helpers::{RepoTestContext, run};
    use stdext::function_name;

    const PATCH: &str = "diff --git a/f.rs b/f.rs\n\
                         index 1..2 100644\n\
                         --- a/f.rs\n\
                         +++ b/f.rs\n\
                         @@ -1,3 +1,3 @@\n\
                         \x20keep\n\
                         -gone\n\
                         +added\n";

    /// Input as it arrives when the limit did not stop it.
    fn paged(text: &str, git_argv: Option<Vec<String>>) -> Paged {
        Paged {
            text: text.to_owned(),
            git_argv,
            prefix: String::new(),
            truncated: false,
        }
    }

    fn items_of(repo: &Repository, patch: &str) -> Vec<ItemData> {
        let config = config::init_test_config().unwrap();
        Source::of(paged(patch, None), &[])
            .items(&config, Some(repo), &Default::default())
            .unwrap()
            .into_iter()
            .map(|item| item.data)
            .collect()
    }

    fn screen_of(ctx: &RepoTestContext, patch: &str) -> Screen {
        create(
            Some(Rc::new(Repository::open(&ctx.dir).unwrap())),
            None,
            RenderParams {
                size: (80, 20),
                features: Rc::from([]),
                context: None,
                difftastic: false,
                difftastic_all: false,
                markdown: false,
                streaming: false,
                config: Arc::new(config::init_test_config().unwrap()),
            },
            paged(patch, None),
        )
        .unwrap()
    }

    #[test]
    fn a_piped_patch_becomes_a_file_a_hunk_and_its_lines() {
        let ctx = repo_setup_clone!();
        let items = items_of(&ctx.local_repo, PATCH);

        assert!(
            matches!(items.first(), Some(ItemData::Delta { .. })),
            "got {items:?}"
        );
        assert!(items.iter().any(|d| matches!(d, ItemData::Hunk { .. })));
        assert_eq!(
            items
                .iter()
                .filter(|d| matches!(d, ItemData::HunkLine { .. }))
                .count(),
            3
        );
    }

    /// git colours what it writes to its pager, and the parser reads none of it
    /// through the escapes, so they have to come off first.
    #[test]
    fn a_coloured_patch_parses_the_same_as_a_plain_one() {
        let ctx = repo_setup_clone!();
        let coloured = "\x1b[1mdiff --git a/f.rs b/f.rs\x1b[m\n\
             \x1b[1mindex 1..2 100644\x1b[m\n\
             \x1b[1m--- a/f.rs\x1b[m\n\
             \x1b[1m+++ b/f.rs\x1b[m\n\
             \x1b[36m@@ -1,3 +1,3 @@\x1b[m\n\
             \x20keep\n\
             \x1b[31m-gone\x1b[m\n\
             \x1b[32m+added\x1b[m\n";

        assert_eq!(
            items_of(&ctx.local_repo, coloured).len(),
            items_of(&ctx.local_repo, PATCH).len()
        );
    }

    /// A patch from `git show` opens with the commit it is the diff of. That is
    /// not part of any file's diff, and dropping it loses who wrote the change
    /// and why.
    #[test]
    fn a_commit_patch_keeps_its_message_above_the_diff() {
        let ctx = repo_setup_clone!();
        let patch = format!(
            "commit 0123456789abcdef\n\
                             Author: Author Name <author@email.com>\n\
                             \n\
                             \x20   add initial-file\n\
                             \n\
                             {PATCH}"
        );

        let screen = screen_of(&ctx, &patch);

        let rows = screen.row_texts();
        assert!(
            rows.starts_with(&[
                "commit 0123456789abcdef".to_string(),
                "Author: Author Name <author@email.com>".to_string(),
                String::new(),
                "    add initial-file".to_string(),
                String::new(),
            ]),
            "got {rows:?}"
        );
        assert!(
            items_of(&ctx.local_repo, &patch)
                .iter()
                .any(|data| matches!(data, ItemData::HunkLine { .. })),
            "the diff below it is still a diff"
        );
    }

    /// A patch that opens with a file's diff has nothing above it, and every
    /// file it touches is shown once.
    #[test]
    fn a_patch_of_several_files_shows_each_of_them_once() {
        let ctx = repo_setup_clone!();
        let patch = format!("{PATCH}{}", PATCH.replace("f.rs", "g.rs"));

        let items = items_of(&ctx.local_repo, &patch);

        assert!(
            matches!(items.first(), Some(ItemData::Delta { .. })),
            "got {items:?}"
        );
        assert_eq!(
            items
                .iter()
                .filter(|d| matches!(d, ItemData::Delta { .. }))
                .count(),
            2
        );
        assert_eq!(
            items
                .iter()
                .filter(|d| matches!(d, ItemData::HunkLine { .. }))
                .count(),
            6
        );
    }

    /// Unstructured rows are rows like any other: each one takes the cursor.
    #[test]
    fn the_cursor_moves_between_unstructured_rows() {
        let ctx = repo_setup_clone!();
        let mut screen = screen_of(&ctx, "one\ntwo\nthree\n");
        assert_eq!(screen.row_texts().len(), 3, "{:?}", screen.row_texts());

        screen.select_next(crate::screen::NavMode::IncludeSubLines);

        assert_eq!(selected_row(&screen), "two");
    }

    fn selected_row(screen: &Screen) -> String {
        screen
            .get_selected_item()
            .rendered
            .as_ref()
            .map(|row| row.iter().map(|(text, _)| text.as_str()).collect())
            .unwrap_or_default()
    }

    /// Input that is not a git patch offers no structure rather than failing.
    #[test]
    fn output_that_is_not_a_patch_yields_no_files() {
        let ctx = repo_setup_clone!();
        assert!(
            !items_of(&ctx.local_repo, "this is not a diff\nnor is this\n")
                .iter()
                .any(|data| matches!(
                    data,
                    ItemData::Delta { .. } | ItemData::Hunk { .. } | ItemData::HunkLine { .. }
                ))
        );
        assert!(items_of(&ctx.local_repo, "").is_empty());
    }

    /// ... and is shown as it arrived, rather than as an empty screen.
    #[test]
    fn output_that_is_not_a_patch_is_still_readable() {
        let ctx = repo_setup_clone!();
        let grep = "m.rs:2:    let alpha = 1;\nm.rs:3:    let gamma = 42;\n";
        let screen = screen_of(&ctx, grep);

        assert_eq!(
            screen.row_texts(),
            ["m.rs:2:    let alpha = 1;", "m.rs:3:    let gamma = 42;"]
        );
    }

    /// A diff against another rev is as live as any other: git names the
    /// command it ran, so gitu can run it again and ask for more of the file
    /// around each change.
    #[test]
    fn the_context_of_a_diff_against_a_rev_can_be_widened() {
        let ctx = repo_setup_clone!();
        let lines = (1..=21).map(|n| format!("line {n}\n")).collect::<String>();
        write(&ctx, &lines);
        run(&ctx.dir, &["git", "add", "f.txt"]);
        run(&ctx.dir, &["git", "commit", "-m", "add f.txt"]);
        run(&ctx.dir, &["git", "checkout", "-b", "topic"]);
        write(&ctx, &lines.replace("line 11\n", "LINE 11\n"));
        run(&ctx.dir, &["git", "commit", "-am", "change f.txt"]);

        let patch = run(&ctx.dir, &["git", "diff", "main"]);
        let argv = ["git", "diff", "main"].map(String::from).to_vec();

        assert!(
            hunk_lines(&ctx, &patch, &argv, Some("-U5")) > hunk_lines(&ctx, &patch, &argv, None)
        );
    }

    /// Output with no diff in it is still a question gitu holds, so editing it
    /// into one that has a diff turns rows into files and hunks.
    #[test]
    fn an_edit_that_asks_for_a_diff_gets_one() {
        let ctx = repo_setup_clone!();
        let config = config::init_test_config().unwrap();
        let repo = Repository::open(&ctx.dir).unwrap();
        let source = Source::of(
            paged(
                &run(&ctx.dir, &["git", "log"]),
                Some(["git", "log"].map(String::from).to_vec()),
            ),
            &[],
        );
        let items = |source: &Source| {
            source
                .items(&config, Some(&repo), &Default::default())
                .unwrap()
                .into_iter()
                .map(|item| item.data)
                .collect::<Vec<_>>()
        };

        assert!(
            !items(&source)
                .iter()
                .any(|data| matches!(data, ItemData::HunkLine { .. })),
            "a log has no diff in it"
        );

        let git = source.git_command().expect("the command was found");
        let edited = git.borrow().edited("git log -p").unwrap();
        *git.borrow_mut() = edited;

        assert!(
            items(&source)
                .iter()
                .any(|data| matches!(data, ItemData::HunkLine { .. })),
            "a log with patches does"
        );
    }

    /// Generated files and fixtures are noise in every patch, so saying so once
    /// in config drops them before the question is first asked.
    #[test]
    fn the_files_config_hides_are_gone_from_the_first_ask() {
        let ctx = repo_setup_clone!();
        let config = config::init_test_config().unwrap();
        let repo = Repository::open(&ctx.dir).unwrap();
        for file in ["a.rs", "a.pb.rs"] {
            std::fs::write(ctx.dir.join(file), "generated\n").unwrap();
        }
        run(&ctx.dir, &["git", "add", "."]);

        let source = Source::of(
            paged(
                &run(&ctx.dir, &["git", "diff", "--cached"]),
                Some(["git", "diff", "--cached"].map(String::from).to_vec()),
            ),
            &["*.pb.rs".to_owned()],
        );
        let files = source
            .items(&config, Some(&repo), &Default::default())
            .unwrap()
            .iter()
            .filter_map(|item| match &item.data {
                ItemData::Delta { diff, file_i, .. } => Some(
                    diff.file_diffs[*file_i]
                        .header
                        .new_file
                        .fmt(&diff.text)
                        .into_owned(),
                ),
                _ => None,
            })
            .collect::<Vec<_>>();

        assert_eq!(files, ["a.rs"]);
    }

    /// `git diff --stat` paged by gitu reads as git prints it, a row per file
    /// and the summary, and each file's row is that file.
    #[test]
    fn a_stat_shows_a_row_per_file_as_git_prints_it() {
        let ctx = repo_setup_clone!();
        let screen = stat_screen(&ctx);

        assert_eq!(
            screen.shown_row_texts(),
            run(&ctx.dir, &["git", "diff", "--stat"])
                .lines()
                .collect::<Vec<_>>()
        );
        assert_eq!(
            screen
                .visible_items()
                .filter(|&i| matches!(screen.items()[i].data, ItemData::Delta { .. }))
                .count(),
            2
        );
    }

    /// ... and each of those rows is a file, which unfolds to its diff.
    #[test]
    fn a_file_in_a_stat_unfolds_to_its_diff() {
        let ctx = repo_setup_clone!();
        let mut screen = stat_screen(&ctx);
        let shows_a_line = |screen: &Screen| {
            screen
                .visible_items()
                .any(|i| matches!(screen.items()[i].data, ItemData::HunkLine { .. }))
        };
        assert!(!shows_a_line(&screen));

        screen.toggle_section().unwrap();

        assert!(shows_a_line(&screen));
    }

    /// ... and an unfolded file is headed by its stat row, not the renderer's
    /// file header.
    #[test]
    fn an_unfolded_stat_file_keeps_its_stat_row() {
        let ctx = repo_setup_clone!();
        let mut screen = stat_screen(&ctx);
        let stat_row = screen.shown_row_texts()[0].clone();

        screen.toggle_section().unwrap();

        assert_eq!(screen.shown_row_texts()[0], stat_row);
        assert_eq!(
            screen.get_selected_item().header.as_deref().map(|row| row
                .iter()
                .map(|(text, _)| text.as_str())
                .collect::<String>()),
            Some(stat_row)
        );
    }

    /// Moving down a stat goes from file to file.
    #[test]
    fn the_cursor_moves_down_a_stat_file_by_file() {
        let ctx = repo_setup_clone!();
        let mut screen = stat_screen(&ctx);
        let first = screen.get_selected_item().data.clone();

        screen.select_next(crate::screen::NavMode::Normal);

        assert!(
            matches!(first, ItemData::Delta { file_i: 0, .. }),
            "{first:?}"
        );
        assert!(
            matches!(
                screen.get_selected_item().data,
                ItemData::Delta { file_i: 1, .. }
            ),
            "{:?}",
            screen.get_selected_item().data
        );
    }

    /// Folding everything from within a file's diff leaves the cursor on that
    /// file.
    #[test]
    fn folding_all_from_within_a_stat_file_keeps_the_cursor_on_it() {
        let ctx = repo_setup_clone!();
        for file_i in 0..2 {
            let mut screen = stat_screen(&ctx);
            for _ in 0..file_i {
                screen.select_next(crate::screen::NavMode::Normal);
            }
            screen.toggle_section().unwrap();
            for _ in 0..3 {
                screen.select_next(crate::screen::NavMode::IncludeSubLines);
            }
            assert!(
                matches!(screen.get_selected_item().data, ItemData::HunkLine { .. }),
                "{:?}",
                screen.get_selected_item().data
            );

            screen.toggle_all_sections();

            assert!(
                matches!(
                    screen.get_selected_item().data,
                    ItemData::Delta { file_i: i, .. } if i == file_i
                ),
                "file {file_i}: {:?}",
                screen.get_selected_item().data
            );
        }
    }

    /// The screen for `git diff --stat` of changes to two files.
    fn stat_screen(ctx: &RepoTestContext) -> Screen {
        std::fs::write(ctx.dir.join("initial-file"), "hello\nworld\n").unwrap();
        std::fs::write(ctx.dir.join("second-file"), "one\n").unwrap();
        run(&ctx.dir, &["git", "add", "-N", "second-file"]);
        let argv = ["git", "diff", "--stat"].map(String::from).to_vec();

        create(
            Some(Rc::new(Repository::open(&ctx.dir).unwrap())),
            None,
            RenderParams {
                size: (80, 20),
                features: Rc::from([]),
                context: None,
                difftastic: false,
                difftastic_all: false,
                markdown: false,
                streaming: false,
                config: Arc::new(config::init_test_config().unwrap()),
            },
            paged(&run(&ctx.dir, &["git", "diff", "--stat"]), Some(argv)),
        )
        .unwrap()
    }

    fn write(ctx: &RepoTestContext, content: &str) {
        std::fs::write(ctx.dir.join("f.txt"), content).unwrap();
    }

    /// How many lines of the diff the screen shows, for the patch git piped and
    /// the command it ran to make it.
    fn hunk_lines(
        ctx: &RepoTestContext,
        patch: &str,
        argv: &[String],
        context: Option<&str>,
    ) -> usize {
        let config = config::init_test_config().unwrap();
        let repo = Repository::open(&ctx.dir).unwrap();
        Source::of(paged(patch, Some(argv.to_vec())), &[])
            .items(
                &config,
                Some(&repo),
                &RenderParams {
                    context: context.map(Rc::from),
                    ..Default::default()
                },
            )
            .unwrap()
            .iter()
            .filter(|item| matches!(item.data, ItemData::HunkLine { .. }))
            .count()
    }
}
