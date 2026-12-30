//! Making pipeline apps: an app's, over what is given on the command line or piped in, and the
//! choosers menus open.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use crate::{Res, app::App, screen::Screen, term::Term};

use super::line::{self, Line};
use super::run::{self, QUERY};
use super::{PipelineApp, Source, Start, config, list};

/// What a pipeline app opened to choose something does with what is chosen: the item's value, or
/// what is typed.
pub(crate) type Chosen = Rc<dyn Fn(&mut App, &mut Term, String) -> Res<()>>;

/// What a pipeline app opened to choose something does once it is chosen.
pub(crate) struct Chooser {
    pub(super) chosen: Chosen,
    /// Whether what is typed may be chosen though it matches no item.
    pub(super) typed: bool,
}

/// Open the app `name` on top of the screen in view, its source run in the project's
/// root.
pub(crate) fn open_app(app: &mut App, term: &mut Term, name: &str) -> Res<()> {
    let size = term.size().map_err(crate::error::Error::Term)?;
    match pipeline_app_screen(app, size, name, None, None) {
        Ok(screen) => app.state.screens.push(screen),
        Err(error) => app.display_error(error),
    }
    Ok(())
}

/// Open the app `name`, as [`open_app`] does, for the person to choose a session of one of
/// `agents`, their names with spaces between them; it does `chosen` with what one of its `choose` keys gives.
pub(crate) fn choose_session(
    app: &mut App,
    term: &mut Term,
    name: &str,
    agents: &str,
    chosen: Chosen,
) -> Res<()> {
    let size = term.size().map_err(crate::error::Error::Term)?;
    match pipeline_app_screen(app, size, name, Some(agents), None) {
        Ok(mut screen) => {
            if let Some(pipeline_app) = &mut screen.pipeline_app {
                pipeline_app.chosen = Some(chosen);
            }
            app.state.screens.push(screen);
        }
        Err(error) => app.display_error(error),
    }
    Ok(())
}

/// What a pipeline app lists in place of its app's source.
pub(crate) enum Given {
    /// A command, as typed on the command line, run in `dir`, a directory within the project's
    /// root ending in `/`, or empty for the root.
    Command { command: String, dir: String },
    /// Text piped to delta tui, its paths from `dir`.
    Rows { text: String, dir: String },
}

