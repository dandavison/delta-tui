//! Going to a thread, from the thread view, that is not on the screen the view was opened from: to
//! its file, or, once there is nowhere it is, to a screen of the thread alone.

use super::local_pr::{init_app, setup};
use super::*;

/// The rows the cursor is on.
fn cursor_rows(ctx: &TestContext) -> String {
    let screen = ctx.redact_buffer();
    screen
        .lines()
        .filter(|line| line.starts_with('▌'))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The file view of `other.md`, with a comment, `why hello`, on a line of `notes.md`.
fn with_thread_on_another_file(ctx: &mut TestContext) -> crate::app::App {
    setup(ctx);
    commit(&ctx.dir, "notes.md", "# Notes\nhello world\nthe end\n");
    commit(&ctx.dir, "other.md", "something else\n");
    let mut app = init_app(ctx);
    ctx.update(
        &mut app,
        keys(".notes<enter>/hello<enter>iwhy hello<ctrl+s>"),
    );
    let mut app = init_app(ctx);
    ctx.update(&mut app, keys(".other<enter>"));
    let screen = ctx.redact_buffer();
    assert!(screen.contains("something else"), "{screen}");
    app
}

/// A thread on another file is gone to in that file.
#[test]
fn a_thread_on_another_file_is_shown_in_it() {
    let mut ctx = setup_clone!();
    let mut app = with_thread_on_another_file(&mut ctx);

    ctx.update(&mut app, keys("Rthello<enter>"));

    let screen = ctx.redact_buffer();
    assert!(screen.contains("the end"), "{screen}");
    assert!(cursor_rows(&ctx).contains("why hello"), "{screen}");

    // Back to where it was gone to from.
    ctx.update(&mut app, keys("<left>"));
    let screen = ctx.redact_buffer();
    assert!(screen.contains("something else"), "{screen}");
}

/// A thread whose file is gone is shown alone, under where it was and the lines it was written on.
#[test]
fn a_thread_whose_file_is_gone_is_shown_alone() {
    let mut ctx = setup_clone!();
    let mut app = with_thread_on_another_file(&mut ctx);
    fs::remove_file(ctx.dir.join("notes.md")).unwrap();

    ctx.update(&mut app, keys("Rthello<enter>"));

    let screen = ctx.redact_buffer();
    assert!(!screen.contains("Couldn't"), "{screen}");
    assert!(screen.contains("notes.md (outdated"), "{screen}");
    for line in ["# Notes", "hello world", "the end"] {
        assert!(screen.contains(line), "{line}: {screen}");
    }
    assert!(cursor_rows(&ctx).contains("why hello"), "{screen}");
    assert!(!screen.contains("something else"), "{screen}");

    ctx.update(&mut app, keys("<left>"));
    let screen = ctx.redact_buffer();
    assert!(screen.contains("something else"), "{screen}");
}

/// The conversation goes on in a thread shown alone: a reply can be written, and sent to an agent,
/// whose answer shows.
#[test]
fn a_thread_shown_alone_can_be_replied_to() {
    let mut ctx = setup_clone!();
    let mut app = with_thread_on_another_file(&mut ctx);
    fs::remove_file(ctx.dir.join("notes.md")).unwrap();
    ctx.update(&mut app, keys("Rthello<enter>"));

    ctx.update(&mut app, keys("ihalf written"));
    let screen = ctx.redact_buffer();
    assert!(screen.contains("half written"), "{screen}");
    ctx.update(&mut app, keys("<space>reply<ctrl+s>"));
    let screen = ctx.redact_buffer();
    assert!(screen.contains("half written reply"), "{screen}");
    assert!(screen.contains("why hello"), "{screen}");

    drop(app);
    ctx.config().general.send_message_command = Some("cat >/dev/null; echo an answer".to_owned());
    let mut app = init_app(&mut ctx);
    ctx.update(&mut app, keys(".other<enter>"));
    ctx.update(&mut app, keys("Rthello<enter>@and now?<enter>"));
    let screen = ctx.redact_buffer();
    assert!(screen.contains("an answer"), "{screen}");
}

/// Deleting the last comment of a thread shown alone leaves a row saying it is gone.
#[test]
fn deleting_a_thread_shown_alone_says_so() {
    let mut ctx = setup_clone!();
    let mut app = with_thread_on_another_file(&mut ctx);
    fs::remove_file(ctx.dir.join("notes.md")).unwrap();
    ctx.update(&mut app, keys("Rthello<enter>"));

    ctx.update(&mut app, keys("Ky"));

    let screen = ctx.redact_buffer();
    assert!(!screen.contains("why hello"), "{screen}");
    assert!(screen.contains("This thread was deleted"), "{screen}");
}

/// A thread of a review on a file its diff no longer has is shown alone too.
#[test]
fn a_thread_on_a_file_no_longer_in_the_diff_is_shown_alone() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    let mut app = init_app(&mut ctx);
    ctx.update(
        &mut app,
        keys("RR/added.txt<enter><down><down>iwhy add it<ctrl+s>"),
    );
    let screen = ctx.redact_buffer();
    assert!(screen.contains("why add it"), "{screen}");
    run(&ctx.dir, &["git", "rm", "added.txt"]);
    run(&ctx.dir, &["git", "commit", "-m", "remove it"]);
    let mut app = init_app(&mut ctx);
    ctx.update(&mut app, keys("RR"));

    ctx.update(&mut app, keys("Rtadd<enter>"));

    let screen = ctx.redact_buffer();
    assert!(!screen.contains("Couldn't"), "{screen}");
    assert!(screen.contains("added.txt (outdated"), "{screen}");
    assert!(cursor_rows(&ctx).contains("why add it"), "{screen}");
}
