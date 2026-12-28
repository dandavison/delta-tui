use super::Action;
use crate::{app::App, screen, term::Term};
use std::rc::Rc;

pub(crate) fn show_bindings() -> Option<Action> {
    Some(Rc::new(|app: &mut App, _term: &mut Term| {
        let params = app.render_params(app.screen().size());
        let screen = screen::bindings::create(params)?;
        app.state.screens.push(screen);
        Ok(())
    }))
}

/// Say what the next key pressed does, rather than doing it.
pub(crate) fn describe_key() -> Option<Action> {
    Some(Rc::new(|app: &mut App, _term: &mut Term| {
        app.state.describing_key = true;
        app.display_info("Press a key to say what it does here");
        Ok(())
    }))
}
