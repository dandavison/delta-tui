use super::{Action, OpTrait};
use crate::{app::State, item_data::ItemData};
use std::rc::Rc;

/// Draw the code block under the cursor in a markdown file's view as the image its
/// `image-command` makes, or as code again.
pub(crate) struct ToggleImage;
impl OpTrait for ToggleImage {
    fn get_action(&self, target: &ItemData) -> Option<Action> {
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
            match crate::inline_image::toggle_block(text, line_i, &app.state.config) {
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
        }))
    }
    fn is_target_op(&self) -> bool {
        true
    }

    fn display(&self, _state: &State) -> String {
        "Draw as image or code".into()
    }
}

/// Draw the image under the cursor larger, or smaller.
pub(crate) struct Resize(pub(crate) bool);
impl OpTrait for Resize {
    fn get_action(&self, _target: &ItemData) -> Option<Action> {
        let larger = self.0;
        Some(Rc::new(move |app, _term| {
            let Some(image) = crate::inline_image::under_cursor(app.screen()) else {
                app.display_error("No image under the cursor");
                return Ok(());
            };
            match crate::inline_image::resize(&image, larger) {
                Ok(()) => app.screen_mut().refresh(),
                Err(e) => {
                    app.display_error(e);
                    Ok(())
                }
            }
        }))
    }

    fn display(&self, _state: &State) -> String {
        if self.0 { "Larger" } else { "Smaller" }.into()
    }
}
