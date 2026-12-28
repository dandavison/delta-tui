//! Shell commands the user defines in config and binds to keys.

use super::*;
use std::time::{Duration, Instant};

/// `ctx` with `command` defined as `name`, bound to `key`.
fn with_command(mut ctx: TestContext, name: &str, command: &str, key: char) -> TestContext {
    let config = ctx.config();
    config
        .general
        .commands
        .insert(name.to_owned(), command.to_owned());
    config
        .general
        .diff_renderer
        .feature_keys
        .insert(name.to_owned(), key.into());
    ctx
}

/// `{commit}` is the commit under the cursor.
#[test]
fn a_command_key_runs_the_command_on_the_commit_under_the_cursor() {
    let ctx = setup_clone!();
    commit(&ctx.dir, "a", "");
    let mut ctx = with_command(ctx, "record", "echo {commit} > recorded", 't');
    let mut app = ctx.init_app();

    ctx.update(&mut app, keys("llt"));

    let head = run(&ctx.dir, &["git", "rev-parse", "HEAD"]);
    assert_eq!(
        fs::read_to_string(ctx.dir.join("recorded")).unwrap(),
        head,
        "{}",
        ctx.redact_buffer()
    );
}

/// `{file}` is the file under the cursor, quoted for the shell.
#[test]
fn a_command_key_runs_the_command_on_the_file_under_the_cursor() {
    let ctx = setup_clone!();
    fs::write(ctx.dir.join("a file"), "").unwrap();
    let mut ctx = with_command(ctx, "record", "echo {file} > recorded", 't');
    let mut app = ctx.init_app();

    ctx.update(&mut app, keys("/a file<enter>t"));

    assert_eq!(
        fs::read_to_string(ctx.dir.join("recorded")).unwrap(),
        "a file\n",
        "{}",
        ctx.redact_buffer()
    );
}

/// A placeholder inside the command's own quotes is refused, as the value filled in there could end
/// the quotes and run what follows: here a file name does.
#[cfg(unix)]
#[test]
fn a_command_with_a_placeholder_inside_quotes_is_refused() {
    let ctx = setup_clone!();
    fs::write(ctx.dir.join("x;touch made;y"), "").unwrap();
    let mut ctx = with_command(ctx, "record", "echo '{file}' > recorded", 't');
    let mut app = ctx.init_app();

    ctx.update(&mut app, keys("/touch made<enter>t"));

    let screen = ctx.redact_buffer();
    assert!(!ctx.dir.join("made").exists(), "{screen}");
    assert!(!ctx.dir.join("recorded").exists(), "{screen}");
    assert!(
        screen.contains("record: {file} is inside quotes: put it outside them"),
        "{screen}"
    );
}

/// Braces that are not one of a command's placeholders may be in quotes, as a shell's `${HOME}` or
/// awk's `{ print }` are.
#[test]
fn a_command_may_have_other_braces_inside_quotes() {
    let ctx = setup_clone!();
    fs::write(ctx.dir.join("a file"), "").unwrap();
    let mut ctx = with_command(
        ctx,
        "record",
        "echo \"${NOTHING}\" {file} | awk '{ print $2 }' > recorded",
        't',
    );
    let mut app = ctx.init_app();

    ctx.update(&mut app, keys("/a file<enter>t"));

    assert_eq!(
        fs::read_to_string(ctx.dir.join("recorded")).unwrap(),
        "file\n",
        "{}",
        ctx.redact_buffer()
    );
}

/// A command's key can have modifiers, written as `bind` writes keys, and the
/// help lists it so.
#[test]
fn a_command_key_with_modifiers_runs_the_command() {
    let mut ctx = setup_clone!();
    fs::write(ctx.dir.join("a file"), "").unwrap();
    let configured = crate::config::configured(
        "",
        "[delta]\n\tcommand = record echo {file} > recorded\n\tfeature-key = record ctrl+t\n",
    );
    let config = ctx.config();
    config.general.commands = configured.general.commands;
    config.general.diff_renderer.feature_keys = configured.general.diff_renderer.feature_keys;
    let mut app = ctx.init_app();

    ctx.resize(&mut app, &[super::HELP_FITS]);
    ctx.update(&mut app, keys("?"));
    let buffer = ctx.redact_buffer();
    assert!(
        regex::Regex::new(r"\bctrl\+t +record")
            .unwrap()
            .is_match(&buffer),
        "{buffer}"
    );
    ctx.update(&mut app, keys("<esc>/a file<enter><ctrl+t>"));

    assert_eq!(
        fs::read_to_string(ctx.dir.join("recorded")).unwrap(),
        "a file\n",
        "{}",
        ctx.redact_buffer()
    );
}

