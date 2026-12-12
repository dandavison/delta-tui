use super::{Action, OpTrait};
use crate::{
    app::{App, State},
    item_data::ItemData,
    screen,
    term::Term,
};
use std::{rc::Rc, sync::Arc};

pub(crate) struct ShowBindings;
impl OpTrait for ShowBindings {
    fn get_action(&self, _target: &ItemData, _screen: &crate::screen::Screen) -> Option<Action> {
        Some(Rc::new(|app: &mut App, _term: &mut Term| {
            let params = app.render_params(app.screen().size);
            let screen = screen::bindings::create(Arc::clone(&app.state.config), params)?;
            app.state.screens.push(screen);
            Ok(())
        }))
    }

    fn display(&self, _state: &State) -> String {
        "Key bindings".into()
    }
}

/// Say what the next key pressed does, rather than doing it.
pub(crate) struct DescribeKey;
impl OpTrait for DescribeKey {
    fn get_action(&self, _target: &ItemData, _screen: &crate::screen::Screen) -> Option<Action> {
        Some(Rc::new(|app: &mut App, _term: &mut Term| {
            app.state.describing_key = true;
            app.display_info("Press a key to say what it does here");
            Ok(())
        }))
    }

    fn display(&self, _state: &State) -> String {
        "Describe a key".into()
    }
}
