//! What is pressed in a pipeline app: moving, switching presentation, coming out, editing the line,
//! enter, the mouse, and the actions of the app's keys.

use std::collections::HashMap;
use std::path::Path;
use std::process::Command;
use std::rc::Rc;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use crate::{
    Res,
    app::App,
    config::PickerBindings,
    diff_renderer::{Failure, Killer},
    menu::Menu,
    ops::Op,
    prompt::{History, HistoryKind},
    term::Term,
};

use super::{
    Source, View,
    config::{Action, Argument, KeyCombo, Target},
    palette, pipeline_app_mut, replace,
    tree::Row,
};

/// How long a key's action waits for the list to be complete before saying it is not.
const LISTED_WITHIN: Duration = Duration::from_secs(2);

/// What a key does in every pipeline app, as the `picker.*` bindings say.
#[derive(Clone, Copy, PartialEq)]
enum Shared {
    ToggleTree,
    NextStop,
    PreviousStop,
    Next,
    Previous,
    PageDown,
    PageUp,
    Cancel,
    Done,
}

/// What `combo` does in every pipeline app, if anything.
fn shared(bindings: &PickerBindings, combo: &KeyCombo) -> Option<Shared> {
    [
        (&bindings.toggle_list, Shared::ToggleTree),
        (&bindings.next_stop, Shared::NextStop),
        (&bindings.previous_stop, Shared::PreviousStop),
        (&bindings.next, Shared::Next),
        (&bindings.previous, Shared::Previous),
        (&bindings.page_down, Shared::PageDown),
        (&bindings.page_up, Shared::PageUp),
        (&bindings.cancel, Shared::Cancel),
        (&bindings.done, Shared::Done),
    ]
    .into_iter()
    .find(|(keys, _)| keys.contains(combo))
    .map(|(_, shared)| shared)
}

/// What a key does in a pipeline app: moving, switching presentation, coming out, enter, and what
/// the app gives the key; the rest edit the line.
pub(crate) fn handle_key(app: &mut App, term: &mut Term, key: KeyEvent) -> Res<()> {
    if key.kind != KeyEventKind::Press {
        return Ok(());
    }
    let combo = vec![(key.modifiers, key.code)];
    // The command palette's key, as on screens.
    if app
        .state
        .config
        .bindings
        .match_bindings(&Menu::Root, &combo)
        .any(|binding| binding.op == Op::CommandPalette && binding.keys.len() == 1)
    {
        return palette::open(app, term);
    }
    let shared = shared(&app.state.config.picker_bindings, &combo);
    let pipeline_app = pipeline_app_mut(app).unwrap();
    let action = pipeline_app.config.action(&combo).cloned();
    if pipeline_app.tree.is_some() {
        return handle_tree_key(app, term, key, shared, action);
    }
    // In the list, left and right move the text cursor, by a word with alt or ctrl, and do
    // nothing else.
    if matches!(key.code, KeyCode::Left | KeyCode::Right) {
        pipeline_app.key(key);
        return Ok(());
    }
    match shared {
        Some(Shared::ToggleTree) => {
            let unreadable = pipeline_app.toggle_tree();
            say_unreadable(app, unreadable);
        }
        Some(Shared::NextStop) => pipeline_app.move_to_stop(false),
        Some(Shared::PreviousStop) => pipeline_app.move_to_stop(true),
        Some(Shared::Next) => pipeline_app.list.next(),
        Some(Shared::Previous) => pipeline_app.list.previous(),
        Some(Shared::PageDown) => {
            let page = page(app, term)?;
            pipeline_app_mut(app).unwrap().list.down(page);
        }
        Some(Shared::PageUp) => {
            let page = page(app, term)?;
            pipeline_app_mut(app).unwrap().list.up(page);
        }
        Some(Shared::Cancel) => close(app)?,
        Some(Shared::Done) if matches!(pipeline_app.source, Source::Chooser(_)) => {
            choose_selected(app, term)?
        }
        Some(Shared::Done) => enter(app, term, action)?,
        _ => match action {
            Some(action) => act(app, term, action)?,
            None if (key.code, key.modifiers) == (KeyCode::Up, KeyModifiers::ALT) => {
                if pipeline_app.history.is_none() {
                    let kind = pipeline_app.history_kind();
                    let entries = app.state.prompt.history(&kind)?;
                    let pipeline_app = pipeline_app_mut(app).unwrap();
                    pipeline_app.history = Some(History::new(entries, pipeline_app.line.text()));
                }
                pipeline_app_mut(app).unwrap().step_history(-1);
            }
            None if (key.code, key.modifiers) == (KeyCode::Down, KeyModifiers::ALT) => {
                pipeline_app.step_history(1);
            }
            None => pipeline_app.key(key),
        },
    }
    Ok(())
}

