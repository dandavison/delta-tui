use std::borrow::Cow;
use std::rc::Rc;

use super::Action;
use crate::{
    app::State, error::Error, git::diff::Diff, item_data::ItemData, items::Item, screen::Screen,
};

struct Copied {
    text: String,
    message: Cow<'static, str>,
}

pub(crate) fn copy(target: &ItemData, screen: &Screen) -> Option<Action> {
    if !is_copyable(target, screen) {
        return None;
    }
    Some(Rc::new(move |app, _term| {
        let Some(copied) = copied_from(app.screen()) else {
            return Ok(());
        };
        match &mut app.state.clipboard {
            Some(cb) => {
                cb.set_text(copied.text).map_err(Error::Clipboard)?;
                app.screen_mut().clear_selection();
                app.display_info(copied.message);
            }
            None => app.display_error("Clipboard not available"),
        }
        Ok(())
    }))
}

pub(crate) fn label(state: &State) -> &'static str {
    let screen = state.screens.last().unwrap();
    match &screen.get_selected_item().data {
        ItemData::Commit { .. } | ItemData::BlameHeader { .. } => "Copy hash",
        _ if screen.selected_items().len() > 1 => "Copy lines",
        _ => "Copy line",
    }
}

fn is_copyable(target: &ItemData, screen: &Screen) -> bool {
    match target {
        ItemData::Commit { .. }
        | ItemData::BlameHeader { .. }
        | ItemData::HunkLine { .. }
        | ItemData::BlameCodeLine { .. } => true,
        ItemData::Raw(text) => !text.is_empty() || screen.get_selected_item().rendered.is_some(),
        _ => false,
    }
}

fn copied_from(screen: &Screen) -> Option<Copied> {
    let selected = screen.selected_items();
    match &screen.get_selected_item().data {
        ItemData::Commit { oid, .. } => Some(Copied {
            text: oid.clone(),
            message: "Commit hash copied to clipboard".into(),
        }),
        ItemData::BlameHeader { commit_hash, .. } => Some(Copied {
            text: commit_hash.clone(),
            message: "Commit hash copied to clipboard".into(),
        }),
        ItemData::HunkLine {
            diff,
            file_i,
            hunk_i,
            ..
        } => copy_hunk_lines(diff, *file_i, *hunk_i, selected),
        ItemData::BlameCodeLine { .. } => {
            let lines: Vec<&str> = selected
                .iter()
                .filter_map(|item| match &item.data {
                    ItemData::BlameCodeLine { content, .. } => Some(content.as_str()),
                    _ => None,
                })
                .collect();
            copied_lines(&lines)
        }
        ItemData::Raw(_) => {
            let lines: Vec<String> = selected.iter().filter_map(raw_row_text).collect();
            let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
            copied_lines(&refs)
        }
        _ => None,
    }
}

fn copy_hunk_lines(diff: &Diff, file_i: usize, hunk_i: usize, selected: &[Item]) -> Option<Copied> {
    let hunk_lines: Vec<&str> = diff.hunk_content(file_i, hunk_i).lines().collect();
    let mut seen: Option<usize> = None;
    let mut lines = Vec::new();
    for item in selected {
        let ItemData::HunkLine {
            line_i,
            line_indices,
            ..
        } = &item.data
        else {
            continue;
        };
        // A side-by-side row of a removed line and an added line is the added line's.
        let idx = line_indices
            .iter()
            .copied()
            .find(|&i| hunk_lines.get(i).is_some_and(|line| line.starts_with('+')))
            .unwrap_or(*line_i);
        if seen == Some(idx) {
            continue;
        }
        seen = Some(idx);
        if let Some(line) = hunk_lines.get(idx) {
            lines.push(line.get(1..).unwrap_or_default());
        }
    }
    copied_lines(&lines)
}

fn raw_row_text(item: &Item) -> Option<String> {
    let ItemData::Raw(text) = &item.data else {
        return None;
    };
    if !text.is_empty() {
        return Some(text.clone());
    }
    let rendered = item.rendered.as_ref()?;
    let joined: String = rendered.iter().map(|(s, _)| s.as_str()).collect();
    (!joined.is_empty()).then_some(joined)
}

fn copied_lines(lines: &[&str]) -> Option<Copied> {
    if lines.is_empty() {
        return None;
    }
    let message = if lines.len() == 1 {
        Cow::Borrowed("Copied line to clipboard")
    } else {
        Cow::Owned(format!("Copied {} lines to clipboard", lines.len()))
    };
    Some(Copied {
        text: lines.join("\n"),
        message,
    })
}
