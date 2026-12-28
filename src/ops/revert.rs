use std::{process::Command, rc::Rc};

use crate::{
    Res,
    app::{App, PromptParams},
    item_data::Rev,
    menu::arg::Arg,
    term::Term,
};

use super::Action;

pub(crate) fn init_args() -> Vec<Arg> {
    vec![
        // -m Replay merge relative to parent (--mainline=)
        Arg::new_flag("--edit", "Edit commit message", true),
        Arg::new_flag("--no-edit", "Don't edit commit message", false),
        // =s Strategy (--strategy=)
        Arg::new_flag("--signoff", "Add Signed-off-by lines", false),
    ]
}

pub(crate) fn revert_abort() -> Option<Action> {
    Some(Rc::new(|app: &mut App, term: &mut Term| {
        let mut cmd = Command::new("git");
        cmd.args(["revert", "--abort"]);
        app.run_cmd_interactive(term, cmd)?;
        Ok(())
    }))
}

pub(crate) fn revert_continue() -> Option<Action> {
    Some(Rc::new(|app: &mut App, term: &mut Term| {
        let mut cmd = Command::new("git");
        cmd.args(["revert", "--continue"]);
        app.run_cmd_interactive(term, cmd)?;
        Ok(())
    }))
}

pub(crate) fn revert_commit() -> Option<Action> {
    Some(Rc::new(move |app: &mut App, term: &mut Term| {
        let commit = app.prompt(
            term,
            &PromptParams {
                prompt: "Revert commit".into(),
                create_default_value: Box::new(|app| {
                    app.selected_rev()
                        .as_ref()
                        .map(Rev::shorthand)
                        .map(String::from)
                }),
                ..Default::default()
            },
        )?;

        run_revert_commit(app, term, &commit)?;
        Ok(())
    }))
}

fn run_revert_commit(app: &mut App, term: &mut Term, input: &str) -> Res<()> {
    let mut cmd = Command::new("git");
    cmd.args(["revert"]);
    cmd.args(app.state.pending_menu.as_ref().unwrap().args());
    cmd.arg(input);
    app.run_cmd_interactive(term, cmd)
}