/// How far pagedown and pageup move the cursor: the list's rows, less one, as in fzf.
fn page(app: &App, term: &Term) -> Res<usize> {
    let size = term.size().map_err(crate::error::Error::Term)?;
    let below = crate::ui::panels_height(&app.state, size);
    let (list_rows, _) = super::rows(size.1, below);
    Ok((list_rows as usize).saturating_sub(1).max(1))
}

/// enter: the app's main `action` on the selected item once the list is the line's output, and
/// otherwise the line run.
fn enter(app: &mut App, term: &mut Term, action: Option<Action>) -> Res<()> {
    let pipeline_app = pipeline_app_mut(app).unwrap();
    // A directory has no file to open: the tree shows it, unfolded.
    if pipeline_app.is_current() && pipeline_app.selected_is_directory() {
        let unreadable = pipeline_app.toggle_tree();
        say_unreadable(app, unreadable);
        return Ok(());
    }
    if pipeline_app.is_current() {
        return match action {
            Some(action) => act(app, term, action),
            None => Ok(()),
        };
    }
    if let Err(error) = pipeline_app.submit() {
        app.display_error(error);
    }
    Ok(())
}

/// What a key does in the tree: right and left unfold and fold, keys act on files, and the rest
/// type a path, which tab completes, enter goes to or creates, and esc clears. With a path typed,
/// left and right move its text cursor.
fn handle_tree_key(
    app: &mut App,
    term: &mut Term,
    key: KeyEvent,
    shared: Option<Shared>,
    action: Option<Action>,
) -> Res<()> {
    let pipeline_app = pipeline_app_mut(app).unwrap();
    let tree = pipeline_app.tree.as_mut().unwrap();
    let on_dir = tree.selected().is_some_and(Row::is_dir);
    let plain = key.modifiers == KeyModifiers::NONE;
    let typing = !tree.typed.is_empty();
    let left_or_right = matches!(key.code, KeyCode::Left | KeyCode::Right);
    let unreadable = match shared {
        Some(Shared::ToggleTree) => pipeline_app.toggle_tree(),
        Some(Shared::Next) => {
            tree.next();
            vec![]
        }
        Some(Shared::Previous) => {
            tree.previous();
            vec![]
        }
        Some(Shared::PageDown) => {
            let page = page(app, term)?;
            pipeline_app_mut(app)
                .unwrap()
                .tree
                .as_mut()
                .unwrap()
                .down(page);
            vec![]
        }
        Some(Shared::PageUp) => {
            let page = page(app, term)?;
            pipeline_app_mut(app)
                .unwrap()
                .tree
                .as_mut()
                .unwrap()
                .up(page);
            vec![]
        }
        Some(stop @ (Shared::NextStop | Shared::PreviousStop)) => {
            let back = stop == Shared::PreviousStop;
            tree.typed.complete(&pipeline_app.root, back);
            vec![]
        }
        Some(Shared::Cancel) if typing => {
            tree.typed.clear();
            vec![]
        }
        Some(Shared::Cancel) => {
            close(app)?;
            vec![]
        }
        Some(Shared::Done) if typing => return enter_typed_path(app, term, action),
        _ if left_or_right && typing => {
            tree.typed.key(key);
            vec![]
        }
        // left never closes a pipeline app: at the top it stays.
        _ if key.code == KeyCode::Left && plain => {
            if tree.go_out() {
                pipeline_app.refresh_tree()
            } else {
                vec![]
            }
        }
        _ if on_dir && key.code == KeyCode::Right && plain => {
            if tree.go_in() {
                pipeline_app.refresh_tree()
            } else {
                vec![]
            }
        }
        Some(Shared::Done) if on_dir => {
            tree.toggle();
            pipeline_app.refresh_tree()
        }
        _ => {
            match action {
                Some(action) if !on_dir => act(app, term, action)?,
                None if shared.is_none() => tree.typed.key(key),
                _ => {}
            }
            vec![]
        }
    };
    say_unreadable(app, unreadable);
    Ok(())
}

