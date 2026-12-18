use super::{Action, OpTrait};
use crate::{app::State, item_data::ItemData};
use std::rc::Rc;

/// Draw the code block under the cursor in a markdown file's view, or the code blocks in the
/// comment under the cursor, as the images their `image-command` makes, or as code again.
pub(crate) struct ToggleImage;
impl OpTrait for ToggleImage {
    fn get_action(&self, target: &ItemData, _screen: &crate::screen::Screen) -> Option<Action> {
        if let ItemData::ReviewThread {
            thread_id,
            comment_id,
            ..
        }
        | ItemData::ReviewComment {
            thread_id,
            comment_id,
            ..
        } = target
        {
            let (thread_id, comment_id) = (thread_id.clone(), comment_id.clone());
            return Some(Rc::new(move |app, _term| {
                let comment = app
                    .screen()
                    .threads
                    .as_ref()
                    .and_then(|threads| threads.comment(&thread_id, &comment_id));
                let Some(comment) = comment else {
                    app.display_error("The comment is no longer there");
                    return Ok(());
                };
                toggled(
                    app,
                    crate::inline_image::toggle_blocks(&comment.body, &app.state.config),
                )
            }));
        }
        let ItemData::HunkLine {
            diff,
            file_i,
            hunk_i,
            line_i,
            ..
        } = target
        else {
            return None;
        };
        let (diff, file_i, hunk_i, line_i) = (Rc::clone(diff), *file_i, *hunk_i, *line_i);
        Some(Rc::new(move |app, _term| {
            let text = diff.hunk_content(file_i, hunk_i);
            toggled(
                app,
                crate::inline_image::toggle_block(text, line_i, &app.state.config),
            )
        }))
    }
    fn is_target_op(&self) -> bool {
        true
    }

    fn display(&self, _state: &State) -> String {
        "Draw as image or code".into()
    }
}

/// Draw the screen again after code blocks were toggled, or say why they weren't.
fn toggled(app: &mut crate::app::App, toggled: Result<(), String>) -> crate::Res<()> {
    match toggled {
        Ok(()) => {
            app.screen_mut().refresh()?;
            if crate::inline_image::making() {
                app.display_info("Making the image");
            }
            Ok(())
        }
        Err(e) => {
            app.display_error(e);
            Ok(())
        }
    }
}

/// Draw the image under the cursor larger, or smaller.
pub(crate) struct Resize(pub(crate) bool);
impl OpTrait for Resize {
    fn get_action(&self, _target: &ItemData, screen: &crate::screen::Screen) -> Option<Action> {
        let larger = self.0;
        let image = crate::inline_image::under_cursor(screen)?;
        Some(Rc::new(
            move |app, _term| match crate::inline_image::resize(&image, larger) {
                Ok(()) => app.screen_mut().refresh(),
                Err(e) => {
                    app.display_error(e);
                    Ok(())
                }
            },
        ))
    }

    fn display(&self, _state: &State) -> String {
        if self.0 { "Larger" } else { "Smaller" }.into()
    }
}
