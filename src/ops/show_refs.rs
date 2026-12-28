use super::Action;
use crate::{app::App, screen, term::Term};
use std::rc::Rc;

pub(crate) fn show_refs() -> Option<Action> {
    Some(Rc::new(|app: &mut App, _term: &mut Term| {
        goto_refs_screen(app)
    }))
}

fn goto_refs_screen(app: &mut App) -> crate::Res<()> {
    let repo = app.state.repo()?;
    app.state.screens.drain(1..);
    let params = app.render_params(app.state.screens.last().unwrap().size());
    app.state
        .screens
        .push(screen::show_refs::create(repo, params).expect("Couldn't create screen"));
    Ok(())
}
