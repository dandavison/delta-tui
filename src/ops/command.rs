//! Shell commands and views the user defines in `general.commands` and
//! `general.views` and binds to keys.

use crate::{
    Res,
    app::{App, PromptParams},
    calling_process::GitCommand,
    error::Error,
    item_data::{ItemData, Ref},
    pipeline_app::CHOSEN,
    prompt::HistoryKind,
    screen, template,
    term::Term,
};

/// Run the command `name`, with what it asks for filled in from the item under
/// the cursor, and `{input}` from a prompt, as a fetch is run: in the
/// repository's root, while gitu stays usable, with the width and features gitu
/// draws with in its environment. Its output is not shown, unless with
/// `--debug`; one that fails says so. A command asking for what is not under
/// the cursor is not run, nor one whose prompt is cancelled or left empty.
pub(crate) fn run(app: &mut App, term: &mut Term, name: &str) -> Res<()> {
    let Some(command) = filled(app, term, name)? else {
        return Ok(());
    };
    // A delta it runs draws as gitu draws the screen.
    let params = app.render_params(term.size().map_err(Error::Term)?);
    let env = crate::diff_renderer::drawing_env(&params);
    // By its name: what it runs is in the user's config.
    app.run_shell_async(term, &command, name.to_owned(), env)
}

/// The command `name` with what it asks for filled in, as [`run`] says. `None`, having said why,
/// if it is not to be run.
pub(crate) fn filled(app: &mut App, term: &mut Term, name: &str) -> Res<Option<String>> {
    let Some(template) = app.state.config.general.commands.get(name) else {
        app.display_error(format!("{name}: there is no command of that name"));
        return Ok(None);
    };
    let template = template.clone();
    if template::uses(&template, CHOSEN) {
        app.display_error(format!(
            "{name}: {{{CHOSEN}}} is what is chosen in a pipeline app: use {name} after one, as in \
             choose-session = <pipeline app> | {name}"
        ));
        return Ok(None);
    }
    // A value is quoted for the shell where it is filled in, so inside the template's own quotes
    // it would end them, and a file or branch name could run what follows.
    if let Err(placeholder) =
        template::placeholders_outside_quotes(&template, |name| QUOTED.contains(&name))
    {
        app.display_error(format!(
            "{name}: {{{placeholder}}} is inside quotes: put it outside them"
        ));
        return Ok(None);
    }
    let shown = match template::uses(&template, COMMAND) {
        true => match shown_command(app) {
            Some((line, _)) => Some(line),
            None => {
                app.display_error(no_command(name));
                return Ok(None);
            }
        },
        false => None,
    };
    let Some(values) = values_or_say_why(app, term, name, &template)? else {
        return Ok(None);
    };
    let mut values: Vec<(&str, String)> = values
        .into_iter()
        .map(|(name, value)| (name, shell_words::quote(&value).into_owned()))
        .collect();
    // Already as a shell takes it.
    values.extend(shown.map(|line| (COMMAND, line)));
    Ok(Some(template::fill_known(&template, &values)))
}

/// What the command `name` prints, run on what was `chosen` in a pipeline app, its `{chosen}`, or
/// what went wrong. The screen stays as it is while it runs.
pub(crate) fn turn(app: &mut App, term: &mut Term, name: &str, chosen: &str) -> Res<String> {
    let wrong = |why: String| Error::PipelineApp(format!("{name}: {why}"));
    let Some(template) = app.state.config.general.commands.get(name).cloned() else {
        return Err(wrong("there is no command of that name".to_owned()));
    };
    // There is no row under the cursor for these.
    if let Some(other) = QUOTED
        .into_iter()
        .chain([COMMAND])
        .find(|other| template::uses(&template, other))
    {
        return Err(wrong(format!(
            "{{{other}}} can't be filled in after a pipeline app: use {{{CHOSEN}}}, what is chosen in it"
        )));
    }
    template::placeholders_outside_quotes(&template, |field| field == CHOSEN)
        .map_err(|field| wrong(format!("{{{field}}} is inside quotes: put it outside them")))?;
    let command = template::fill_known(
        &template,
        &[(CHOSEN, shell_words::quote(chosen).into_owned())],
    );
    let busy = term.busy(
        name,
        crate::style::Style::from(&app.state.config.style.info_msg),
    );
    let printed = crate::pipeline_app::printed(&command, &app.state.workspace_root()?, name);
    if busy.finish() {
        app.stage_redraw();
    }
    printed.map_err(Error::PipelineApp)
}

