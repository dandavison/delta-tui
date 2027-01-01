use super::*;
use crate::app::{App, Clipboard};
use crate::cli::Args;

fn with_memory_clipboard(app: &mut App) {
    app.state.clipboard = Some(Clipboard::Memory(String::new()));
}

fn copied(app: &App) -> &str {
    app.state
        .clipboard
        .as_ref()
        .and_then(Clipboard::text)
        .expect("memory clipboard not set")
}

fn open_file(ctx: &mut TestContext, name: &str) -> App {
    ctx.init_app_with_args(
        ctx.dir.clone(),
        Args {
            file: Some(ctx.dir.join(name)),
            ..Default::default()
        },
    )
}

#[test]
fn y_copies_single_line_in_file_view() {
    let mut ctx = setup_clone!();
    commit(
        &ctx.dir,
        "notes.txt",
        "first line\nsecond line\nthird line\n",
    );
    let mut app = open_file(&mut ctx, "notes.txt");
    with_memory_clipboard(&mut app);

    // Cursor starts on the file header; `jj` moves to line 2.
    ctx.update(&mut app, keys("jjy"));

    assert_eq!(copied(&app), "second line");
    assert!(ctx.redact_buffer().contains("Copied line to clipboard"));
}

#[test]
fn y_copies_selected_lines_in_file_view_and_clears_selection() {
    let mut ctx = setup_clone!();
    commit(
        &ctx.dir,
        "notes.txt",
        "line 1\nline 2\nline 3\nline 4\nline 5\n",
    );
    let mut app = open_file(&mut ctx, "notes.txt");
    with_memory_clipboard(&mut app);

    ctx.update(&mut app, keys("jj<shift+down><shift+down>y"));

    assert_eq!(copied(&app), "line 2\nline 3\nline 4");
    assert!(ctx.redact_buffer().contains("Copied 3 lines to clipboard"));
    assert_eq!(app.screen().selected_items().len(), 1);
}

#[test]
fn y_copies_selected_lines_in_diff_view() {
    let mut ctx = setup_clone!();
    commit(&ctx.dir, "firstfile", "alpha\nbeta\ngamma\n");
    fs::write(ctx.dir.join("firstfile"), "alpha\nbeta changed\ngamma\n").unwrap();

    let mut app = ctx.init_app();
    with_memory_clipboard(&mut app);

    // Unfold unstaged file and select the removed and added lines.
    ctx.update(&mut app, keys("jj<tab>jjj<shift+down>y"));

    assert_eq!(copied(&app), "beta\nbeta changed");
    assert!(ctx.redact_buffer().contains("Copied 2 lines to clipboard"));
    assert_eq!(app.screen().selected_items().len(), 1);
}

#[test]
fn y_copies_commit_hash_on_commit() {
    let mut ctx = setup_clone!();
    commit(&ctx.dir, "file.txt", "hello\n");
    let head = run(&ctx.dir, &["git", "rev-parse", "HEAD"])
        .trim()
        .to_owned();

    let mut app = ctx.init_app();
    with_memory_clipboard(&mut app);

    ctx.update(&mut app, keys("lly"));

    assert_eq!(copied(&app), head);
    assert!(
        ctx.redact_buffer()
            .contains("Commit hash copied to clipboard")
    );
}

#[test]
fn y_copies_blame_header_hash_and_blame_line() {
    let mut ctx = setup_clone!();
    commit(&ctx.dir, "file.txt", "one\ntwo\n");
    let head = run(&ctx.dir, &["git", "rev-parse", "HEAD"])
        .trim()
        .to_owned();

    let mut app = open_file(&mut ctx, "file.txt");
    with_memory_clipboard(&mut app);

    // Open blame view: cursor starts on the blame commit header.
    ctx.update(&mut app, keys("By"));
    assert_eq!(copied(&app), head);
    assert!(
        ctx.redact_buffer()
            .contains("Commit hash copied to clipboard")
    );

    // Move down to the next blamed code line and copy its text.
    ctx.update(&mut app, keys("jy"));
    assert_eq!(copied(&app), "two");
    assert!(ctx.redact_buffer().contains("Copied line to clipboard"));
}

#[test]
fn help_shows_copy_label_by_context() {
    let mut ctx = setup_clone!();
    commit(&ctx.dir, "notes.txt", "line 1\nline 2\nline 3\n");
    let mut app = open_file(&mut ctx, "notes.txt");
    ctx.resize(&mut app, &[(120, 40)]);

    // Move from file header onto line 1.
    ctx.update(&mut app, keys("j?"));
    assert!(ctx.redact_buffer().contains("Copy line"));

    ctx.update(&mut app, keys("<esc><shift+down>?"));
    assert!(ctx.redact_buffer().contains("Copy lines"));
}

#[test]
fn copy_hash_binding_alias_still_binds_copy() {
    let mut ctx = setup_clone!();
    commit(&ctx.dir, "notes.txt", "first line\nsecond line\n");
    ctx.config().bindings =
        crate::config::configured("", "[delta]\n\tbind = root.copy-hash alt+y\n").bindings;

    let mut app = open_file(&mut ctx, "notes.txt");
    with_memory_clipboard(&mut app);

    ctx.update(&mut app, keys("jj<alt+y>"));

    assert_eq!(copied(&app), "second line");
}
