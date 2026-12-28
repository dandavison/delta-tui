use std::ffi::OsString;
use std::{process::Command, rc::Rc};

use crate::{Res, app::App, item_data::ItemData, menu::arg::Arg, term::Term};

use super::Action;

pub(crate) fn init_args() -> Vec<Arg> {
    vec![
        Arg::new_flag("--no-commit", "Don't commit", false),
        Arg::new_flag("--signoff", "Add Signed-off-by lines", false),
        Arg::new_flag("--edit", "Edit commit message", false),
    ]
}

pub(crate) fn cherry_pick_abort() -> Option<Action> {
    Some(Rc::new(|app: &mut App, term: &mut Term| {
        let mut cmd = Command::new("git");
        cmd.args(["cherry-pick", "--abort"]);
        app.run_cmd_interactive(term, cmd)?;
        Ok(())
    }))
}

pub(crate) fn cherry_pick_continue() -> Option<Action> {
    Some(Rc::new(|app: &mut App, term: &mut Term| {
        let mut cmd = Command::new("git");
        cmd.args(["cherry-pick", "--continue"]);
        app.run_cmd_interactive(term, cmd)?;
        Ok(())
    }))
}

pub(crate) fn cherry_pick(target: &ItemData) -> Option<Action> {
    let rev = target.rev();
    Some(Rc::new(move |app: &mut App, term: &mut Term| {
        // The menu has closed by the time one is chosen.
        let args = app.state.pending_menu.as_ref().unwrap().args();
        let default = rev.clone().or_else(|| app.selected_rev());
        super::choose_rev(
            app,
            term,
            "Cherry-pick",
            default,
            Rc::new(move |app, term, rev| run_cherry_pick(app, term, &rev, &args)),
        )
    }))
}

fn run_cherry_pick(app: &mut App, term: &mut Term, input: &str, args: &[OsString]) -> Res<()> {
    let mut cmd = Command::new("git");
    cmd.arg("cherry-pick");
    cmd.args(args);
    cmd.arg(input);
    app.run_cmd_interactive(term, cmd)
}