/// A screen of the app `name` in a terminal of `size`, its source run in the project's
/// root, or what is wrong. A session of one of `agents` is to be chosen in it, if given. What is
/// `given` is listed instead of the app's source.
pub(crate) fn pipeline_app_screen(
    app: &App,
    size: (u16, u16),
    name: &str,
    agents: Option<&str>,
    given: Option<Given>,
) -> Result<Screen, String> {
    let Some(parts) = app.state.config.general.apps.get(name) else {
        return Err(format!("There is no pipeline app called {name}"));
    };
    let definition = config::PipelineAppConfig::parse(name, parts)?.for_agents(agents)?;
    let root = app.state.workspace_root().map_err(|e| e.to_string())?;
    let reading = match definition.items {
        config::Items::Json => list::Reading::Json,
        config::Items::Rows => {
            let command = &app.state.config.general.diff_renderer.grep_command;
            let params = app.render_params((size.0, super::rows(size.1, 0).0));
            let Some(drawing) =
                crate::diff_renderer::renderer_command(command, &params, Some(&root))
            else {
                return Err(format!(
                    "{name} needs a delta that draws grep rows for delta tui: update delta"
                ));
            };
            list::Reading::Rows(list::Grep {
                argv: command.clone(),
                env: drawing
                    .get_envs()
                    .filter_map(|(name, value)| Some((name.to_owned(), value?.to_owned())))
                    .collect(),
            })
        }
    };
    let exact = app.state.config.general.pipeline_filter_exact;
    // What is wrong with the models is said on startup; those that are right are used.
    let models = Rc::new(
        crate::command_models::CommandModels::of(&app.state.config.general.command_models).0,
    );
    let start = match given {
        // A provider's list is made here, and the line is only its filter.
        None if let Some(provider) = config::provider_of(&definition.pipeline) => {
            let rows = provided(app, provider, &root)?;
            given_rows(
                Source::Provider,
                &rows,
                Line::default(),
                root,
                reading,
                exact,
                models,
            )
        }
        None => {
            let line = first_line(&definition.pipeline, &definition.query, exact);
            let parsed =
                line::parse(line.text()).map_err(|why| format!("{name}: {}", why.message()))?;
            // The app's own command, which runs without enter as its user chose it.
            let job = run::live(
                &parsed,
                &definition.pipeline,
                definition.runs_empty,
                &models,
            )
            .map_err(|refusal| format!("{name}: {}", refusal.message()))?;
            let runs = list::Runs {
                root: root.clone(),
                dir: String::new(),
                reading,
            };
            Start {
                source: Source::Line,
                line,
                live: true,
                listed: job.as_ref().map(|job| job.text.clone()),
                list: list::List::of_job(job, runs),
                exact,
                root,
                models: Rc::clone(&models),
            }
        }
        // A command given on the command line runs as if enter were pressed on it.
        Some(Given::Command { command, dir }) => {
            let line = match line::parse(&command) {
                // A command line given ending in the filter keeps it.
                Ok(parsed) if parsed.filter.is_some() => {
                    let cursor = command.chars().count();
                    Line::new(command, cursor, None)
                }
                _ => with_filter(&command, exact),
            };
            let parsed = line::parse(line.text()).map_err(|why| why.message())?;
            let job = run::live(
                &parsed,
                &definition.pipeline,
                definition.runs_empty,
                &models,
            )
            .map_err(|refusal| refusal.message())?;
            let runs = list::Runs {
                root: root.clone(),
                dir,
                reading,
            };
            Start {
                source: Source::Line,
                line,
                live: true,
                listed: job.as_ref().map(|job| job.text.clone()),
                list: list::List::of_job(job, runs),
                exact,
                root,
                models: Rc::clone(&models),
            }
        }
        Some(Given::Rows { text, dir }) => {
            let runs = list::Runs {
                root: root.clone(),
                dir,
                reading,
            };
            Start {
                source: Source::Line,
                line: with_filter(line::STDIN, exact),
                live: false,
                listed: Some(line::STDIN.to_owned()),
                list: list::List::of_text(&text, runs),
                exact,
                root,
                models,
            }
        }
    };
    screen_of(app, size, PipelineApp::new(definition, start)).map_err(|e| e.to_string())
}

/// `command` followed by the filter with no terms, exact if `exact`, the text cursor at the end,
/// where terms are typed.
fn with_filter(command: &str, exact: bool) -> Line {
    let text = format!(
        "{command} | delta filter {}",
        if exact { "-e " } else { "" }
    );
    let cursor = text.chars().count();
    Line::new(text, cursor, None)
}

/// The line an app starts with: its source with `query` in place of `{query}`, quoted only if
/// the shell needs it to be, and the filter with no terms. If the source has a `{query}`, the
/// query is selected as it is written, quotes and all, and the text cursor is at the end of its
/// text; else the text cursor is at the end.
fn first_line(source: &str, query: &str, exact: bool) -> Line {
    let Some((before, _)) = source.split_once(QUERY) else {
        return with_filter(source, exact);
    };
    let written = line::quote(query);
    let line = with_filter(&source.replacen(QUERY, &written, 1), exact);
    let start = before.chars().count();
    let end = start + written.chars().count();
    let cursor = if written.ends_with('\'') {
        end - 1
    } else {
        end
    };
    let selected = (!query.is_empty()).then_some(start..end);
    Line::new(line.text().to_owned(), cursor, selected)
}

/// How a pipeline app over `rows`, given rather than run, starts, its line `line`.
fn given_rows(
    source: Source,
    rows: &str,
    line: Line,
    root: PathBuf,
    reading: list::Reading,
    exact: bool,
    models: Rc<crate::command_models::CommandModels>,
) -> Start {
    let runs = list::Runs {
        root: root.clone(),
        dir: String::new(),
        reading,
    };
    Start {
        source,
        line,
        live: false,
        listed: None,
        list: list::List::of_text(rows, runs),
        exact,
        root,
        models,
    }
}

/// A screen in a terminal of `size` that is `pipeline_app`, its selected row as the config says.
fn screen_of(app: &App, size: (u16, u16), mut pipeline_app: PipelineApp) -> Res<Screen> {
    pipeline_app.selected_background = selected_background(app);
    let mut screen = Screen::new(app.render_params(size), Box::new(|_| Ok(vec![])))?;
    screen.pipeline_app = Some(Box::new(pipeline_app));
    Ok(screen)
}

