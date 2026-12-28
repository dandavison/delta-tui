use super::Action;
use crate::{app::App, item_data::ItemData, rebase_todo::TodoAction, term::Term};
use std::rc::Rc;

/// Move the selected entry `offset` places, keeping the cursor on it.
pub(crate) fn move_entry(target: &ItemData, offset: isize) -> Option<Action> {
    let ItemData::RebaseTodo { todo, index } = target else {
        return None;
    };
    let (todo, index) = (Rc::clone(todo), *index);

    Some(Rc::new(move |app: &mut App, _term: &mut Term| {
        let moved_to = todo.borrow_mut().move_entry(index, offset);
        app.screen_mut().refresh()?;
        // With the entries either side in view, it shows whether to move
        // it further.
        app.screen_mut()
            .select_matching_with_neighbours_in_view(is_entry(moved_to));
        Ok(())
    }))
}

pub(crate) fn set_action(target: &ItemData, action: TodoAction) -> Option<Action> {
    let ItemData::RebaseTodo { todo, index } = target else {
        return None;
    };
    let (todo, index) = (Rc::clone(todo), *index);

    Some(Rc::new(move |app: &mut App, _term: &mut Term| {
        todo.borrow_mut().set_action(index, action);
        app.screen_mut().refresh()?;
        // Marking works down the list, so the cursor moves on to the next
        // entry, staying put on the last one. The entry after it stays in
        // view, to show whether there is another to mark.
        let screen = app.screen_mut();
        if !screen.select_matching_with_neighbours_in_view(is_entry(index + 1)) {
            screen.select_matching_with_neighbours_in_view(is_entry(index));
        }
        Ok(())
    }))
}

/// Run the rebase with the list as edited.
pub(crate) fn start(target: &ItemData) -> Option<Action> {
    let ItemData::RebaseTodo { todo, .. } = target else {
        return None;
    };
    let todo = Rc::clone(todo);

    Some(Rc::new(move |app: &mut App, term: &mut Term| {
        let Some(cmd) = todo.borrow().start()? else {
            // Editing git's own list: it is written, and git takes it from
            // here as soon as we exit.
            app.state.exit_code = 0;
            app.state.quit = true;
            return Ok(());
        };

        app.state.screens.pop();
        let result = app.run_cmd_interactive(term, cmd);
        todo.borrow().discard_file();
        result
    }))
}

fn is_entry(index: usize) -> impl Fn(&ItemData) -> bool {
    move |data| matches!(data, ItemData::RebaseTodo { index: at, .. } if *at == index)
}
