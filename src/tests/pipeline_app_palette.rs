//! command-palette: every key of the screen or pipeline app it is opened from, with what it does;
//! choosing one does it there.

use super::*;

/// The palette lists the screen's keys with what each does, a menu's after the key opening it.
#[test]
fn alt_slash_lists_every_key_with_what_it_does() {
    let mut ctx = setup_clone!();
    let mut app = ctx.init_app();

    ctx.update(&mut app, keys("<alt+/>branch"));

    let pipeline_app =
        ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.filter() == "branch");
    assert!(
        pipeline_app
            .items()
            .iter()
            .any(|item| item.starts_with("b b ") && item.contains("Check out a branch")),
        "{pipeline_app:#?}"
    );
}

/// Choosing a key does what the key does on the screen the palette was opened from.
#[test]
fn choosing_a_key_does_what_it_does() {
    let mut ctx = setup_clone!();
    let mut app = ctx.init_app();

    ctx.update(&mut app, keys("<alt+/>check out a branch<enter>"));

    let pipeline_app = ctx.wait_for_pipeline_app(&mut app, |pipeline_app| {
        pipeline_app.state().name == "Checkout"
    });
    assert_eq!(app.state.screens.len(), 2, "{pipeline_app:#?}");
}

/// Opened from a pipeline app, the palette lists the pipeline app's own keys.
#[test]
fn opened_from_search_it_lists_searchs_keys() {
    let mut ctx = setup_clone!();
    let mut app = ctx.init_app();

    ctx.update(&mut app, keys(",<alt+/>"));

    for key in ["enter", "ctrl+r", "tab", "shift+tab", "pageup", "pagedown"] {
        ctx.update(&mut app, keys(&format!("<ctrl+u>{key}")));
        let pipeline_app =
            ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.filter() == key);
        assert!(
            pipeline_app
                .items()
                .iter()
                .any(|item| item.starts_with(&format!("{key}  "))),
            "{key}: {pipeline_app:#?}"
        );
    }
}

/// Choosing a pipeline app's key does it in the pipeline app.
#[test]
fn choosing_a_pipeline_apps_key_does_it_in_the_pipeline_app() {
    let mut ctx = setup_clone!();
    let mut app = ctx.init_app();
    ctx.update(&mut app, keys(","));

    ctx.update(&mut app, keys("<alt+/>tab<enter>"));

    let pipeline_app = ctx.pipeline_app();
    let state = pipeline_app.state();
    assert_eq!(state.name, "search", "{pipeline_app:#?}");
    assert_eq!(
        state.position,
        state.line.chars().count(),
        "{pipeline_app:#?}"
    );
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
    let pipeline_app =
        ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.filter() == "record");
    assert!(
        pipeline_app
            .items()
            .iter()
            .any(|item| item.starts_with("t  ") && item.contains("Run the command record")),
        "{pipeline_app:#?}"
    );

    ctx.update(&mut app, keys("<ctrl+u>prs"));
    let pipeline_app =
        ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.filter() == "prs");
    assert!(
        pipeline_app
            .items()
            .iter()
            .any(|item| item.starts_with("J  ") && item.contains("Open the pipeline app prs")),
        "{pipeline_app:#?}"
    );
}

/// The palette's key is the `command-palette` binding, on screens and in pipeline apps, so that a
/// user whose terminal does not send alt+/ can choose another.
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
    let pipeline_app =
        ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.filter() == "branch");
    assert_eq!(pipeline_app.state().name, "Keys", "{pipeline_app:#?}");

    ctx.update(&mut app, keys("<esc>,<f1>ctrl+s"));
    let pipeline_app =
        ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.filter() == "ctrl+s");
    assert_eq!(pipeline_app.state().name, "Keys", "{pipeline_app:#?}");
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
        let pipeline_app = ctx.wait_for_pipeline_app(&mut app, |pipeline_app| {
            pipeline_app.state().name == "Keys" && pipeline_app.list.len() > 3
        });
        let columns: std::collections::BTreeSet<usize> = pipeline_app
            .list
            .iter()
            .map(|row| description_column(row))
            .collect();
        assert_eq!(columns.len(), 1, "{opening}: {pipeline_app:#?}");
    }
}

/// alt+? opens the palette as alt+/ does, on a screen and in a pipeline app.
#[test]
fn alt_question_mark_opens_the_palette_too() {
    for opening in ["<alt+?>", ",<alt+?>"] {
        let mut ctx = setup_clone!();
        let mut app = ctx.init_app();
        let screens = app.state.screens.len() + opening.matches(',').count();

        ctx.update(&mut app, keys(opening));

        assert_eq!(app.state.screens.len(), screens + 1, "{opening}");
        assert_eq!(ctx.pipeline_app().state().name, "Keys", "{opening}");
    }
}