/// Open the view `name` on top of the screen in view, with what it asks for
/// filled in from the item under the cursor, and `{input}` from a prompt, as
/// one word. A view asking for what is not under the cursor, or that is not a
/// `git diff`, `git show` or `git log`, is not opened, nor one whose prompt is
/// cancelled or left empty.
pub(crate) fn open_view(app: &mut App, term: &mut Term, name: &str) -> Res<()> {
    let Some(template) = app.state.config.general.views.get(name) else {
        app.display_error(format!("{name}: there is no view of that name"));
        return Ok(());
    };
    let Ok(words) = shell_words::split(template) else {
        app.display_error(format!("{name}: {}", Error::EditedCommandQuotes));
        return Ok(());
    };
    // The command shown is several words, so it is a word of its own here, and
    // stands for those words.
    let command_word = format!("{{{COMMAND}}}");
    if words
        .iter()
        .any(|word| *word != command_word && template::uses(word, COMMAND))
    {
        app.display_error(format!("{name}: {command_word} must be a word of its own"));
        return Ok(());
    }
    let mut prefix = String::new();
    let mut spliced = Vec::new();
    for word in words {
        if word != command_word {
            spliced.push(word);
            continue;
        }
        let Some((line, shown_prefix)) = shown_command(app) else {
            app.display_error(no_command(name));
            return Ok(());
        };
        // Its paths are relative to where it was run.
        prefix = shown_prefix;
        spliced.extend(shell_words::split(&line).map_err(|_| Error::EditedCommandQuotes)?);
    }

    let Some(values) = values_or_say_why(app, term, name, &spliced.join(" "))? else {
        return Ok(());
    };
    // Word by word, so that a value with spaces stays one word.
    let argv: Vec<String> = spliced
        .iter()
        .map(|word| template::fill_known(word, &values))
        .collect();
    if GitCommand::of(argv.clone()).is_none() {
        app.display_error(format!(
            "{name}: a view is a git diff, git show or git log command"
        ));
        return Ok(());
    }

    let params = app.render_params(term.size().map_err(Error::Term)?);
    let screen = screen::pager::live_in(app.state.repo()?, params, argv, prefix)?;
    app.state.screens.push(screen);
    Ok(())
}

/// The placeholder for the git command the screen is showing.
const COMMAND: &str = "command";

/// The placeholder for what is typed at the prompt the command's key opens.
const INPUT: &str = "input";

/// The placeholders whose values a command is given quoted for the shell.
const QUOTED: [&str; 6] = ["commit", "file", "line", "branch", "agent-session", INPUT];

/// The git command the screen in view is showing, as `:` shows it, and where it
/// was run (see [`GitCommand::prefix`]). `None` for a screen that is not a git
/// command's output, such as the status view.
fn shown_command(app: &App) -> Option<(String, String)> {
    let git = app.screen().git_command.as_ref()?.borrow();
    Some((
        git.line(app.state.context.as_deref()),
        git.prefix().to_owned(),
    ))
}

fn no_command(name: &str) -> String {
    format!("{name}: this screen shows no git command, for {{{COMMAND}}}")
}

/// What to say when the command or view `name` asks for `placeholder` and the
/// cursor is on nothing that has one.
fn nothing_for(app: &App, name: &str, placeholder: &str) -> String {
    let message = format!("{name}: nothing under the cursor for {{{placeholder}}}");
    match app.screen().unmarked_commits_hint() {
        Some(hint) if placeholder == "commit" => format!("{message}: {hint}"),
        _ => message,
    }
}

