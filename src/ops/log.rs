use super::Action;
use crate::{
    Res,
    app::{App, PromptParams},
    error::Error,
    item_data::Rev,
    menu::arg::{Arg, any_regex, positive_number},
    screen,
    term::Term,
};
use git2::Oid;
use regex::Regex;
use std::rc::Rc;

pub(crate) fn init_args() -> Vec<Arg> {
    vec![
        Arg::new_arg(
            "-n",
            "Limit number of commits",
            Some(|| 256),
            positive_number,
        ),
        Arg::new_arg("--grep", "Search messages", None, any_regex),
        // Arg::new_str("-S", "Search occurrences"), // TODO: Implement search
    ]
}

/// The current branch's log, or, on a PR's screen, the PR's: its commits, on top of its screen.
pub(crate) fn log_current() -> Option<Action> {
    Some(Rc::new(|app: &mut App, _term: &mut Term| {
        let range = match app.screen().threads().and_then(|t| t.local()) {
            Some(local) => Some(local.log_range()?),
            None => None,
        };
        match range {
            Some(range) => push_log_screen(app, vec![range]),
            None => goto_log_screen(app, None),
        }
    }))
}

pub(crate) fn log_other() -> Option<Action> {
    Some(Rc::new(move |app: &mut App, term: &mut Term| {
        let rev = app.prompt(
            term,
            &PromptParams {
                prompt: "Log rev".into(),
                create_default_value: Box::new(|app| {
                    app.selected_rev()
                        .as_ref()
                        .map(Rev::shorthand)
                        .map(String::from)
                }),
                ..Default::default()
            },
        )?;

        run_log_other(app, term, &rev)?;
        Ok(())
    }))
}

fn run_log_other(app: &mut App, _term: &mut Term, result: &str) -> Res<()> {
    let oid_result = match app.state.repo()?.revparse_single(result) {
        Ok(rev) => Ok(rev.id()),
        Err(err) => Err(Error::FindGitRev(err)),
    };

    let oid = oid_result?;

    goto_log_screen(app, Some(oid))
}

fn goto_log_screen(app: &mut App, rev: Option<Oid>) -> Res<()> {
    app.state.screens.drain(1..);
    push_log_screen(app, rev.map(|oid| oid.to_string()).into_iter().collect())
}

/// Open the log of `revs` on top of the screen in view, as the log menu's arguments limit it.
fn push_log_screen(app: &mut App, revs: Vec<String>) -> Res<()> {
    let params = app.render_params(app.state.screens.last().unwrap().size());
    let limit = *app
        .state
        .pending_menu
        .as_ref()
        .and_then(|m| m.args.get("-n"))
        .and_then(|arg| arg.value_as::<u32>())
        .unwrap_or(&u32::MAX);

    let msg_regex_menu = app
        .state
        .pending_menu
        .as_ref()
        .and_then(|m| m.args.get("--grep"));

    let msg_regex = msg_regex_menu.and_then(|arg| arg.value_as::<Regex>().cloned());

    app.state.screens.push(screen::pager::log(
        app.state.repo()?,
        params,
        limit as usize,
        revs,
        msg_regex.as_ref(),
    )?);
    Ok(())
}
