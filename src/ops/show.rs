use crate::{
    Action,
    app::State,
    error::Error,
    item_data::{ItemData, Ref},
    items::RenderParams,
    screen::{self, Screen},
};
use core::str;
use std::{path::Path, process::Command, rc::Rc};

pub(crate) fn show(target: &ItemData) -> Option<Action> {
    show_screen(target).or_else(|| show_in_editor(target))
}

/// Show without leaving gitu: a commit, tag or stash opens on its own screen,
/// and a folded file or hunk unfolds. Anything else, such as a file already
/// unfolded, is left as it is.
pub(crate) fn show_or_unfold(target: &ItemData) -> Option<Action> {
    if let Some(action) = show_screen(target) {
        return Some(action);
    }
    if !target.is_section() {
        return None;
    }
    Some(Rc::new(|app, _term| app.screen_mut().unfold()))
}

/// What the menu calls show-or-unfold on the selected item. The help lists it as Unfold on a
/// section already unfolded, where it does nothing, since which ops are listed is decided without
/// the fold state.
pub(crate) fn show_or_unfold_label(state: &State) -> String {
    let item = state.screens.last().unwrap().get_selected_item();
    if show_screen(&item.data).is_some() {
        "Show".into()
    } else {
        "Unfold".into()
    }
}

fn show_screen(target: &ItemData) -> Option<Action> {
    match target {
        ItemData::Header(crate::item_data::SectionHeader::Pr(_)) => Some(Rc::new(|app, term| {
            crate::ops::pr::open_current(app, term, None)
        })),
        ItemData::Commit { oid, .. }
        | ItemData::Reference {
            kind: Ref::Tag(oid),
            ..
        }
        | ItemData::Reference {
            kind: Ref::Head(oid),
            ..
        } => goto_show_screen(oid.clone(), None),
        ItemData::BlameHeader {
            commit_hash,
            file_path,
            line_num,
            ..
        } if !is_null_oid(commit_hash) => {
            goto_show_screen(commit_hash.clone(), Some((file_path.clone(), *line_num)))
        }
        ItemData::BlameCodeLine {
            commit_hash,
            file_path,
            orig_line_num,
            ..
        } if !is_null_oid(commit_hash) => goto_show_screen(
            commit_hash.clone(),
            Some((file_path.clone(), *orig_line_num)),
        ),
        ItemData::Stash { stash_ref, .. } => goto_show_stash_screen(stash_ref.clone()),
        _ => None,
    }
}

fn show_in_editor(target: &ItemData) -> Option<Action> {
    let (file, line) = editor_target(target)?;
    let align_row = matches!(target, ItemData::HunkLine { .. });
    editor(Path::new(&file), line, align_row)
}

/// The file an editor opens for `target`, and the line to open it at: the
/// first change of a hunk, or a line's own.
fn editor_target(target: &ItemData) -> Option<(String, Option<u32>)> {
    match target {
        ItemData::Untracked(u) => Some((u.to_str()?.to_owned(), None)),
        ItemData::Delta { diff, file_i, .. } => {
            let file_path = &diff.file_diffs[*file_i].header.new_file;
            Some((file_path.fmt(&diff.text).to_string(), None))
        }
        ItemData::Hunk {
            diff,
            file_i,
            hunk_i,
        } => {
            let file_path = &diff.file_diffs[*file_i].header.new_file;
            Some((
                file_path.fmt(&diff.text).to_string(),
                Some(diff.file_line_of_first_diff(*file_i, *hunk_i) as u32),
            ))
        }
        ItemData::HunkLine {
            diff,
            file_i,
            hunk_i,
            line_i,
            ..
        } => {
            let file_path = &diff.file_diffs[*file_i].header.new_file;
            Some((
                file_path.fmt(&diff.text).to_string(),
                Some(diff.hunk_line_new_file_num(*file_i, *hunk_i, *line_i)),
            ))
        }
        _ => None,
    }
}

/// Open a file, hunk or line in `delta.alt-editor`: an editor that opens it
/// in a window of its own, such as a GUI editor, so it runs as a command does,
/// with gitu staying on screen.
pub(crate) fn show_in_alt_editor(target: &ItemData) -> Option<Action> {
    let (file, line) = editor_target(target)?;
    Some(Rc::new(move |app, term| {
        open_in_alt_editor(app, term, &file, line)
    }))
}

