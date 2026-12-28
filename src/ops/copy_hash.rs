use super::Action;
use crate::{error::Error, item_data::ItemData};
use std::rc::Rc;

pub(crate) fn copy_hash(target: &ItemData) -> Option<Action> {
    match target {
        ItemData::Commit { oid, .. } => copy(oid.clone()),
        _ => None,
    }
}

fn copy(r: String) -> Option<Action> {
    Some(Rc::new(move |app, _term| {
        match &mut app.state.clipboard {
            Some(cb) => {
                cb.set_text(r.clone()).map_err(Error::Clipboard)?;
                app.display_info("Commit hash copied to clipboard");
            }
            None => app.display_error("Clipboard not available"),
        }
        Ok(())
    }))
}