/// In the file view, `{file}` is the file open, and a command that rewrites it
/// leaves the view showing what it wrote.
#[test]
fn a_command_key_in_the_file_view_runs_on_the_file_and_shows_what_it_wrote() {
    let ctx = setup_clone!();
    fs::write(ctx.dir.join("notes.md"), "old text\n").unwrap();
    let mut ctx = with_command(ctx, "pull", "echo new text > {file}", 't');
    let mut app = ctx.init_app();
    ctx.update(&mut app, keys(".notes.md<enter>"));
    assert!(
        ctx.redact_buffer().contains("old text"),
        "{}",
        ctx.redact_buffer()
    );

    ctx.update(&mut app, keys("t"));

    assert_eq!(
        fs::read_to_string(ctx.dir.join("notes.md")).unwrap(),
        "new text\n"
    );
    let screen = ctx.redact_buffer();
    assert!(screen.contains("new text"), "{screen}");
    assert!(!screen.contains("old text"), "{screen}");
}

/// `{line}` is the number, in the file, of the line under the cursor.
#[test]
fn a_command_key_runs_the_command_on_the_line_under_the_cursor() {
    let ctx = setup_clone!();
    fs::write(ctx.dir.join("notes.md"), "first\nsecond\nthird\n").unwrap();
    let mut ctx = with_command(ctx, "record", "echo {file}:{line} > recorded", 't');
    let mut app = ctx.init_app();
    ctx.update(&mut app, keys(".notes.md<enter>"));

    ctx.update(&mut app, keys("/second<enter>t"));

    assert_eq!(
        fs::read_to_string(ctx.dir.join("recorded")).unwrap_or_default(),
        "notes.md:2\n",
        "{}",
        ctx.redact_buffer()
    );
}

/// A command asking for what is not under the cursor is not run, and says why.
#[test]
fn a_command_needing_a_commit_is_not_run_off_one() {
    let ctx = setup_clone!();
    let mut ctx = with_command(ctx, "record", "echo {commit} > recorded", 't');
    let mut app = ctx.init_app();

    ctx.update(&mut app, keys("t"));

    assert!(!ctx.dir.join("recorded").exists());
    assert!(
        ctx.redact_buffer().contains("{commit}"),
        "{}",
        ctx.redact_buffer()
    );
}

/// The list of features lists the commands too, where their keys are set.
#[test]
fn the_feature_list_lists_commands() {
    let ctx = setup_clone!();
    let mut ctx = with_command(ctx, "record", "echo {commit} > recorded", 't');
    let mut app = ctx.init_app();

    ctx.update(&mut app, keys("H"));

    assert!(
        ctx.redact_buffer().contains("t record"),
        "{}",
        ctx.redact_buffer()
    );
}

/// A command that fails is shown by its name, then how it exited and what it
/// wrote to stderr: what it runs is in the user's config.
#[test]
fn a_failing_command_shows_its_name_and_stderr() {
    let ctx = setup_clone!();
    commit(&ctx.dir, "a", "");
    let mut ctx = with_command(ctx, "fail", "echo {commit} oops >&2; exit 3", 't');
    let mut app = ctx.init_app();

    ctx.update(&mut app, keys("llt"));

    let head = run(&ctx.dir, &["git", "rev-parse", "HEAD"]);
    let head = head.trim();
    let buffer = ctx.redact_buffer();
    let rows: Vec<&str> = buffer
        .lines()
        .skip_while(|row| !row.starts_with('!'))
        .take(4)
        .map(str::trim_end)
        .map(|row| row.trim_end_matches('|').trim_end())
        .collect();
    assert_eq!(
        rows,
        [
            "! fail".to_owned(),
            "  exit code: 3".to_owned(),
            "  stderr:".to_owned(),
            format!("  {head} oops"),
        ],
        "{buffer}"
    );
}

/// `{command}` is the git command the screen is showing, as `:` shows it.
#[test]
fn a_command_key_runs_the_command_on_the_git_command_shown() {
    let ctx = setup_clone!();
    let mut ctx = with_command(ctx, "record", "echo {command} > recorded", 't');
    let mut app = ctx.init_app();

    ctx.update(&mut app, keys("llt"));

    let recorded = fs::read_to_string(ctx.dir.join("recorded")).unwrap_or_default();
    assert!(recorded.starts_with("git log"), "{recorded:?}");
}

/// A command is given the width and the features gitu draws with, as delta
/// takes them, so that a delta it runs draws as the screen is drawn.
#[test]
fn a_command_gets_the_width_and_features_gitu_draws_with() {
    let ctx = setup_clone!();
    let mut ctx = with_command(
        ctx,
        "record",
        r#"printf '%s %s' "$COLUMNS" "$DELTA_FEATURES" > recorded"#,
        't',
    );
    let mut app = ctx.init_app();

    ctx.update(&mut app, keys("St"));

    let recorded = fs::read_to_string(ctx.dir.join("recorded")).unwrap_or_default();
    assert!(recorded.starts_with("78 "), "{recorded:?}");
    assert!(recorded.contains("side-by-side"), "{recorded:?}");
}

