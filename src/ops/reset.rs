use crate::{
    Action, Res,
    app::{App, PromptParams},
    item_data::Rev,
    menu::arg::Arg,
    term::Term,
};
use std::{process::Command, rc::Rc};

pub(crate) fn init_args() -> Vec<Arg> {
    vec![]
}

pub(crate) fn reset_soft() -> Option<Action> {
    Some(Rc::new(move |app: &mut App, term: &mut Term| {
        let rev = app.prompt(
            term,
            &PromptParams {
                prompt: "Soft reset to".into(),
                create_default_value: Box::new(|app| {
                    app.selected_rev()
                        .as_ref()
                        .map(Rev::shorthand)
                        .map(String::from)
                }),
                ..Default::default()
            },
        )?;

        run_reset_soft(app, term, &rev)?;
        Ok(())
    }))
}

fn run_reset_soft(app: &mut App, term: &mut Term, input: &str) -> Res<()> {
    let mut cmd = Command::new("git");
    cmd.args(["reset", "--soft"]);
    cmd.args(app.state.pending_menu.as_ref().unwrap().args());
    cmd.arg(input);
    app.run_cmd(term, &[], cmd)
}

pub(crate) fn reset_mixed() -> Option<Action> {
    Some(Rc::new(move |app: &mut App, term: &mut Term| {
        let rev = app.prompt(
            term,
            &PromptParams {
                prompt: "Mixed reset to".into(),
                create_default_value: Box::new(|app| {
                    app.selected_rev()
                        .as_ref()
                        .map(Rev::shorthand)
                        .map(String::from)
                }),
                ..Default::default()
            },
        )?;

        run_reset_mixed(app, term, &rev)?;
        Ok(())
    }))
}

fn run_reset_mixed(app: &mut App, term: &mut Term, input: &str) -> Res<()> {
    let mut cmd = Command::new("git");
    cmd.args(["reset", "--mixed"]);
    cmd.args(app.state.pending_menu.as_ref().unwrap().args());
    cmd.arg(input);
    app.run_cmd(term, &[], cmd)
}

pub(crate) fn reset_hard() -> Option<Action> {
    Some(Rc::new(move |app: &mut App, term: &mut Term| {
        let rev = app.prompt(
            term,
            &PromptParams {
                prompt: "Hard reset to".into(),
                create_default_value: Box::new(|app| {
                    app.selected_rev()
                        .as_ref()
                        .map(Rev::shorthand)
                        .map(String::from)
                }),
                ..Default::default()
            },
        )?;

        run_reset_hard(app, term, &rev)?;
        Ok(())
    }))
}

fn run_reset_hard(app: &mut App, term: &mut Term, input: &str) -> Res<()> {
    let mut cmd = Command::new("git");
    cmd.args(["reset", "--hard"]);
    cmd.args(app.state.pending_menu.as_ref().unwrap().args());
    cmd.arg(input);
    app.run_cmd(term, &[], cmd)
}
