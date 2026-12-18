use super::*;

/// `?` in the help opens the list of every binding.
const BINDINGS: &str = "??";

/// The rows of the binding list that mention `name`.
fn rows_of(app: &crate::app::App, name: &str) -> Vec<String> {
    app.screen()
        .row_texts()
        .into_iter()
        .filter(|row| row.split_whitespace().any(|word| word == name))
        .collect()
}

#[test]
fn the_help_offers_the_binding_list() {
    let mut ctx = setup_clone!();
    let mut app = ctx.init_app();
    ctx.resize(&mut app, &[HELP_FITS]);
    ctx.update(&mut app, keys(HELP));
    let buffer = ctx.redact_buffer();
    assert!(
        regex::Regex::new(r"\? +Key bindings")
            .unwrap()
            .is_match(&buffer),
        "{buffer}"
    );
}

#[test]
fn the_binding_list() {
    let mut ctx = setup_clone!();
    let mut app = ctx.init_app();
    ctx.resize(&mut app, &[HELP_FITS]);
    ctx.update(&mut app, keys(BINDINGS));
    insta::assert_snapshot!(ctx.redact_buffer());
}

/// The help's key closes it, as it does a menu.
#[test]
fn h_closes_the_help() {
    let mut ctx = setup_clone!();
    let mut app = ctx.init_app();
    ctx.resize(&mut app, &[HELP_FITS]);
    ctx.update(&mut app, keys("hh"));
    assert!(app.state.pending_menu.is_none());
}

/// A row gives the binding's keys, its name as it is set in git config, and
/// what it does.
#[test]
fn a_row_is_keys_name_and_description() {
    let mut ctx = setup_clone!();
    let mut app = ctx.init_app();
    ctx.update(&mut app, keys(BINDINGS));
    let rows = rows_of(&app, "move-down");
    assert!(
        rows.iter().any(|row| regex::Regex::new(
            r"^ *ctrl\+j ctrl\+down +move-down +Down, stopping only at file headers, hunk headers and commits$"
        )
        .unwrap()
        .is_match(row)),
        "{rows:#?}"
    );
}

/// An operation with no key is listed, so that it can be found to bind.
#[test]
fn an_unbound_operation_is_listed() {
    let mut ctx = setup_clone!();
    let mut app = ctx.init_app();
    ctx.update(&mut app, keys(BINDINGS));
    assert_eq!(rows_of(&app, "search-backward").len(), 1);
}

/// A binding the user set gives the keys it replaced.
#[test]
fn a_binding_set_in_git_config_gives_its_default() {
    let mut ctx = setup_clone!();
    ctx.config().bindings =
        crate::config::configured("", "[delta]\n\tbind = root.move-down ctrl+pagedown\n").bindings;
    let mut app = ctx.init_app();
    ctx.update(&mut app, keys(BINDINGS));
    let rows = rows_of(&app, "move-down");
    assert!(
        rows.iter()
            .any(|row| row.ends_with("(default ctrl+j ctrl+down)")
                && row.trim_start().starts_with("ctrl+pagedown ")),
        "{rows:#?}"
    );
}

#[test]
fn a_binding_set_in_the_config_file_gives_its_default() {
    let mut ctx = setup_clone!();
    ctx.config().bindings =
        crate::config::configured("[bindings]\nroot.move_down = [\"ctrl+pagedown\"]\n", "")
            .bindings;
    let mut app = ctx.init_app();
    ctx.update(&mut app, keys(BINDINGS));
    let rows = rows_of(&app, "move-down");
    assert!(
        rows.iter()
            .any(|row| row.ends_with("(default ctrl+j ctrl+down)")),
        "{rows:#?}"
    );
}

/// As in the root menu, so in the others.
#[test]
fn a_merge_menu_binding_set_in_git_config_gives_its_default() {
    let mut ctx = setup_clone!();
    ctx.config().bindings =
        crate::config::configured("", "[delta]\n\tbind = merge-menu.merge x\n").bindings;
    let mut app = ctx.init_app();
    ctx.update(&mut app, keys(BINDINGS));
    let rows = rows_of(&app, "merge");
    assert!(
        rows.iter().any(|row| row.ends_with("(default m)")),
        "{rows:#?}"
    );
}