/// The value of each placeholder `template` uses: from `target`, the item under
/// the cursor, and then `{input}` typed at a prompt labelled with `name`.
/// `None`, having said why, when `target` has no value for one, and `None` when
/// the prompt is cancelled or left empty. The prompt opens only once the values
/// from `target` are known, so that nothing typed is wasted.
fn values_or_say_why(
    app: &mut App,
    term: &mut Term,
    name: &str,
    template: &str,
) -> Res<Option<Vec<(&'static str, String)>>> {
    let target = &app.screen().get_selected_item().data;
    let mut values = vec![];
    for (placeholder, value) in [
        ("commit", commit_of(target)),
        (
            "file",
            target.file().or_else(|| file_of_comment(app, target)),
        ),
        (
            "line",
            crate::ops::pr::new_line_of(target)
                .or_else(|| line_of_comment(app, target))
                .map(|line| line.to_string()),
        ),
        ("branch", branch_of(target)),
        ("agent-session", session_of(app, target)),
    ] {
        if !template::uses(template, placeholder) {
            continue;
        }
        let Some(value) = value else {
            app.display_error(nothing_for(app, name, placeholder));
            return Ok(None);
        };
        values.push((placeholder, value));
    }
    if template::uses(template, INPUT) {
        let input = match app.prompt(
            term,
            &PromptParams {
                prompt: name.to_owned().into(),
                history: Some(HistoryKind::Input(name.to_owned())),
                ..Default::default()
            },
        ) {
            Ok(input) => input,
            Err(Error::PromptAborted) => return Ok(None),
            Err(e) => return Err(e),
        };
        if input.is_empty() {
            return Ok(None);
        }
        values.push((INPUT, input));
    }
    Ok(Some(values))
}

/// The session of the connected agent or review thread under the cursor.
fn session_of(app: &App, target: &ItemData) -> Option<String> {
    let session = match target {
        ItemData::ConnectedAgent { session } => session.clone()?,
        _ => {
            let (thread_id, _) = crate::ops::pr::comment_of(target)?;
            app.screen().threads()?.session(&thread_id)?
        }
    };
    let id = crate::threads::acp::id_recorded(&session).map(str::to_owned);
    Some(id.unwrap_or(session))
}

fn commit_of(target: &ItemData) -> Option<String> {
    match target {
        ItemData::Commit { oid, .. } => Some(oid.clone()),
        ItemData::BlameHeader { commit_hash, .. } | ItemData::BlameCodeLine { commit_hash, .. } => {
            Some(commit_hash.clone())
        }
        ItemData::Delta { diff, .. }
        | ItemData::Hunk { diff, .. }
        | ItemData::HunkLine { diff, .. } => diff.commit.clone(),
        _ => None,
    }
}

/// The file the thread of the comment under the cursor is on.
fn file_of_comment(app: &App, target: &ItemData) -> Option<String> {
    let (thread_id, _) = crate::ops::pr::comment_of(target)?;
    let threads = app.screen().threads()?.threads.borrow();
    let path = &threads.iter().find(|t| t.id == thread_id)?.path;
    (!path.is_empty()).then(|| path.clone())
}

/// The line the thread of the comment under the cursor is on, numbered as the
/// file now has it.
fn line_of_comment(app: &App, target: &ItemData) -> Option<u32> {
    let (thread_id, _) = crate::ops::pr::comment_of(target)?;
    let threads = app.screen().threads()?.threads.borrow();
    match threads.iter().find(|t| t.id == thread_id)?.line? {
        (crate::threads::Side::New, line) => Some(line),
        (crate::threads::Side::Old, _) => None,
    }
}

/// The branch a row is, or the first one at the commit it is.
fn branch_of(target: &ItemData) -> Option<String> {
    match target {
        ItemData::Reference {
            kind: Ref::Head(branch),
            ..
        } => Some(branch.clone()),
        ItemData::Commit {
            associated_references,
            ..
        } => associated_references
            .iter()
            .find_map(|reference| match reference {
                Ref::Head(branch) => Some(branch.clone()),
                _ => None,
            }),
        _ => None,
    }
}