/// Open `file`, relative to the project's root, at `line` in `delta.alt-editor`.
pub(crate) fn open_in_alt_editor(
    app: &mut crate::app::App,
    term: &mut crate::term::Term,
    file: &str,
    line: Option<u32>,
) -> crate::Res<()> {
    let Some(editor) = app.state.config.general.alt_editor.clone() else {
        app.display_error("No alt editor is set: set delta.alt-editor");
        return Ok(());
    };
    let program = editor.split_whitespace().next().unwrap_or_default();
    let args = line_args(file, line, program.to_lowercase());
    let command = std::iter::once(editor.clone())
        .chain(args.iter().map(|arg| shell_words::quote(arg).into_owned()))
        .collect::<Vec<_>>()
        .join(" ");
    app.run_shell_async(term, &command, command.clone(), vec![])
}

fn goto_show_screen(r: String, target: Option<(String, u32)>) -> Option<Action> {
    Some(Rc::new(move |app, term| {
        let params = app.render_params(term.size().map_err(Error::Term)?);
        // A target has to be found among the rows, so they are all drawn first.
        let params = RenderParams {
            streaming: params.streaming && target.is_none(),
            ..params
        };
        let mut screen =
            screen::pager::show(app.state.repo()?, params, &r).expect("Couldn't create screen");
        if let Some((file, line_num)) = &target {
            select_line(&mut screen, file, *line_num);
        }
        app.state.screens.push(screen);
        Ok(())
    }))
}

/// Put the cursor on `line_num` of `file` as the commit left it, or on the file
/// when the commit did not touch that line.
fn select_line(screen: &mut Screen, file: &str, line_num: u32) {
    let found = screen.select_matching(|data| {
        if let ItemData::HunkLine {
            diff,
            file_i,
            hunk_i,
            line_i,
            line_range,
            ..
        } = data
        {
            if diff.file_diffs[*file_i].header.new_file.fmt(&diff.text) != file {
                return false;
            }
            let line = &diff.hunk_content(*file_i, *hunk_i)[line_range.clone()];
            !line.starts_with('-')
                && diff.hunk_line_new_file_num(*file_i, *hunk_i, *line_i) == line_num
        } else {
            false
        }
    });
    if !found {
        screen.select_matching(|data| {
            matches!(data, ItemData::Delta { diff, file_i, .. }
                if diff.file_diffs[*file_i].header.new_file.fmt(&diff.text) == file)
        });
    }
}

fn goto_show_stash_screen(stash_ref: String) -> Option<Action> {
    Some(Rc::new(move |app, term| {
        app.state.screens.push(
            screen::show_stash::create(
                app.state.repo()?,
                app.render_params(term.size().map_err(Error::Term)?),
                stash_ref.clone(),
            )
            .expect("Couldn't create stash screen"),
        );
        Ok(())
    }))
}

fn is_null_oid(hash: &str) -> bool {
    hash.chars().all(|c| c == '0')
}

pub(crate) const EDITOR_VARS: [&str; 4] = ["GITU_SHOW_EDITOR", "VISUAL", "EDITOR", "GIT_EDITOR"];
fn editor(file: &Path, maybe_line: Option<u32>, align_row: bool) -> Option<Action> {
    let file = file.to_path_buf();
    Some(Rc::new(move |app, term| {
        let screen_row = align_row.then(|| app.screen().cursor_row()).flatten();
        open_in_editor(app, term, &file, maybe_line, screen_row)
    }))
}

