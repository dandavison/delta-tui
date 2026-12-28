//! What a finder starts (its line's pipeline, its app's source and its previews) is killed when
//! the finder closes and when delta tui quits.

#![cfg(unix)]

use super::finder::{settle, two_files};
use super::helpers::held::Held;
use super::*;
use crate::app::App;
use std::os::unix::fs::PermissionsExt;
use std::time::{Duration, Instant};

/// How long a held run waits to be released: far longer than a test waits for it to end, so
/// that a run left running is seen running.
const HELD_FOR: Duration = Duration::from_secs(60);

/// A [`Held`] command, and `zz-held`, a program that is that command running `cat`, with a model
/// in `ctx`'s config, so that a live pipeline may run it.
fn held_program(ctx: &mut TestContext) -> (Held, String) {
    let dir = ctx.dir.parent().unwrap().join("held-program");
    let held = Held::giving_up_after(&dir, HELD_FOR);
    let program = dir.join("zz-held");
    fs::write(
        &program,
        format!(
            "#!/bin/sh\nexec {}\n",
            shell_words::join(held.command(&["cat"]))
        ),
    )
    .unwrap();
    fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).unwrap();
    let models = &mut ctx.config().general.models;
    let parts = models.entry("zz-held".to_owned()).or_default();
    for (part, value) in [("usage", "zz-held"), ("role", "any"), ("output", "any")] {
        parts.insert(part.to_owned(), value.to_owned());
    }
    (held, program.to_str().unwrap().to_owned())
}

/// A [`Held`] command, for an app's source or preview.
fn held_command(ctx: &TestContext, name: &str) -> (Held, String) {
    let held = Held::giving_up_after(&ctx.dir.parent().unwrap().join(name), HELD_FOR);
    let command = shell_words::join(held.command(&["cat"]));
    (held, command)
}

/// Set the files app's `part` to `value`.
fn set_files(ctx: &mut TestContext, part: &str, value: &str) {
    ctx.config()
        .general
        .apps
        .get_mut("files")
        .unwrap()
        .insert(part.to_owned(), value.to_owned());
}

/// The app with the files app open over the status screen.
fn files_over_status(ctx: &mut TestContext) -> App {
    let mut app = ctx.init_app();
    ctx.update(&mut app, keys("."));
    app
}

/// delta tui started as `delta tui --app files`, which quits when the finder closes.
fn files_alone(ctx: &mut TestContext) -> App {
    let dir = ctx.dir.clone();
    let args = crate::cli::try_parse_with(
        <crate::cli::Args as clap::CommandFactory>::command(),
        ["gitu", "--app", "files"],
    )
    .unwrap();
    let args = crate::cli::Args {
        dir: Some(dir.clone()),
        ..args
    };
    ctx.init_app_with_args(dir, args)
}

/// Replace the finder's line with `line`.
fn type_line(ctx: &mut TestContext, app: &mut App, line: &str) {
    ctx.update(app, keys(&format!("<ctrl+a><ctrl+k>{line}")));
}

/// Update until `held` has started `runs` runs.
fn wait_for_runs(ctx: &mut TestContext, app: &mut App, held: &Held, runs: usize) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while held.runs().len() < runs {
        assert!(
            Instant::now() < deadline,
            "{} runs:\n{}",
            held.runs().len(),
            ctx.redact_buffer()
        );
        settle(ctx, app);
    }
}

/// Whether the finder is the screen on top.
fn finder_open(app: &App) -> bool {
    app.state
        .screens
        .last()
        .is_some_and(|screen| screen.finder.is_some())
}

/// Close the finder with esc, which quits delta tui when the finder is all there is, and, if it
/// quit, end delta tui as `run` does once its loop ends.
fn close(ctx: &mut TestContext, mut app: App) {
    let alone = app.state.screens.len() == 1;
    ctx.update(&mut app, keys("<esc>"));
    if alone {
        assert!(app.state.quit);
        drop(app);
    } else {
        assert!(!finder_open(&app), "{}", ctx.redact_buffer());
    }
}

