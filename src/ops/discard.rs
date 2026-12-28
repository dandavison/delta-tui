use super::Action;
use crate::{
    Res,
    app::App,
    config::ConfirmDiscardOption,
    git::{
        self,
        diff::{DiffType, PatchMode},
    },
    item_data::{ItemData, Ref},
    term::Term,
};
use std::{path::PathBuf, process::Command, rc::Rc};

pub(crate) fn discard(target: &ItemData) -> Option<Action> {
    let action = match target {
        ItemData::Reference {
            kind: Ref::Head(branch),
            ..
        } => discard_branch(branch.clone()),
        target if super::is_patch_of_merge_conflict(target, true) => {
            super::refuse_patch_of_merge_conflict()
        }
        ItemData::Untracked(file) => clean_file(file.clone()),
        ItemData::ReviewThread { .. } | ItemData::ReviewComment { .. } => {
            let (thread_id, comment_id) = super::pr::comment_of(target)?;
            super::pr::delete_comment(thread_id, comment_id)
        }
        ItemData::Delta { diff, file_i, .. } => {
            let patch = diff.format_file_patch(*file_i);
            reverse(&diff.diff_type, patch, ConfirmDiscardOption::File)
        }
        ItemData::Hunk {
            diff,
            file_i,
            hunk_i,
        } => {
            let patch = diff.format_hunk_patch(*file_i, *hunk_i);
            reverse(&diff.diff_type, patch, ConfirmDiscardOption::Hunk)
        }
        ItemData::HunkLine {
            diff,
            file_i,
            hunk_i,
            line_indices,
            ..
        } => {
            let patch = diff.format_lines_patch(*file_i, *hunk_i, line_indices, PatchMode::Reverse);
            reverse(&diff.diff_type, patch, ConfirmDiscardOption::Line)
        }
        _ => return None,
    };

    Some(action)
}

fn discard_branch(branch: String) -> Action {
    Rc::new(move |app, term| {
        app.confirm(term, "Really discard? [y/n]")?;
        super::branch::delete_branch(app, term, &branch)
    })
}

fn clean_file(file: PathBuf) -> Action {
    Rc::new(move |app, term| {
        confirm_discard(app, term, ConfirmDiscardOption::File)?;

        let mut cmd = git::with_literal_paths();
        cmd.args(["clean", "--force", "--"]);
        cmd.arg(&file);

        app.run_cmd(term, &[], cmd)
    })
}

/// Discards `patch`, a file's, a hunk's or lines' (`level`), from the
/// worktree, and from the index too unless the diff is the worktree's.
fn reverse(diff_type: &DiffType, patch: String, level: ConfirmDiscardOption) -> Action {
    let patch_bytes = patch.into_bytes();
    let from_index = !matches!(diff_type, DiffType::WorkdirToIndex);

    Rc::new(move |app, term| {
        confirm_discard(app, term, level)?;

        let mut cmd = Command::new("git");
        cmd.args(["apply", "--reverse"]);
        if from_index {
            cmd.arg("--index");
        }
        cmd.arg("--recount");
        app.run_cmd(term, &patch_bytes, cmd)
    })
}

/// Asks before discarding at `level` if `confirm_discard` is that level or finer.
fn confirm_discard(app: &mut App, term: &mut Term, level: ConfirmDiscardOption) -> Res<()> {
    if app.state.config.general.confirm_discard <= level {
        app.confirm(term, "Really discard? [y/n]")?;
    }
    Ok(())
}