/// A default binding gives no default.
#[test]
fn a_default_binding_gives_no_default() {
    let mut ctx = setup_clone!();
    let mut app = ctx.init_app();
    ctx.update(&mut app, keys(BINDINGS));
    let rows = app.screen().row_texts();
    assert!(
        !rows.iter().any(|row| row.contains("(default ")),
        "{rows:#?}"
    );
}

/// The list is searched as any view is.
#[test]
fn the_binding_list_is_searched() {
    let mut ctx = setup_clone!();
    let mut app = ctx.init_app();
    ctx.update(&mut app, keys(BINDINGS));
    ctx.update(&mut app, keys("/search-backward<enter>"));
    let selected = app.screen().get_selected_item();
    let text: String = selected
        .rendered
        .as_ref()
        .unwrap()
        .iter()
        .map(|(text, _)| text.as_str())
        .collect();
    assert!(text.contains("search-backward"), "{text}");
}

/// A user-configured binding on a key that has a default binding overrides the default instead of
/// leaving both bound and breaking the key.
#[test]
fn a_user_binding_comes_before_default_bindings_of_the_same_key() {
    use crate::menu::Menu;
    use crate::ops::Op;
    use crossterm::event::{KeyCode, KeyModifiers};

    let config = crate::config::configured("", "[delta]\n\tbind = root.search-backward -\n");
    let minus = [(KeyModifiers::NONE, KeyCode::Char('-'))];
    let matched: Vec<Op> = config
        .bindings
        .match_bindings(&Menu::Root, &minus)
        .map(|b| b.op.clone())
        .collect();
    assert_eq!(
        matched,
        vec![
            Op::SearchBackward,
            Op::ImageSmaller,
            Op::NarrowerDiffContext
        ]
    );

    // The default op keeps `-` in the binding list.
    let mut ctx = setup_clone!();
    ctx.config().bindings = config.bindings;
    let mut app = ctx.init_app();
    ctx.update(&mut app, keys(BINDINGS));
    let rows = rows_of(&app, "narrower-diff-context");
    assert_eq!(rows.len(), 1, "{rows:#?}");
    assert!(
        rows[0].trim_start().starts_with("- "),
        "the default should still show `-`: {rows:#?}"
    );
}

/// `? k` and a key says which actions the key is bound to, in the order they are tried, and which
/// would run here.
#[test]
fn describe_key_says_what_a_key_does_here() {
    let mut ctx = setup_clone!();
    let mut app = ctx.init_app();
    ctx.update(&mut app, keys("?k-"));
    let screen = ctx.redact_buffer();
    assert!(
        screen.contains("-: image-smaller, narrower-diff-context*"),
        "{screen}"
    );
    // The key described is not run.
    assert_eq!(app.state.context, None);
}

/// A key bound to two ops runs the first that has an action: `-` bound to stage and to unstage
/// stages an unstaged file, and unstages a staged one.
#[test]
fn a_key_bound_to_two_ops_runs_the_first_that_applies() {
    let mut ctx = setup_clone!();
    ctx.config().bindings = crate::config::configured(
        "",
        "[delta]\n\tbind = root.stage -\n\tbind = root.unstage -\n",
    )
    .bindings;
    commit(&ctx.dir, "file.txt", "before\n");
    fs::write(ctx.dir.join("file.txt"), "after\n").unwrap();

    let mut app = ctx.init_app();
    ctx.update(&mut app, keys("/file.txt<enter>-"));
    let staged = run(&ctx.dir, &["git", "diff", "--cached", "--name-only"]);
    assert_eq!(staged.trim(), "file.txt");

    ctx.update(&mut app, keys("gg/file.txt<enter>-"));
    let staged = run(&ctx.dir, &["git", "diff", "--cached", "--name-only"]);
    assert_eq!(staged.trim(), "");
}

