//! command-palette: the keys of the screen or finder it is opened over, with what each does.
//! Choosing one presses it there, so that it does exactly what it does from the keyboard.

use std::collections::BTreeMap;
use std::rc::Rc;

use crossterm::event::{Event, KeyCode, KeyEvent};
use unicode_width::UnicodeWidthStr;

use crate::{
    Res,
    app::App,
    feature_key::{FeatureKey, Named},
    menu::Menu,
    ops::Op,
    term::Term,
};

/// Open the palette over the screen or finder in view.
pub(crate) fn open(app: &mut App, term: &mut Term) -> Res<()> {
    let keys = match app.state.screens.last().and_then(|s| s.finder.as_deref()) {
        Some(finder) => finder_keys(app, finder),
        None => screen_keys(app),
    };
    // What each key does starts in one column, two spaces after the longest key.
    let width = keys.iter().map(|(keys, _)| keys.width()).max().unwrap_or(0);
    let items = keys
        .into_iter()
        .map(|(keys, what)| {
            let pad = " ".repeat(width - keys.width() + 2);
            super::Choice::new(format!("{keys}{pad}{what}"), keys)
        })
        .collect();
    super::choose(app, term, "Keys", items, false, Rc::new(press))
}

/// Press `keys`, as config writes them, a space between the keys of a sequence.
fn press(app: &mut App, term: &mut Term, keys: String) -> Res<()> {
    for key in keys.split(' ') {
        let Ok(("", combos)) = crate::key_parser::parse_config_keys(key) else {
            continue;
        };
        for (modifiers, code) in combos {
            app.handle_event(term, Event::Key(KeyEvent::new(code, modifiers)))?;
        }
    }
    Ok(())
}

/// Every key on screens, a menu's after the key that opens it from the top level, and the keys
/// config gives features, commands, views, apps and agent prompts, with what each does.
fn screen_keys(app: &App) -> Vec<(String, String)> {
    let table = app.state.config.bindings.table();
    let opens: BTreeMap<Menu, &str> = table
        .iter()
        .filter(|listed| listed.menu == Menu::Root)
        .filter_map(|listed| match (&listed.op, listed.keys.first()) {
            (Op::OpenMenu(menu), Some(key)) => Some((*menu, key.as_str())),
            _ => None,
        })
        .collect();
    let general = &app.state.config.general;
    let feature_keys = general
        .diff_renderer
        .feature_keys
        .iter()
        .filter(|(_, key)| key.code != KeyCode::Null)
        .map(|(name, key)| {
            let what = match Named::of(&app.state.config, name) {
                Named::Command => format!("Run the command {name}"),
                Named::View => format!("Open the view {name}"),
                Named::App => format!("Open the app {name}"),
                Named::AgentPrompt => format!("Send the agent prompt {name}"),
                Named::Feature => format!("Turn the feature {name} on or off"),
            };
            (key.to_string(), what)
        });
    table
        .iter()
        .filter(|listed| listed.op != Op::CommandPalette)
        .filter_map(|listed| {
            let key = listed.keys.first()?;
            let keys = match listed.menu {
                Menu::Root => key.clone(),
                menu => format!("{} {key}", opens.get(&menu)?),
            };
            Some((keys, listed.op.description().into_owned()))
        })
        .chain(feature_keys)
        .collect()
}

/// The keys of `finder`: its app's, then those every finder has, with what each does.
fn finder_keys(app: &App, finder: &super::Finder) -> Vec<(String, String)> {
    let mut keys: Vec<(String, String)> = finder
        .app
        .keys
        .iter()
        .map(|(_, action)| {
            let what = match (&action.target, &action.argument) {
                (super::app::Target::Op, _) => "replace every match with what is typed".to_owned(),
                (target, super::app::Argument::Template(argument)) => {
                    format!("{} {argument}", target.name())
                }
                (target, super::app::Argument::Command(command)) => {
                    format!("{} $({command})", target.name())
                }
            };
            (action.key.clone(), what)
        })
        .collect();
    let bindings = &app.state.config.picker_bindings;
    for (combos, what) in [
        (&bindings.next, "move the cursor down"),
        (&bindings.previous, "move the cursor up"),
        (&bindings.page_down, "move the cursor down a page"),
        (&bindings.page_up, "move the cursor up a page"),
        (
            &bindings.next_stop,
            "move the text cursor to the next of the search pattern and the filter",
        ),
        (
            &bindings.previous_stop,
            "move the text cursor to the one before of the search pattern and the filter",
        ),
        (
            &bindings.toggle_list,
            "switch between the list and the tree",
        ),
        (&bindings.cancel, "close"),
    ] {
        if let Some(combo) = combos.first() {
            keys.push((
                combo
                    .iter()
                    .map(|&(modifiers, code)| FeatureKey { modifiers, code }.to_string())
                    .collect(),
                what.to_owned(),
            ));
        }
    }
    keys.push(("alt+up".to_owned(), "the line typed before".to_owned()));
    keys.push(("alt+down".to_owned(), "the line typed after".to_owned()));
    keys
}