/// Wait, a while at most, until no process of `held`'s runs is running.
fn assert_all_end(held: &Held) {
    let pids: Vec<i32> = held.runs().iter().map(|run| run.pid as i32).collect();
    assert!(!pids.is_empty());
    // SAFETY: kill(2) with signal 0 only asks whether the process exists.
    let alive = || -> Vec<i32> {
        pids.iter()
            .copied()
            .filter(|&pid| unsafe { libc::kill(pid, 0) } == 0)
            .collect()
    };
    let deadline = Instant::now() + Duration::from_secs(5);
    while !alive().is_empty() {
        assert!(Instant::now() < deadline, "still running: {:?}", alive());
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Closing a finder kills its line's pipeline, every command of it, while it is running.
#[test]
fn closing_a_finder_kills_its_lines_pipeline() {
    let mut ctx = setup_clone!();
    let (held, program) = held_program(&mut ctx);
    let mut app = files_over_status(&mut ctx);
    type_line(&mut ctx, &mut app, &format!("{program} | {program}"));
    wait_for_runs(&mut ctx, &mut app, &held, 2);

    close(&mut ctx, app);
    assert_all_end(&held);
}

/// Quitting delta tui kills a finder's line's pipeline while it is running.
#[test]
fn quitting_kills_a_finders_pipeline() {
    let mut ctx = setup_clone!();
    let (held, program) = held_program(&mut ctx);
    let mut app = files_alone(&mut ctx);
    type_line(&mut ctx, &mut app, &format!("{program} | {program}"));
    wait_for_runs(&mut ctx, &mut app, &held, 2);

    close(&mut ctx, app);
    assert_all_end(&held);
}

/// Closing a finder kills its app's source, a shell command, while it is running.
#[test]
fn closing_a_finder_kills_its_apps_source() {
    let mut ctx = setup_clone!();
    let (held, source) = held_command(&ctx, "held-source");
    set_files(&mut ctx, "source", &source);
    let mut app = files_over_status(&mut ctx);
    wait_for_runs(&mut ctx, &mut app, &held, 1);

    close(&mut ctx, app);
    assert_all_end(&held);
}

/// Quitting delta tui kills a finder's app's source while it is running.
#[test]
fn quitting_kills_a_finders_apps_source() {
    let mut ctx = setup_clone!();
    let (held, source) = held_command(&ctx, "held-source");
    set_files(&mut ctx, "source", &source);
    let mut app = files_alone(&mut ctx);
    wait_for_runs(&mut ctx, &mut app, &held, 1);

    close(&mut ctx, app);
    assert_all_end(&held);
}

/// Closing a finder kills the command making its preview.
#[test]
fn closing_a_finder_kills_its_preview_command() {
    let mut ctx = setup_clone!();
    two_files(&ctx);
    let (held, preview) = held_command(&ctx, "held-preview");
    set_files(&mut ctx, "source", "ls zz-one.txt zz-two.txt");
    set_files(&mut ctx, "preview", &format!("rows {preview}"));
    let mut app = files_over_status(&mut ctx);
    wait_for_runs(&mut ctx, &mut app, &held, 1);

    close(&mut ctx, app);
    assert_all_end(&held);
}

/// Quitting delta tui kills the command making a finder's preview.
#[test]
fn quitting_kills_a_finders_preview_command() {
    let mut ctx = setup_clone!();
    two_files(&ctx);
    let (held, preview) = held_command(&ctx, "held-preview");
    set_files(&mut ctx, "source", "ls zz-one.txt zz-two.txt");
    set_files(&mut ctx, "preview", &format!("rows {preview}"));
    let mut app = files_alone(&mut ctx);
    wait_for_runs(&mut ctx, &mut app, &held, 1);

    close(&mut ctx, app);
    assert_all_end(&held);
}

/// Closing a finder kills the renderer making its preview of a file.
#[test]
fn closing_a_finder_kills_its_file_previews_renderer() {
    let mut ctx = setup_clone!();
    two_files(&ctx);
    let (held, _) = held_command(&ctx, "held-cat");
    ctx.config().general.diff_renderer.cat_command = held.command(&["cat"]);
    set_files(&mut ctx, "source", "ls zz-one.txt zz-two.txt");
    let mut app = files_over_status(&mut ctx);
    wait_for_runs(&mut ctx, &mut app, &held, 1);

    close(&mut ctx, app);
    assert_all_end(&held);
}

/// Quitting delta tui with a finder under the file view it opened kills what the finder runs
/// again on coming back to it.
#[test]
fn quitting_from_a_finders_file_view_kills_what_it_runs() {
    let mut ctx = setup_clone!();
    two_files(&ctx);
    let (held, source) = held_command(&ctx, "held-source");
    held.print_first("zz-one.txt\n");
    set_files(&mut ctx, "source", &source);
    let mut app = files_alone(&mut ctx);
    wait_for_runs(&mut ctx, &mut app, &held, 1);
    held.release();
    ctx.wait_for_finder(&mut app, |finder| finder.matched() == 1);
    let deadline = Instant::now() + Duration::from_secs(10);
    while !held.runs()[0].finished {
        assert!(Instant::now() < deadline, "{}", ctx.redact_buffer());
        settle(&mut ctx, &mut app);
    }
    held.hold();
    ctx.update(&mut app, keys("<enter>"));
    assert!(!finder_open(&app), "{}", ctx.redact_buffer());
    // Coming back runs the source again.
    ctx.update(&mut app, keys("q"));
    wait_for_runs(&mut ctx, &mut app, &held, 2);

    close(&mut ctx, app);
    assert_all_end(&held);
}