/// enter on a path typed in the tree: the tree goes to it, creating it, once the user says yes,
/// if it is not on disk, and a file created is opened as enter, `action`, opens one.
fn enter_typed_path(app: &mut App, term: &mut Term, action: Option<Action>) -> Res<()> {
    let (path, on_disk) = match pipeline_app_mut(app).unwrap().typed_path() {
        Ok(typed) => typed,
        Err(error) => {
            app.display_error(error);
            return Ok(());
        }
    };
    if !on_disk {
        let question = match path.ends_with('/') {
            true => format!("Create directory {path}?"),
            false => format!("Create {path}?"),
        };
        match app.confirm_default_yes(term, question) {
            Ok(()) => {}
            Err(crate::error::Error::PromptAborted) => return Ok(()),
            Err(e) => return Err(e),
        }
    }
    let pipeline_app = pipeline_app_mut(app).unwrap();
    match pipeline_app.enter_typed_path(path) {
        Ok((entered, unreadable)) => {
            say_unreadable(app, unreadable);
            match action {
                Some(action) if entered == super::Entered::CreatedFile => act(app, term, action),
                _ => Ok(()),
            }
        }
        Err(error) => {
            app.display_error(error);
            Ok(())
        }
    }
}

/// Say what could not be read of the directories the tree unfolded.
fn say_unreadable(app: &mut App, unreadable: Vec<String>) {
    for error in unreadable {
        app.display_error(error);
    }
}

/// The mouse, with mouse support: the wheel over the preview scrolls it, and over the list moves
/// the cursor, as in fzf.
pub(crate) fn handle_mouse(
    app: &mut App,
    term: &mut Term,
    mouse: &crossterm::event::MouseEvent,
) -> Res<()> {
    use crossterm::event::MouseEventKind;
    let down = match mouse.kind {
        MouseEventKind::ScrollDown => true,
        MouseEventKind::ScrollUp => false,
        _ => return Ok(()),
    };
    let size = term.size().map_err(crate::error::Error::Term)?;
    let below = crate::ui::panels_height(&app.state, size);
    let (_, preview_rows) = super::rows(size.1, below);
    let lines = app.state.config.general.mouse_scroll_lines;
    let Some(pipeline_app) = pipeline_app_mut(app) else {
        return Ok(());
    };
    if mouse.row < preview_rows {
        match pipeline_app.preview.view_mut() {
            Some(View::Screen(screen)) if down => screen.scroll_view_down(lines),
            Some(View::Screen(screen)) => screen.scroll_view_up(lines),
            Some(View::Rows { rows, top }) => {
                let last = rows.len().saturating_sub(preview_rows as usize);
                *top = if down {
                    (*top + lines).min(last)
                } else {
                    top.saturating_sub(lines)
                };
            }
            _ => {}
        }
    } else if mouse.row >= preview_rows + below + 3 {
        match pipeline_app.tree.as_mut() {
            Some(tree) if down => tree.next(),
            Some(tree) => tree.previous(),
            None if down => pipeline_app.list.next(),
            None => pipeline_app.list.previous(),
        }
    }
    app.stage_redraw();
    Ok(())
}

/// Insert pasted text where the pipeline app's text cursor is.
pub(crate) fn paste(app: &mut App, text: &str) {
    if let Some(pipeline_app) = pipeline_app_mut(app) {
        match &mut pipeline_app.tree {
            Some(tree) => tree.typed.paste(text),
            None => pipeline_app.paste(text),
        }
    }
}

