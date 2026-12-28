//! command-palette: every key of the screen or finder it is opened from, with what it does;
//! choosing one does it there.

use super::*;

/// The palette lists the screen's keys with what each does, a menu's after the key opening it.
#[test]
fn alt_slash_lists_every_key_with_what_it_does() {
    let mut ctx = setup_clone!();
    let mut app = ctx.init_app();

    ctx.update(&mut app, keys("<alt+/>branch"));

    let finder = ctx.wait_for_finder(&mut app, |finder| finder.filter() == "branch");
    assert!(
        finder
            .items()
            .iter()
            .any(|item| item.starts_with("b b ") && item.contains("Check out a branch")),
        "{finder:#?}"
    );
}

/// Choosing a key does what the key does on the screen the palette was opened from.
#[test]
fn choosing_a_key_does_what_it_does() {
    let mut ctx = setup_clone!();
    let mut app = ctx.init_app();

    ctx.update(&mut app, keys("<alt+/>check out a branch<enter>"));

    let finder = ctx.wait_for_finder(&mut app, |finder| finder.state().name == "Checkout");
    assert_eq!(app.state.screens.len(), 2, "{finder:#?}");
}

/// Opened from a finder, the palette lists the finder's own keys.
#[test]
fn opened_from_search_it_lists_searchs_keys() {
    let mut ctx = setup_clone!();
    let mut app = ctx.init_app();

    ctx.update(&mut app, keys(",<alt+/>"));

    for key in ["enter", "ctrl+r", "tab", "shift+tab", "pageup", "pagedown"] {
        ctx.update(&mut app, keys(&format!("<ctrl+u>{key}")));
        let finder = ctx.wait_for_finder(&mut app, |finder| finder.filter() == key);
        assert!(
            finder
                .items()
                .iter()
                .any(|item| item.starts_with(&format!("{key}  "))),
            "{key}: {finder:#?}"
        );
    }
}

/// Choosing a finder's key does it in the finder.
#[test]
fn choosing_a_finders_key_does_it_in_the_finder() {
    let mut ctx = setup_clone!();
    let mut app = ctx.init_app();
    ctx.update(&mut app, keys(","));

    ctx.update(&mut app, keys("<alt+/>tab<enter>"));

    let finder = ctx.finder();
    let state = finder.state();
    assert_eq!(state.name, "search", "{finder:#?}");
    assert_eq!(state.position, state.line.chars().count(), "{finder:#?}");
}

/// The keys config gives commands, views, apps and features are listed, with what each opens,
/// runs or turns on and off.
#[test]
fn feature_keys_are_listed_with_what_they_do() {
    let mut ctx = setup_clone!();
    let config = ctx.config();
    config
        .general
        .commands
        .insert("record".to_owned(), "echo hi > recorded".to_owned());
    config
        .general
        .diff_renderer
        .feature_keys
        .insert("record".to_owned(), 't'.into());
    config
        .general
        .diff_renderer
        .feature_keys
        .insert("prs".to_owned(), 'J'.into());
    let mut app = ctx.init_app();

    ctx.update(&mut app, keys("<alt+/>record"));
    let finder = ctx.wait_for_finder(&mut app, |finder| finder.filter() == "record");
    assert!(
        finder
            .items()
            .iter()
            .any(|item| item.starts_with("t  ") && item.contains("Run the command record")),
        "{finder:#?}"
    );

    ctx.update(&mut app, keys("<ctrl+u>prs"));
    let finder = ctx.wait_for_finder(&mut app, |finder| finder.filter() == "prs");
    assert!(
        finder
            .items()
            .iter()
            .any(|item| item.starts_with("J  ") && item.contains("Open the app prs")),
        "{finder:#?}"
    );
}

/// The palette's key is the `command-palette` binding, on screens and in finders, so that a user
/// whose terminal does not send alt+/ can choose another.
#[test]
fn the_palette_opens_with_the_key_it_is_bound_to() {
    let mut ctx = setup_clone!();
    ctx.config().bindings.push_test(
        crate::bindings::Binding::parse(
            crate::menu::Menu::Root,
            "f1",
            crate::ops::Op::CommandPalette,
        )
        .unwrap(),
    );
    let mut app = ctx.init_app();

    ctx.update(&mut app, keys("<f1>branch"));
    let finder = ctx.wait_for_finder(&mut app, |finder| finder.filter() == "branch");
    assert_eq!(finder.state().name, "Keys", "{finder:#?}");

    ctx.update(&mut app, keys("<esc>,<f1>ctrl+s"));
    let finder = ctx.wait_for_finder(&mut app, |finder| finder.filter() == "ctrl+s");
    assert_eq!(finder.state().name, "Keys", "{finder:#?}");
}

/// The column where `row`'s description starts: after the first gap of two or more spaces,
/// as a key can have single spaces in it.
fn description_column(row: &str) -> usize {
    let gap = row.find("  ").expect("a gap after the key");
    gap + row[gap..].len() - row[gap..].trim_start().len()
}

/// What each key does starts in one column, whatever the key's length.
#[test]
fn what_each_key_does_is_aligned() {
    let mut ctx = setup_clone!();
    let mut app = ctx.init_app();

    for opening in ["<alt+/>", "<esc>,<alt+/>"] {
        ctx.update(&mut app, keys(opening));
        let finder = ctx.wait_for_finder(&mut app, |finder| {
            finder.state().name == "Keys" && finder.list.len() > 3
        });
        let columns: std::collections::BTreeSet<usize> = finder
            .list
            .iter()
            .map(|row| description_column(row))
            .collect();
        assert_eq!(columns.len(), 1, "{opening}: {finder:#?}");
    }
}
