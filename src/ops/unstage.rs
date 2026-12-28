use crate::{
    Action,
    app::App,
    git::{
        self,
        diff::{DiffType, PatchMode},
    },
    gitu_diff::Status,
    item_data::ItemData,
    term::Term,
};
use std::{path::PathBuf, process::Command, rc::Rc};

pub(crate) fn unstage(target: &ItemData) -> Option<Action> {
    let action = match target {
        // Only what the index holds can be taken back out of it.
        ItemData::Delta { diff, .. }
        | ItemData::Hunk { diff, .. }
        | ItemData::HunkLine { diff, .. }
            if !matches!(diff.diff_type, DiffType::IndexToTree) =>
        {
            return None;
        }
        ItemData::AllStaged(_) => unstage_staged(),
        ItemData::Delta { diff, file_i, .. } => {
            let diff_header = &diff.file_diffs[*file_i].header;
            let path = |file: &crate::gitu_diff::FilePath| file.fmt(&diff.text).into_owned().into();
            // A rename is staged as the old path's removal and the new path's addition.
            let paths = match diff_header.status {
                Status::Deleted => vec![path(&diff_header.old_file)],
                Status::Renamed => vec![path(&diff_header.old_file), path(&diff_header.new_file)],
                _ => vec![path(&diff_header.new_file)],
            };

            unstage_files(paths)
        }
        ItemData::Hunk {
            diff,
            file_i,
            hunk_i,
        } => unstage_patch(diff.format_hunk_patch(*file_i, *hunk_i).into_bytes()),
        ItemData::HunkLine {
            diff,
            file_i,
            hunk_i,
            line_indices,
            ..
        } => unstage_line(
            diff.format_lines_patch(*file_i, *hunk_i, line_indices, PatchMode::Reverse)
                .into_bytes(),
        ),
        _ => return None,
    };

    Some(action)
}

fn unstage_staged() -> Action {
    Rc::new(move |app: &mut App, term: &mut Term| {
        let mut cmd = Command::new("git");
        cmd.args(["reset", "HEAD", "--"]);

        app.run_cmd(term, &[], cmd)
    })
}

fn unstage_files(files: Vec<PathBuf>) -> Action {
    Rc::new(move |app: &mut App, term: &mut Term| {
        app.run_cmd(term, &[], git::restore_index(&files))
    })
}

fn unstage_patch(input: Vec<u8>) -> Action {
    Rc::new(move |app: &mut App, term: &mut Term| {
        let mut cmd = Command::new("git");
        cmd.args(["apply", "--cached", "--reverse"]);

        app.run_cmd(term, &input, cmd)
    })
}

fn unstage_line(input: Vec<u8>) -> Action {
    Rc::new(move |app: &mut App, term: &mut Term| {
        let mut cmd = Command::new("git");
        cmd.args(["apply", "--cached", "--reverse", "--recount"]);

        app.run_cmd(term, &input, cmd)
    })
}
