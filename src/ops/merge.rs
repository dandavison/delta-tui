use super::Action;
use crate::{Res, app::App, item_data::ItemData, menu::arg::Arg, term::Term};

use std::ffi::OsString;
use std::{process::Command, rc::Rc};

pub(crate) fn init_args() -> Vec<Arg> {
    vec![
        Arg::new_flag("--ff-only", "Fast-forward only", false),
        Arg::new_flag("--no-ff", "No fast-forward", false),
    ]
}

pub(crate) fn merge_continue() -> Option<Action> {
    Some(Rc::new(|app: &mut App, term: &mut Term| {
        let mut cmd = Command::new("git");
        cmd.args(["merge", "--continue"]);
        app.run_cmd_interactive(term, cmd)?;
        Ok(())
    }))
}

pub(crate) fn merge_abort() -> Option<Action> {
    Some(Rc::new(|app: &mut App, term: &mut Term| {
        let mut cmd = Command::new("git");
        cmd.args(["merge", "--abort"]);
        app.run_cmd_interactive(term, cmd)?;
        Ok(())
    }))
}

fn run_merge(app: &mut App, term: &mut Term, rev: &str, args: &[OsString]) -> Res<()> {
    let mut cmd = Command::new("git");
    cmd.arg("merge");
    cmd.args(args);
    cmd.arg(rev);
    app.run_cmd_interactive(term, cmd)?;
    Ok(())
}

pub(crate) fn merge(target: &ItemData) -> Option<Action> {
    let rev = target.rev();
    Some(Rc::new(move |app: &mut App, term: &mut Term| {
        let args = app.state.pending_menu.as_ref().unwrap().args();
        super::choose_rev(
            app,
            term,
            "Merge",
            rev.clone(),
            Rc::new(move |app, term, rev| run_merge(app, term, &rev, &args)),
        )
    }))
}