/// The JSON lines of the list `provider` gives, from delta tui itself, or what is wrong.
fn provided(app: &App, provider: &str, root: &Path) -> Result<String, String> {
    match provider {
        "config" => {
            let settings =
                crate::show_config::settings(&app.state.config, root).map_err(|e| e.to_string())?;
            Ok(settings
                .iter()
                .map(|setting| {
                    // What a setting does is said first, and shown and matched with its name:
                    // words further into its help match too much.
                    let summary = setting
                        .description
                        .split("\n\n")
                        .next()
                        .unwrap_or_default()
                        .replace('\n', " ");
                    let summary = summary
                        .split_inclusive(". ")
                        .next()
                        .unwrap_or_default()
                        .trim();
                    let list = |values: &[String]| match values {
                        [] => "nothing".to_owned(),
                        values => values.join(", "),
                    };
                    serde_json::json!({
                        "display": format!("{}  {summary}", setting.name),
                        "id": setting.name,
                        "name": setting.name,
                        "description": setting.description,
                        "default": list(&setting.default),
                        "value": if setting.set { list(&setting.values) } else { "the default".to_owned() },
                    })
                    .to_string()
                })
                .collect::<Vec<_>>()
                .join("\n"))
        }
        other => Err(format!(
            "There is no provider called {other}: config is the one there is"
        )),
    }
}

/// The background of the line delta's `cat-command` highlights: `cat-highlight-line-style` as
/// the user sets it, else delta's default for its light or dark mode.
fn selected_background(app: &App) -> Option<crate::style::Color> {
    let renderer = &app.state.config.general.diff_renderer;
    let dir = app.state.config_dir();
    let set = renderer
        .options
        .get(&dir, None, &["cat-highlight-line-style"])
        .into_iter()
        .next()
        .flatten();
    let style = set.or_else(|| {
        Some(
            match renderer.color_mode? {
                crate::config::ColorMode::Light => "syntax #fff3cd",
                crate::config::ColorMode::Dark => "syntax #333333",
            }
            .to_owned(),
        )
    })?;
    // delta's words for colors gitu does not draw with mean no color here.
    let words: Vec<&str> = style
        .split_whitespace()
        .map(|word| match word {
            "syntax" | "auto" | "raw" | "omit" => "normal",
            word => word,
        })
        .collect();
    crate::config_git::parse_delta_style(&words.join(" "), false)
        .ok()?
        .style
        .bg
}

/// One of what a chooser lists: what it shows, and what choosing it gives.
pub(crate) struct Choice {
    pub(crate) display: String,
    pub(crate) value: String,
}

impl Choice {
    pub(crate) fn new(display: impl Into<String>, value: impl Into<String>) -> Self {
        Self {
            display: display.into(),
            value: value.into(),
        }
    }
}

/// Open a pipeline app over the screen in view, asking `prompt`, to choose one of `choices`, or
/// what is typed if `typed`; it closes once one is chosen with enter and does `chosen` with its
/// value.
pub(crate) fn choose(
    app: &mut App,
    term: &mut Term,
    prompt: &str,
    choices: Vec<Choice>,
    typed: bool,
    chosen: Chosen,
) -> Res<()> {
    let rows: Vec<String> = choices
        .iter()
        .map(|choice| {
            serde_json::json!({"display": choice.display, "id": choice.value}).to_string()
        })
        .collect();
    let definition = config::PipelineAppConfig {
        name: prompt.to_owned(),
        pipeline: String::new(),
        items: config::Items::Json,
        query: String::new(),
        runs_empty: false,
        debounce: Duration::ZERO,
        preview: None,
        keys: vec![],
    };
    let size = term.size().map_err(crate::error::Error::Term)?;
    let start = given_rows(
        Source::Chooser(Chooser { chosen, typed }),
        &rows.join("\n"),
        Line::default(),
        app.state.workspace_root().unwrap_or_default(),
        list::Reading::Json,
        app.state.config.general.pipeline_filter_exact,
        Rc::default(),
    );
    let screen = screen_of(app, size, PipelineApp::new(definition, start))?;
    app.state.screens.push(screen);
    Ok(())
}
