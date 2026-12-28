//! config, the app for finding a setting of delta tui by its name or what it does.

use super::*;
use crate::app::App;

/// The key the tests open config with, which has no key of its own.
const KEY: char = 'W';

fn init_with_config(
    ctx: &mut TestContext,
    options: &'static [(&'static str, &'static str)],
) -> App {
    super::pr::with_options(ctx, options);
    let config = ctx.config();
    config.general.markdown_renderer = super::markdown::fake_markdown_renderer();
    config
        .general
        .diff_renderer
        .feature_keys
        .insert("config".to_owned(), KEY.into());
    ctx.init_app()
}

/// How many settings `--show-config` shows.
fn settings(ctx: &mut TestContext) -> usize {
    let dir = ctx.dir.clone();
    crate::show_config::settings(ctx.config(), &dir)
        .unwrap()
        .len()
}

#[test]
fn config_lists_every_setting() {
    let mut ctx = setup_clone!();
    let count = settings(&mut ctx);
    let mut app = init_with_config(&mut ctx, &[]);

    ctx.update(&mut app, keys(&KEY.to_string()));

    let finder = ctx.wait_for_finder(&mut app, |finder| finder.matched() > 0);
    assert_eq!(finder.matched(), count, "{finder:#?}");
}

/// A setting is found by words of the first sentence of what it does, as settings are often
/// looked for.
#[test]
fn a_setting_is_found_by_what_it_does() {
    let mut ctx = setup_clone!();
    let mut app = init_with_config(&mut ctx, &[]);

    ctx.update(&mut app, keys(&format!("{KEY}besides the one enter")));

    let finder = ctx.wait_for_finder(&mut app, |finder| {
        finder.filter() == "besides the one enter"
    });
    assert!(
        finder.selected().unwrap().starts_with("alt-editor"),
        "{finder:#?}"
    );
}

/// The preview of a setting is what it does, its default and its value.
#[test]
fn a_settings_preview_is_what_it_does_its_default_and_its_value() {
    let mut ctx = setup_clone!();
    let mut app = init_with_config(&mut ctx, &[("age-style", "bold red")]);

    ctx.update(&mut app, keys(&format!("{KEY}age-style")));

    let finder = ctx.wait_for_finder(&mut app, |finder| {
        finder
            .preview_text()
            .contains("How long ago a commit was made")
    });
    let preview = finder.preview_text();
    assert!(preview.contains("age-style"), "{preview}");
    assert!(preview.contains("═════"), "{preview}");
    assert!(preview.contains("default: dim"), "{preview}");
    assert!(preview.contains("value: bold red"), "{preview}");
}