/// Wait for the list to have every item the command lists and for them to be matched, and say
/// whether it did, or that it is taking too long. Typing and moving never wait for the list; an
/// action does, as opening the file view waits for its rows, since the item meant may not have
/// arrived.
fn wait_listed(app: &mut App, term: &mut Term) -> bool {
    let listing = format!("Listing {}", pipeline_app_mut(app).unwrap().name());
    let busy = term.busy(
        &listing,
        crate::style::Style::from(&app.state.config.style.info_msg),
    );
    let deadline = Instant::now() + LISTED_WITHIN;
    let pipeline_app = pipeline_app_mut(app).unwrap();
    // A run waiting for keys to stop or for its debounce is what the action is meant for.
    pipeline_app.run_if_due(true);
    loop {
        pipeline_app.list.tick();
        if pipeline_app.list.is_settled() {
            break;
        }
        if Instant::now() > deadline {
            busy.finish();
            app.display_error("The list is still being made: try again when it is".to_owned());
            return false;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    busy.finish();
    true
}

/// Choose the selected item, or what is typed where that may be chosen, closing the pipeline app.
fn choose_selected(app: &mut App, term: &mut Term) -> Res<()> {
    if !wait_listed(app, term) {
        return Ok(());
    }
    let pipeline_app = pipeline_app_mut(app).unwrap();
    let Source::Chooser(chooser) = &pipeline_app.source else {
        unreachable!("only a chooser chooses");
    };
    let typed = pipeline_app.filter();
    let value = match pipeline_app.list.selected_item() {
        Some(item) => item.fields.get("id").cloned(),
        None if chooser.typed && !typed.is_empty() => Some(typed.to_owned()),
        None => None,
    };
    let Some(value) = value else {
        return Ok(());
    };
    let chosen = Rc::clone(&chooser.chosen);
    app.state.screens.pop();
    chosen(app, term, value)
}

/// Do `action` with the selected item, once the list has every item the command lists and they
/// are matched.
fn act(app: &mut App, term: &mut Term, action: Action) -> Res<()> {
    if action.target == Target::Op {
        return replace_matches(app, term);
    }
    // A value that is the same for every item needs none.
    if action.target == Target::Choose
        && let Argument::Template(value) = &action.argument
        && !value.contains('{')
    {
        return give_chosen(app, value.clone());
    }
    if !wait_listed(app, term) {
        return Ok(());
    }
    let pipeline_app = pipeline_app_mut(app).unwrap();
    let Some(fields) = pipeline_app.selected_fields() else {
        return Ok(());
    };
    let name = pipeline_app.config.name.clone();
    let root = pipeline_app.root.clone();
    remember_typed(app)?;
    let argument = match argument(&action, &fields, &root, &name) {
        Ok(argument) => argument,
        Err(error) => {
            app.display_error(error);
            return Ok(());
        }
    };
    match action.target {
        Target::Open | Target::Edit | Target::AltEdit => {
            let (path, line) = match &action.argument {
                // A command prints a path alone.
                Argument::Command(_) => (argument, None),
                Argument::Template(_) => {
                    let words = shell_words::split(&argument).unwrap_or_default();
                    match &words[..] {
                        [path] => (path.clone(), None),
                        [path, line] => (path.clone(), line.parse().ok()),
                        _ => {
                            app.display_error(format!(
                                "Cannot {}: '{argument}' is not a path, or a path and a line",
                                doing(&action)
                            ));
                            return Ok(());
                        }
                    }
                }
            };
            match action.target {
                Target::Open => crate::ops::pr::open_file_view(app, term, path, line),
                Target::AltEdit => crate::ops::show::open_in_alt_editor(app, term, &path, line),
                _ => {
                    crate::ops::show::open_in_editor(app, term, &root.join(&path), line, None)?;
                    if let Some(pipeline_app) = pipeline_app_mut(app) {
                        pipeline_app.came_back();
                    }
                    Ok(())
                }
            }
        }
        Target::Run => app.run_shell_async(term, &argument, name, vec![]),
        Target::Review => {
            let selector = match &shell_words::split(&argument).unwrap_or_default()[..] {
                [selector] => selector.clone(),
                _ => {
                    app.display_error(format!(
                        "Cannot open review: '{argument}' is not a PR number or URL"
                    ));
                    return Ok(());
                }
            };
            crate::ops::branch::checkout_github_pr(app, term, &selector)?;
            crate::ops::pr::open_current(app, term, selector.parse().ok())
        }
        Target::Choose => {
            let value = match &action.argument {
                Argument::Command(_) => argument,
                // Its field was quoted, as for a shell.
                Argument::Template(_) => {
                    shell_words::split(&argument).unwrap_or_default().join(" ")
                }
            };
            give_chosen(app, value)
        }
        Target::Op => unreachable!("done before an item is chosen"),
    }
}

/// Give `value`, chosen in the pipeline app, to what waits for it, which closes the pipeline app;
/// or if it was opened alone, quit, for delta tui to print it. One a key opened over a screen has
/// nothing to give it to.
fn give_chosen(app: &mut App, value: String) -> Res<()> {
    let alone = app.state.screens.len() == 1;
    let pipeline_app = pipeline_app_mut(app).unwrap();
    if pipeline_app.awaited {
        remember_typed(app)?;
        app.state.chosen = Some(value);
        return Ok(());
    }
    if !alone {
        let name = pipeline_app.name().to_owned();
        app.display_error(format!(
            "{name} is for choosing from another program: `delta tui --app {name}` prints what is \
             chosen"
        ));
        return Ok(());
    }
    app.state.chosen = Some(value);
    close(app)
}

/// What `action`'s argument is for the item of the app `app` with `fields`: its template filled
/// in, quoted for the shell, so that what is opened or edited is split back into the path and
/// line; or what its command prints.
fn argument(
    action: &Action,
    fields: &HashMap<String, String>,
    root: &Path,
    app: &str,
) -> Result<String, String> {
    let doing = doing(action);
    let missing = |name: String| super::config::missing_field(&doing, &name, fields);
    match &action.argument {
        Argument::Template(template) => {
            super::config::fill(template, fields, true).map_err(missing)
        }
        Argument::Command(command) => {
            let command = super::config::fill(command, fields, true).map_err(missing)?;
            printed(&command, root, app)
        }
    }
}

/// What `action` does, as an error message says it couldn't: `open file`, `run ctrl+o`.
fn doing(action: &Action) -> String {
    match action.target {
        Target::Open => "open file".to_owned(),
        Target::Edit | Target::AltEdit => "edit file".to_owned(),
        Target::Review => "open review".to_owned(),
        Target::Choose => "choose this".to_owned(),
        Target::Run | Target::Op => format!("run {}", action.key),
    }
}

/// What `command`, run in `root` for the app `app`, prints, or what went wrong.
pub(crate) fn printed(command: &str, root: &Path, app: &str) -> Result<String, String> {
    let mut sh = Command::new("sh");
    sh.arg("-c").arg(command).current_dir(root);
    let output =
        crate::diff_renderer::run_command(sh, None, &Killer::default()).map_err(|failure| {
            match failure {
                Failure::NotStarted(e) => format!("{app}: couldn't run {command}: {e}"),
                Failure::Exited { said, status } => match said.trim() {
                    "" => format!("{app}: {command} exited with {status}"),
                    said => format!("{app}: {said}"),
                },
                failure => format!("{app}: {}", failure.of_command(command)),
            }
        })?;
    let printed = output.trim();
    if printed.is_empty() {
        return Err(format!("{app}: {command} printed nothing"));
    }
    Ok(printed.to_owned())
}

/// Replace every match of what the list lists, an rg command's matches, in the files of the
/// rows listed, with what the user types.
fn replace_matches(app: &mut App, term: &mut Term) -> Res<()> {
    // The search to replace is the one a run that is due makes.
    if !wait_listed(app, term) {
        return Ok(());
    }
    let pipeline_app = pipeline_app_mut(app).unwrap();
    if !pipeline_app.is_current() {
        app.display_error("The list isn't the line's search: fix the line so that it runs");
        return Ok(());
    }
    let pipeline_app = pipeline_app_mut(app).unwrap();
    let argv = match pipeline_app.list.job().map(|job| &job.exec) {
        Some(super::run::Exec::Argv(argv)) if replace::can_replace(argv) => argv.clone(),
        _ => {
            app.display_error("Replace needs rg: search with rg to replace");
            return Ok(());
        }
    };
    // The files listed, as rg run where the list's command runs prints their paths.
    let dir = pipeline_app.list.dir().to_owned();
    let listed: std::collections::HashSet<String> = pipeline_app
        .list
        .matched_items()
        .filter_map(|item| item.fields.get("file"))
        .filter_map(|file| match Path::new(file).is_absolute() {
            true => Some(file.as_str()),
            false => file.strip_prefix(&dir),
        })
        .map(str::to_owned)
        .collect();
    let run_in = pipeline_app.root.join(&dir);
    let history = HistoryKind::PipelineApp(pipeline_app.config.name.clone(), "replace");
    let replacement = match app.prompt(
        term,
        &crate::app::PromptParams {
            prompt: "Replace with".into(),
            history: Some(history),
            ..Default::default()
        },
    ) {
        Ok(replacement) => replacement,
        Err(crate::error::Error::PromptAborted) => return Ok(()),
        Err(e) => return Err(e),
    };
    if replacement.is_empty() {
        return Ok(());
    }
    let listed = |path: &Path| {
        let path = path.to_string_lossy();
        listed.contains(path.strip_prefix("./").unwrap_or(&path))
    };
    match replace::replace(&argv, &replacement, &run_in, &listed) {
        Ok(done) => app.display_info(done),
        Err(error) => app.display_error(error),
    }
    if let Some(pipeline_app) = pipeline_app_mut(app) {
        pipeline_app.came_back();
    }
    Ok(())
}

/// Remember the line, if it was edited, as the pipeline app is closed or an item is gone to.
fn remember_typed(app: &mut App) -> Res<()> {
    if let Some((kind, typed)) = pipeline_app_mut(app).unwrap().typed_to_remember() {
        app.state.prompt.remember(&kind, &typed)?;
        // Read again, with this line, at the next alt+up.
        pipeline_app_mut(app).unwrap().history = None;
    }
    Ok(())
}

/// Close the pipeline app, remembering what was typed, and come back to the screen under it.
fn close(app: &mut App) -> Res<()> {
    remember_typed(app)?;
    // Opened from the command line, with nothing under it.
    if app.state.screens.len() == 1 {
        app.state.quit = true;
        return Ok(());
    }
    app.state.screens.pop();
    app.screen_mut().come_back()
}