/// A command may write more than a pipe holds. Were its output read only once
/// it exits, it would wait forever for room to write; here the command stops
/// its writer after 5s, and does not record that it finished.
#[test]
fn a_command_writing_much_output_finishes() {
    let ctx = setup_clone!();
    let mut ctx = with_command(
        ctx,
        "write",
        "yes | head -c 1000000 & w=$!; \
         (sleep 5; kill $w) >/dev/null 2>&1 & \
         wait $w && touch finished",
        't',
    );
    let mut app = ctx.init_app();

    ctx.update(&mut app, keys("t"));

    assert!(ctx.dir.join("finished").exists(), "{}", ctx.redact_buffer());
}

/// While a command runs that the TUI waits for, such as `git checkout`, its spinner turns.
#[test]
fn the_spinner_turns_while_the_tui_waits_for_a_command() {
    let mut ctx = setup_clone!();
    ctx.debug = false;
    run(&ctx.dir, &["git", "branch", "other"]);
    let hook = ctx.dir.join(".git/hooks/post-checkout");
    fs::write(&hook, "#!/bin/sh\nsleep 0.5\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let mut app = ctx.init_app_streaming_with_args(Default::default());

    ctx.update(&mut app, keys("bbother<enter>"));

    let crate::term::TermBackend::Test { buffer, .. } = &ctx.term else {
        unreachable!();
    };
    let spinners: std::collections::HashSet<char> = buffer
        .frames
        .iter()
        .flat_map(|frame| frame.lines())
        .filter_map(|line| {
            let row = line.trim();
            let spinner = row.strip_suffix("git checkout other")?.trim_end();
            let mut chars = spinner.chars();
            let spinner = chars.next()?;
            (chars.next().is_none() && spinner != '$').then_some(spinner)
        })
        .collect();
    assert!(
        spinners.len() > 1,
        "the spinner did not turn: {spinners:?}\n{}",
        ctx.redact_buffer()
    );
}

/// While a command runs, the bottom row says so by its name, with a spinner
/// that turns; once it exits, the row is gone.
#[test]
fn a_running_command_is_shown_with_a_spinner_until_it_exits() {
    let ctx = setup_clone!();
    let mut ctx = with_command(
        ctx,
        "wait-for-go-on",
        "while [ ! -e go-on ]; do sleep 0.02; done",
        't',
    );
    ctx.debug = false;
    let mut app = ctx.init_app_streaming_with_args(Default::default());
    let shown = |ctx: &TestContext| ctx.redact_buffer().contains("wait-for-go-on");

    ctx.update(&mut app, keys("t"));
    assert!(shown(&ctx), "{}", ctx.redact_buffer());

    let before = ctx.redact_buffer();
    let started = Instant::now();
    while ctx.redact_buffer() == before {
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "the spinner did not turn:\n{before}"
        );
        std::thread::sleep(Duration::from_millis(50));
        app.update(&mut ctx.term, None).unwrap();
    }

    fs::write(ctx.dir.join("go-on"), "").unwrap();
    let started = Instant::now();
    while shown(&ctx) {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "still shown after the command exited:\n{}",
            ctx.redact_buffer()
        );
        std::thread::sleep(Duration::from_millis(50));
        app.update(&mut ctx.term, None).unwrap();
    }
}

/// `{input}` is what is typed at a prompt the command's key opens, labelled with
/// the command's name, and quoted for the shell.
#[test]
fn a_command_with_input_runs_with_what_is_typed_at_its_prompt() {
    let ctx = setup_clone!();
    let mut ctx = with_command(ctx, "record", "echo {input} > recorded", 't');
    let mut app = ctx.init_app();

    ctx.update(&mut app, keys("t"));
    assert_eq!(ctx.prompt_line(), "record: |");

    // A prompt left open when the keys run out is cancelled, so it is opened again.
    ctx.update(&mut app, keys("tsay \"hi\"; there<enter>"));
    assert_eq!(
        fs::read_to_string(ctx.dir.join("recorded")).unwrap(),
        "say \"hi\"; there\n",
        "{}",
        ctx.redact_buffer()
    );
}

/// `esc` at a command's prompt cancels it, and the command is not run.
#[test]
fn escape_at_a_commands_prompt_does_not_run_it() {
    let ctx = setup_clone!();
    let mut ctx = with_command(ctx, "record", "echo {input} > recorded", 't');
    let mut app = ctx.init_app();

    ctx.update(&mut app, keys("thello<esc>"));

    assert!(!ctx.dir.join("recorded").exists());
}