/// Open `file` at `maybe_line` in `GITU_SHOW_EDITOR`, `delta.editor`, or the editor the
/// environment sets, waiting for it to close.
pub(crate) fn open_in_editor(
    app: &mut crate::app::App,
    term: &mut crate::term::Term,
    file: &Path,
    maybe_line: Option<u32>,
    screen_row: Option<usize>,
) -> crate::Res<()> {
    let file = file.to_str().unwrap();
    let configured_editor = std::env::var("GITU_SHOW_EDITOR")
        .ok()
        .map(|editor| ("GITU_SHOW_EDITOR", editor))
        .or_else(|| {
            app.state
                .config
                .general
                .editor
                .clone()
                .map(|editor| ("delta.editor", editor))
        })
        .or_else(|| {
            EDITOR_VARS[1..]
                .iter()
                .find_map(|&var| std::env::var(var).ok().map(|editor| (var, editor)))
        });

    let Some((var, editor)) = configured_editor else {
        return Err(Error::NoEditorSet);
    };

    let cmd = if var == "delta.editor"
        && (crate::template::uses(&editor, "file")
            || crate::template::uses(&editor, "line")
            || crate::template::uses(&editor, "row"))
    {
        if let Err(name) = crate::template::placeholders_outside_quotes(&editor, |name| {
            matches!(name, "file" | "line" | "row")
        }) {
            app.display_error(format!(
                "delta.editor: {{{name}}} is inside quotes: put it outside them"
            ));
            return Ok(());
        }
        let filled = crate::template::fill_known(
            &editor,
            &[
                ("file", shell_words::quote(file).into_owned()),
                ("line", maybe_line.unwrap_or(1).to_string()),
                (
                    "row",
                    screen_row.map_or_else(|| "-1".to_owned(), |r| r.to_string()),
                ),
            ],
        );
        shell_command(&filled)
    } else if cfg!(windows) {
        parse_editor_command_windows(&editor, file, maybe_line)
    } else {
        parse_editor_command(&editor, file, maybe_line)
    };

    app.run_cmd_interactive(term, cmd)
        .map_err(|error| match error {
            Error::SpawnCmd(_) | Error::CmdBadExit(..) => Error::Editor {
                var,
                error: Box::new(error),
            },
            error => error,
        })?;
    app.update_screens()
}

fn shell_command(command: &str) -> Command {
    if cfg!(windows) {
        let mut cmd = Command::new("cmd");
        cmd.args(["/C", command]);
        cmd
    } else {
        let mut cmd = Command::new("sh");
        cmd.args(["-c", command]);
        cmd
    }
}

fn parse_editor_command(editor: &str, file: &str, maybe_line: Option<u32>) -> Command {
    let args = &editor.split_whitespace().collect::<Vec<_>>();
    let mut cmd = Command::new(args[0]);

    cmd.args(&args[1..]);
    cmd.args(line_args(file, maybe_line, args[0].to_lowercase()));
    cmd
}

fn parse_editor_command_windows(editor: &str, file: &str, maybe_line: Option<u32>) -> Command {
    let args = &editor.split_whitespace().collect::<Vec<_>>();
    let mut cmd = Command::new("cmd");
    cmd.arg("/C");
    cmd.arg(args[0]);

    cmd.args(&args[1..]);
    cmd.args(line_args(file, maybe_line, args[0].to_lowercase()));
    cmd
}

fn line_args(file: &str, maybe_line: Option<u32>, lower: String) -> Vec<String> {
    if let Some(line) = maybe_line {
        if lower.ends_with("vi")
            || lower.ends_with("vim")
            || lower.ends_with("nvim")
            || lower.ends_with("nano")
            || lower.ends_with("micro")
            || lower.ends_with("nvr")
            || lower.ends_with("kak")
        {
            vec![format!("+{line}"), file.to_string()]
        } else {
            vec![format!("{file}:{line}")]
        }
    } else {
        vec![file.to_string()]
    }
}

/// `git diff <commit> HEAD`: what has changed since the commit under the cursor.
pub(crate) fn diff_to_head(target: &ItemData) -> Option<Action> {
    let ItemData::Commit { oid, .. } = target else {
        return None;
    };
    let git_argv = ["git", "diff", oid, "HEAD"].map(String::from).to_vec();
    Some(Rc::new(move |app, term| {
        let params = app.render_params(term.size().map_err(Error::Term)?);
        let screen = screen::pager::live(app.state.repo()?, params, git_argv.clone())?;
        app.state.screens.push(screen);
        Ok(())
    }))
}

#[cfg(test)]
mod tests {
    use std::ffi::OsStr;

    #[test]
    fn parse_editor_command_test() {
        let cmd = super::parse_editor_command("/bin/nAnO -f", "README.md", Some(42));
        assert_eq!(cmd.get_program(), OsStr::new("/bin/nAnO"));
        assert_eq!(
            &cmd.get_args().collect::<Vec<_>>(),
            &["-f", "+42", "README.md"]
        );
    }

    #[test]
    fn parse_editor_command_test_windows() {
        let cmd = super::parse_editor_command_windows("/bin/nAnO -f", "README.md", Some(42));
        assert_eq!(cmd.get_program(), OsStr::new("cmd"));
        assert_eq!(
            &cmd.get_args().collect::<Vec<_>>(),
            &["/C", "/bin/nAnO", "-f", "+42", "README.md"]
        );
    }
}
