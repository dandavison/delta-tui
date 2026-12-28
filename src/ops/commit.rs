use super::Action;
use crate::{Res, app::App, menu::arg::Arg, term::Term};
use std::{
    ffi::{OsStr, OsString},
    process::Command,
    rc::Rc,
};

pub(crate) fn init_args() -> Vec<Arg> {
    vec![
        Arg::new_flag("--all", "Stage all modified and deleted files", false),
        Arg::new_flag("--allow-empty", "Allow empty commit", false),
        Arg::new_flag("--verbose", "Show diff of changes to be committed", false),
        Arg::new_flag("--no-verify", "Disable hooks", false),
        Arg::new_flag(
            "--reset-author",
            "Claim authorship and reset author date",
            false,
        ),
        // TODO -A Override the author (--author=)
        Arg::new_flag("--signoff", "Add Signed-off-by line", false),
        // TODO -C Reuse commit message (--reuse-message=)
    ]
}

pub(crate) fn commit() -> Option<Action> {
    Some(Rc::new(|app: &mut App, term: &mut Term| {
        let mut cmd = Command::new("git");
        cmd.args(["commit"]);
        cmd.args(app.state.pending_menu.as_ref().unwrap().args());
        app.run_cmd_interactive(term, cmd)?;
        Ok(())
    }))
}

pub(crate) fn commit_amend() -> Option<Action> {
    Some(Rc::new(|app: &mut App, term: &mut Term| {
        let mut cmd = Command::new("git");
        cmd.args(["commit", "--amend"]);
        cmd.args(app.state.pending_menu.as_ref().unwrap().args());
        app.run_cmd_interactive(term, cmd)?;
        Ok(())
    }))
}

pub(crate) fn commit_extend() -> Option<Action> {
    Some(Rc::new(|app: &mut App, term: &mut Term| {
        let mut cmd = Command::new("git");
        cmd.args(["commit", "--amend", "--no-edit"]);
        cmd.args(app.state.pending_menu.as_ref().unwrap().args());
        app.run_cmd_interactive(term, cmd)?;
        Ok(())
    }))
}

pub(crate) fn commit_fixup() -> Option<Action> {
    Some(Rc::new(|app: &mut App, term: &mut Term| {
        // The menu (and its args) close with the picker, so read them first.
        let args = app.state.pending_menu.as_ref().unwrap().args();
        let Some(rev) = pick_fixup_commit(app, term)? else {
            return Ok(());
        };
        app.run_cmd_interactive(term, commit_fixup_cmd(&args, &rev))
    }))
}

fn commit_fixup_cmd(args: &[OsString], rev: &OsStr) -> Command {
    let mut cmd = Command::new("git");
    cmd.args(["commit", "--fixup"]);
    cmd.arg(rev);
    cmd.args(args);
    cmd
}

pub(crate) fn commit_instant_fixup() -> Option<Action> {
    Some(Rc::new(|app: &mut App, term: &mut Term| {
        let args = app.state.pending_menu.as_ref().unwrap().args();
        let Some(rev) = pick_fixup_commit(app, term)? else {
            return Ok(());
        };
        app.run_cmd(term, &[], commit_fixup_cmd(&args, &rev))?;
        app.run_cmd(term, &[], rebase_autosquash_cmd(&rev))
    }))
}

/// Choose the commit to fix up in the log view.
fn pick_fixup_commit(app: &mut App, term: &mut Term) -> Res<Option<OsString>> {
    Ok(app.pick_commit(term)?.map(OsString::from))
}

fn rebase_autosquash_cmd(rev: &OsStr) -> Command {
    let mut cmd = Command::new("git");
    cmd.args([
        "rebase",
        "-i",
        "-q",
        "--autostash",
        "--keep-empty",
        "--autosquash",
    ]);
    cmd.arg(parent(rev));
    cmd.env("GIT_SEQUENCE_EDITOR", ":");
    cmd
}

fn parent(reference: &OsStr) -> OsString {
    let mut parent = reference.to_os_string();
    parent.push("^");
    parent
}