/// Binding two different actions to keys of which one starts with the other in user config records
/// a binding error without preventing startup.
#[test]
fn conflicting_user_bindings_are_an_error() {
    let config = crate::config::configured_with(
        "",
        "[delta]\n\tbind = root.stage x\n\tbind = root.unstage x+y\n",
        None,
    )
    .expect("conflicting user bindings should not prevent startup");
    let message = config.binding_errors.join("\n");
    assert_eq!(
        message,
        "- bind = root.stage x conflicts with bind = root.unstage x+y"
    );
}

/// A binding in a menu that does not exist is a binding error, which does not prevent startup.
#[test]
fn a_binding_in_an_unknown_menu_is_a_binding_error() {
    let config = crate::config::configured_with("", "[delta]\n\tbind = nope-menu.quit q\n", None)
        .expect("a binding in an unknown menu should not prevent startup");
    assert_eq!(
        config.binding_errors.len(),
        1,
        "{:?}",
        config.binding_errors
    );
    let error = &config.binding_errors[0];
    assert!(
        error.starts_with(
            "- bind = nope-menu.quit q (no menu nope-menu; menus are root, branch-menu, "
        ) && error.contains(" comment-editor"),
        "{error}"
    );
}

/// A binding of an action that does not exist is a binding error.
#[test]
fn a_binding_of_an_unknown_action_is_a_binding_error() {
    let config = crate::config::configured_with("", "[delta]\n\tbind = root.nope q\n", None)
        .expect("a binding of an unknown action should not prevent startup");
    assert_eq!(
        config.binding_errors,
        vec!["- bind = root.nope q (no action nope in root)"]
    );
}

/// `root.toggle-stage` bound to `-` stages an unstaged file and unstages a staged one.
#[test]
fn toggle_stage_stages_unstaged_and_unstages_staged() {
    let mut ctx = setup_clone!();
    ctx.config().bindings =
        crate::config::configured("", "[delta]\n\tbind = root.toggle-stage -\n").bindings;
    commit(&ctx.dir, "file.txt", "before\n");
    fs::write(ctx.dir.join("file.txt"), "after\n").unwrap();

    let mut app = ctx.init_app();
    // Move to the unstaged file and press `-` to stage it.
    ctx.update(&mut app, keys("/file.txt<enter>-"));
    let staged = run(&ctx.dir, &["git", "diff", "--cached", "--name-only"]);
    assert_eq!(staged.trim(), "file.txt");

    // Press `-` on the now-staged file to unstage it again.
    ctx.update(&mut app, keys("gg/file.txt<enter>-"));
    let staged = run(&ctx.dir, &["git", "diff", "--cached", "--name-only"]);
    assert_eq!(staged.trim(), "");
}

/// A user-configured feature-key steals a conflicting default top-level binding without error.
#[test]
fn feature_key_steals_conflicting_default_binding() {
    let config =
        crate::config::configured_with("", "[delta]\n\tfeature-key = comments-compact W\n", None)
            .expect("feature-key on a default top-level key should succeed");
    assert_eq!(
        config
            .general
            .diff_renderer
            .feature_keys
            .get("comments-compact"),
        Some(&'W'.into())
    );
    assert!(
        !config.bindings.binds_at_top_level('W'),
        "default top-level W binding should be displaced by feature-key"
    );
}

/// Conflicting or invalid key bindings do not prevent delta tui from starting; the error is shown
/// inside the TUI instead.
#[test]
fn bad_bindings_do_not_prevent_startup_and_show_error_in_tui() {
    let config = crate::config::configured_with(
        "",
        "[delta]\n\tbind = root.stage x\n\tbind = root.unstage x+y\n",
        None,
    )
    .expect("conflicting user bindings should not prevent startup");
    let mut ctx = setup_clone!();
    *ctx.config() = config;
    let mut app = ctx.init_app();
    ctx.update(&mut app, vec![]);
    let screen = ctx.redact_buffer();
    assert!(
        screen.contains("stage") && screen.contains("unstage"),
        "expected binding conflict error on screen:\n{screen}"
    );
}