/// Nothing typed at a command's prompt cancels it, as `esc` does.
#[test]
fn nothing_typed_at_a_commands_prompt_does_not_run_it() {
    let ctx = setup_clone!();
    let mut ctx = with_command(ctx, "record", "echo {input} > recorded", 't');
    let mut app = ctx.init_app();

    ctx.update(&mut app, keys("t<enter>"));

    assert!(!ctx.dir.join("recorded").exists());
}

/// A command asking for what is not under the cursor says so before its prompt
/// opens, not after something has been typed.
#[test]
fn a_command_needing_a_commit_says_so_before_its_prompt_opens() {
    let ctx = setup_clone!();
    let mut ctx = with_command(ctx, "record", "echo {commit} {input} > recorded", 't');
    let mut app = ctx.init_app();

    ctx.update(&mut app, keys("t"));

    assert!(!ctx.prompt_line().starts_with("record:"));
    assert!(
        ctx.redact_buffer().contains("{commit}"),
        "{}",
        ctx.redact_buffer()
    );
}

/// Each command's prompt has a history of its own, which outlives gitu.
#[test]
fn each_commands_prompt_has_its_own_history() {
    let ctx = setup_clone!();
    let ctx = with_command(ctx, "record", "echo {input} > recorded", 't');
    let mut ctx = with_command(ctx, "other", "echo {input} > other", 'w');
    let mut app = ctx.init_app();
    ctx.update(&mut app, keys("tfirst<enter>"));
    drop(app);

    let mut app = ctx.init_app();
    ctx.update(&mut app, keys("t<alt+up>"));
    assert_eq!(ctx.prompt_line(), "record: first|");

    let mut app = ctx.init_app();
    ctx.update(&mut app, keys("w<alt+up>"));
    assert_eq!(ctx.prompt_line(), "other: |");
}

/// On a comment, `{file}` is the file the comment's thread is on.
#[test]
fn a_command_key_on_a_comment_runs_on_its_file() {
    let ctx = setup_clone!();
    fs::write(ctx.dir.join("notes.md"), "some text\n").unwrap();
    commit(&ctx.dir, "notes.md", "some text\n");
    let mut ctx = with_command(ctx, "record", "echo {file} > recorded", 't');
    let mut app = ctx.init_app();
    ctx.update(
        &mut app,
        keys(".notes.md<enter>/some text<enter>ia comment<ctrl+s>"),
    );

    ctx.update(&mut app, keys("/a comment<enter>t"));

    assert_eq!(
        fs::read_to_string(ctx.dir.join("recorded")).unwrap_or_default(),
        "notes.md\n",
        "{}",
        ctx.redact_buffer()
    );
}

/// On a comment, `{line}` is the line its thread is on.
#[test]
fn a_command_key_on_a_comment_runs_on_its_line() {
    let ctx = setup_clone!();
    fs::write(ctx.dir.join("notes.md"), "first\nsecond\nthird\n").unwrap();
    commit(&ctx.dir, "notes.md", "first\nsecond\nthird\n");
    let mut ctx = with_command(ctx, "record", "echo {line} > recorded", 't');
    let mut app = ctx.init_app();
    ctx.update(
        &mut app,
        keys(".notes.md<enter>/second<enter>ia comment<ctrl+s>"),
    );

    ctx.update(&mut app, keys("/a comment<enter>t"));

    assert_eq!(
        fs::read_to_string(ctx.dir.join("recorded")).unwrap_or_default(),
        "2\n",
        "{}",
        ctx.redact_buffer()
    );
}

/// `{commit}` on a file of a commit's diff is that commit, as on its hunks.
#[test]
fn a_command_key_on_a_file_of_a_commit_runs_on_that_commit() {
    let ctx = setup_clone!();
    commit(&ctx.dir, "a", "a\n");
    let mut ctx = with_command(ctx, "record", "echo {commit} > recorded", 't');
    let args = crate::cli::Args {
        command: Some(crate::cli::Commands::Show {
            reference: "HEAD".into(),
        }),
        ..Default::default()
    };
    let mut app = ctx.init_app_with_args(ctx.dir.clone(), args);
    ctx.update(&mut app, keys("k"));
    assert!(
        matches!(
            app.screen().get_selected_item().data,
            crate::item_data::ItemData::Delta { .. }
        ),
        "{}",
        ctx.redact_buffer()
    );

    ctx.update(&mut app, keys("t"));

    let head = run(&ctx.dir, &["git", "rev-parse", "HEAD"]);
    assert_eq!(
        fs::read_to_string(ctx.dir.join("recorded")).unwrap_or_default(),
        head,
        "{}",
        ctx.redact_buffer()
    );
}
