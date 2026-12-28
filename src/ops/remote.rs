use std::{process::Command, rc::Rc};

use crate::{
    Res,
    app::{App, PromptParams},
    term::Term,
};

use super::Action;

pub(crate) fn add_remote() -> Option<Action> {
    Some(Rc::new(|app: &mut App, term: &mut Term| {
        let remote_name = app.prompt(
            term,
            &PromptParams {
                prompt: "Remote name".into(),
                ..Default::default()
            },
        )?;

        let remote_url = app.prompt(
            term,
            &PromptParams {
                prompt: "Remote url".into(),
                ..Default::default()
            },
        )?;

        add_remote_with_name(app, term, &remote_name, &remote_url)?;

        Ok(())
    }))
}

pub(crate) fn rename_remote() -> Option<Action> {
    Some(Rc::new(|app: &mut App, term: &mut Term| {
        let remote_name = app.prompt(
            term,
            &PromptParams {
                prompt: "Rename remote".into(),
                ..Default::default()
            },
        )?;

        let new_remote_name = app.prompt(
            term,
            &PromptParams {
                prompt: "Rename to".into(),
                ..Default::default()
            },
        )?;

        run_rename_remote(app, term, &remote_name, &new_remote_name)?;
        Ok(())
    }))
}

pub(crate) fn remove_remote() -> Option<Action> {
    Some(Rc::new(|app: &mut App, term: &mut Term| {
        let remote_name = app.prompt(
            term,
            &PromptParams {
                prompt: "Delete remote".into(),
                ..Default::default()
            },
        )?;

        app.confirm(term, "Really delete remote? [y/n]")?;
        run_remove_remote(app, term, &remote_name)?;

        Ok(())
    }))
}

fn run_remove_remote(app: &mut App, term: &mut crate::term::Term, remote_name: &str) -> Res<()> {
    let mut cmd = Command::new("git");
    cmd.args(["remote", "remove", remote_name]);

    app.run_cmd(term, &[], cmd)?;
    Ok(())
}

fn run_rename_remote(
    app: &mut App,
    term: &mut crate::term::Term,
    remote_name: &str,
    new_remote_name: &str,
) -> Res<()> {
    let mut cmd = Command::new("git");
    cmd.args(["remote", "rename", remote_name, new_remote_name]);

    app.run_cmd(term, &[], cmd)?;
    Ok(())
}

fn add_remote_with_name(
    app: &mut App,
    term: &mut Term,
    remote_name: &str,
    remote_url: &str,
) -> Res<()> {
    let mut cmd = Command::new("git");
    cmd.args(["remote", "add", remote_name, remote_url]);

    app.run_cmd(term, &[], cmd)?;
    Ok(())
}
