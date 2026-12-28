//! Live pipelines: a finder's line as a source command piped through filters, each a command
//! delta tui has a model of, run again as the line is edited. What the rows are at the end of
//! the pipeline decides the preview and what enter opens.

use super::finder::{init_with_file_command, settle};
use super::finder_search::{cursor_row, has_rg, init_with_source, needles, rows};
use super::*;
use crate::app::App;
use crate::finder::list::Kind;

/// A repository and a terminal wide enough for what the list says of a line that won't run.
macro_rules! setup_wide {
    () => {
        TestContext::setup_clone_sized(function_name!(), (140, 20))
    };
}

/// What the rows listed are.
fn kind(app: &App) -> Option<Kind> {
    app.state.screens.last()?.finder.as_ref()?.list.kind()
}

/// Replace the finder's line with `line`.
fn type_line(ctx: &mut TestContext, app: &mut App, line: &str) {
    ctx.update(app, keys(&format!("<ctrl+a><ctrl+k>{line}")));
}

/// Whether `program` is installed. Without it, a test that needs it checks nothing, unless
/// `GITU_REQUIRE_COMMANDS` is set and the program is rg or fd, as in CI.
fn has(program: &str) -> bool {
    let found = crate::finder::app::installed(program);
    assert!(
        found
            || std::env::var_os("GITU_REQUIRE_COMMANDS").is_none()
            || !["rg", "fd"].contains(&program),
        "{program} is not installed"
    );
    found
}

/// Search, its line replaced by `line`, once it has listed `matched` rows.
fn search_with_line(ctx: &mut TestContext, line: &str, matched: usize) -> App {
    let mut app = init_with_source(ctx, "rg {query}");
    ctx.update(&mut app, keys(","));
    type_line(ctx, &mut app, line);
    ctx.wait_for_finder(&mut app, |finder| finder.matched() == matched);
    app
}

/// A search piped to sort runs as it is typed, and its rows are still search results: drawn
/// by delta, previewed at their line, and opened there by enter.
#[test]
fn a_search_piped_to_sort_lists_search_results_that_go_to_their_lines() {
    if !has_rg() {
        return;
    }
    let mut ctx = setup_clone!();
    needles(&ctx);
    let mut app = search_with_line(&mut ctx, "rg zzneedle | sort -r", 2);

    let finder = ctx.wait_for_finder(&mut app, |finder| {
        finder.preview_text().contains("zzneedle again")
    });
    assert!(finder.state().runs_live, "{finder:#?}");
    assert_eq!(
        rows(finder.items()),
        ["zz-b.txt:1:zzneedle again", "zz-a.txt:2:the zzneedle line"]
    );
    assert_eq!(kind(&app), Some(Kind::Matches));

    ctx.update(&mut app, keys("<down>"));
    let finder = ctx.wait_for_finder(&mut app, |finder| {
        finder
            .preview
            .iter()
            .any(|row| row.starts_with('▌') && row.contains("the zzneedle line"))
    });
    assert!(finder.state().runs_live, "{finder:#?}");

    ctx.update(&mut app, keys("<enter>"));

    assert!(app.state.screens.last().unwrap().finder.is_none());
    assert!(
        cursor_row(&ctx).contains("the zzneedle line"),
        "{}",
        ctx.redact_buffer()
    );
}

/// Paths piped to sort and head are still paths, each opening its file.
#[test]
fn paths_piped_to_sort_and_head_are_paths_that_open() {
    if !has("fd") {
        return;
    }
    let mut ctx = setup_clone!();
    for n in 1..=5 {
        fs::write(
            ctx.dir.join(format!("zz-{n}.txt")),
            format!("{n} contents\n"),
        )
        .unwrap();
    }
    let mut app = init_with_file_command(&mut ctx, "ls zz-1.txt");
    ctx.update(&mut app, keys("."));
    ctx.wait_for_finder(&mut app, |finder| finder.matched() == 1);

    type_line(&mut ctx, &mut app, "fd zz- | sort | head -n 3");

    let finder = ctx.wait_for_finder(&mut app, |finder| {
        finder.items() == ["zz-1.txt", "zz-2.txt", "zz-3.txt"]
    });
    assert!(finder.state().runs_live, "{finder:#?}");
    assert_eq!(kind(&app), Some(Kind::Paths));

    ctx.update(&mut app, keys("<enter>"));

    assert!(app.state.screens.last().unwrap().finder.is_none());
    let screen = ctx.redact_buffer();
    assert!(screen.contains("1 contents"), "{screen}");
}

/// grep after a pipe filters the rows it is given, keeping them what they were; given an
/// option that changes the rows, as `-n` does, it makes them text.
#[test]
fn grep_after_a_pipe_filters_the_rows_it_is_given() {
    let mut ctx = setup_clone!();
    super::finder::two_files(&ctx);
    let mut app = init_with_file_command(&mut ctx, "ls zz-one.txt");
    ctx.update(&mut app, keys("."));
    ctx.wait_for_finder(&mut app, |finder| finder.matched() == 1);

    type_line(&mut ctx, &mut app, "ls zz-one.txt zz-two.txt | grep two");
    let finder = ctx.wait_for_finder(&mut app, |finder| finder.items() == ["zz-two.txt"]);
    assert!(finder.state().runs_live, "{finder:#?}");
    assert_eq!(kind(&app), Some(Kind::Paths));

    type_line(&mut ctx, &mut app, "ls zz-one.txt zz-two.txt | grep -n two");
    let finder = ctx.wait_for_finder(&mut app, |finder| finder.items() == ["2:zz-two.txt"]);
    assert!(finder.state().runs_live, "{finder:#?}");
    assert_eq!(kind(&app), Some(Kind::Text));
}

/// Rows a filter makes, such as cut's, are read as an unknown command's are, by their first
/// rows: paths cut from `rg -l` are still paths, each opening its file.
#[test]
fn paths_piped_to_cut_are_paths_that_open() {
    if !has_rg() {
        return;
    }
    let mut ctx = setup_clone!();
    needles(&ctx);
    let mut app = search_with_line(&mut ctx, "rg -l zzneedle | cut -c1-200 | sort", 2);

    let finder = ctx.finder();
    assert_eq!(finder.items(), ["zz-a.txt", "zz-b.txt"]);
    assert!(finder.state().runs_live, "{finder:#?}");
    assert_eq!(kind(&app), Some(Kind::Paths));

    ctx.update(&mut app, keys("<enter>"));

    assert!(app.state.screens.last().unwrap().finder.is_none());
    let screen = ctx.redact_buffer();
    assert!(screen.contains("the zzneedle line"), "{screen}");
}

/// Search results cut to their text are text.
#[test]
fn search_results_cut_to_their_text_are_text() {
    if !has_rg() {
        return;
    }
    let mut ctx = setup_clone!();
    needles(&ctx);
    let mut app = search_with_line(&mut ctx, "rg -n zzneedle | cut -d: -f3 | sort", 2);

    let finder = ctx.finder();
    assert_eq!(finder.items(), ["the zzneedle line", "zzneedle again"]);
    assert!(finder.state().runs_live, "{finder:#?}");
    assert_eq!(kind(&app), Some(Kind::Text));
    settle(&mut ctx, &mut app);
}

/// What the list and enter say of a command that can't start a pipeline.
const UNKNOWN_PROGRAM: &str = "Won't run: the only recognized executables are rg, grep, git, fd, find and ls. \
     Run it in your shell";

const ARBITRARY: &str =
    "Won't run: piping to an arbitrary command is not supported. Run it in your shell";

/// Pipelines that won't run, and what the list and enter say of each, naming the stage at
/// fault.
const WONT_RUN: [(&str, &str); 7] = [
    (
        "ls zz-one.txt | sort -o zz-out",
        "Won't run: delta tui doesn't know sort's option -o. Run it in your shell",
    ),
    (
        "ls zz-one.txt | sort --compress-program=sh",
        "Won't run: delta tui doesn't know sort's option --compress-program. Run it in your shell",
    ),
    ("ls zz-one.txt | xargs rm", ARBITRARY),
    // ls lists files; it doesn't read what is piped to it.
    ("ls zz-one.txt | ls", ARBITRARY),
    ("ls zz-one.txt | grep one zz-one.txt", ARBITRARY),
    // sort reads what is piped to it, so it can't start a pipeline.
    ("sort zz-one.txt", UNKNOWN_PROGRAM),
    (
        "ls zz-one.txt | head -n",
        "Won't run: head's -n needs a value",
    ),
];

#[test]
fn a_pipeline_with_a_stage_that_wont_run_says_which() {
    let mut ctx = setup_wide!();
    super::finder::two_files(&ctx);
    let mut app = init_with_file_command(&mut ctx, "ls zz-one.txt zz-two.txt");
    ctx.update(&mut app, keys("."));
    ctx.wait_for_finder(&mut app, |finder| finder.matched() == 2);
    for (line, said) in WONT_RUN {
        type_line(&mut ctx, &mut app, line);
        let finder = ctx.wait_for_finder(&mut app, |finder| finder.items() == [said]);
        assert!(!finder.state().runs_live, "{line}");

        ctx.update(&mut app, keys("<enter>"));
        settle(&mut ctx, &mut app);
        assert!(
            ctx.finder().preview_text().contains(said),
            "{line}: {}",
            ctx.redact_buffer()
        );
        assert!(!ctx.dir.join("zz-out").exists(), "{line}");

        type_line(&mut ctx, &mut app, "ls zz-one.txt zz-two.txt");
        ctx.wait_for_finder(&mut app, |finder| {
            finder.items() == ["zz-one.txt", "zz-two.txt"]
        });
    }
}

/// An app's source that is a pipeline has each stage delta tui has a model of checked, with
/// what is typed in place of its query: a stage that won't run stops it running.
#[test]
fn an_apps_source_pipeline_with_a_stage_that_wont_run_never_runs() {
    if !has_rg() {
        return;
    }
    let mut ctx = setup_wide!();
    needles(&ctx);
    let mut app = init_with_source(&mut ctx, "rg {query} | sort -o zz-out");

    ctx.update(&mut app, keys(","));
    settle(&mut ctx, &mut app);

    let screen = ctx.redact_buffer();
    assert!(
        screen.contains("Won't run: delta tui doesn't know sort's option -o"),
        "{screen}"
    );
    assert!(!ctx.dir.join("zz-out").exists());
}

/// An app's source that is a pipeline of commands delta tui has models of is read by their
/// models, as a line typed is: rg's rows stay search results through sort, so rg is given line
/// numbers.
#[test]
fn an_apps_source_pipeline_is_read_by_its_models() {
    if !has_rg() {
        return;
    }
    let mut ctx = setup_clone!();
    needles(&ctx);
    let mut app = init_with_source(&mut ctx, "rg {query} | sort");
    ctx.update(&mut app, keys(",zzneedle"));

    let finder = ctx.wait_for_finder(&mut app, |finder| {
        rows(finder.items()) == ["zz-a.txt:2:the zzneedle line", "zz-b.txt:1:zzneedle again"]
    });
    assert!(finder.state().runs_live, "{finder:#?}");
    assert_eq!(kind(&app), Some(Kind::Matches));
}

/// `ctx` with the models `models`, each `<program> <part> <value>`, added to delta tui's.
fn with_models(ctx: &mut TestContext, models: &[&str]) {
    let config = &mut ctx.config().general.models;
    for model in models {
        let [program, part, value] = model.splitn(3, ' ').collect::<Vec<_>>()[..] else {
            panic!("{model} is not <program> <part> <value>");
        };
        config
            .entry(program.to_owned())
            .or_default()
            .insert(part.to_owned(), value.to_owned());
    }
    assert_eq!(crate::commands::Models::of(config).1, Vec::<String>::new());
}

/// A `model` line in git config, or a model in gitu's config file, has no effect, as a key delta
/// tui doesn't read has none: users can't define models or replace the shipped ones.
#[test]
fn a_model_in_users_config_has_no_effect() {
    let shipped = crate::config::configured("", "").general.models;
    for (toml, gitconfig) in [
        (
            "",
            "[delta]\n\tmodel = rev usage rev\n\tmodel = rev role filter\n\tmodel = rev output any\n",
        ),
        ("", "[delta]\n\tmodel = sort usage sort [-r]\n"),
        ("", "[delta]\n\tmodel = jq usage jq [-r\n"),
        (
            "[general.models.rev]\nusage = \"rev\"\nrole = \"filter\"\noutput = \"any\"\n",
            "",
        ),
        ("[general.models.sort]\nusage = \"sort [-r]\"\n", ""),
    ] {
        let config = crate::config::configured_with(toml, gitconfig, None).unwrap();
        assert_eq!(
            config.binding_errors,
            Vec::<String>::new(),
            "{toml}{gitconfig}"
        );
        assert_eq!(config.general.models, shipped, "{toml}{gitconfig}");
    }
}

/// The files app, listing `zz-one.txt` and `zz-two.txt`.
fn files_app(ctx: &mut TestContext) -> App {
    super::finder::two_files(ctx);
    let mut app = init_with_file_command(ctx, "ls zz-one.txt zz-two.txt");
    ctx.update(&mut app, keys("."));
    ctx.wait_for_finder(&mut app, |finder| finder.matched() == 2);
    app
}

/// The processes of a pipeline no longer wanted, as the line has changed, are all killed,
/// with those they started.
#[cfg(unix)]
#[test]
fn a_superseded_pipelines_processes_are_all_killed() {
    use std::os::unix::fs::PermissionsExt;
    let mut ctx = setup_wide!();
    let bin = ctx.dir.parent().unwrap().join("slow-bin");
    fs::create_dir_all(&bin).unwrap();
    let slow = bin.join("zz-slow");
    fs::write(
        &slow,
        "#!/bin/sh\necho $$ >> \"$(dirname \"$0\")/pids\"\nsleep 60 &\necho $! >> \"$(dirname \"$0\")/pids\"\nwait\n",
    )
    .unwrap();
    fs::set_permissions(&slow, fs::Permissions::from_mode(0o755)).unwrap();
    with_models(
        &mut ctx,
        &[
            "zz-slow usage zz-slow",
            "zz-slow role any",
            "zz-slow output any",
        ],
    );
    let mut app = files_app(&mut ctx);
    let slow = slow.to_str().unwrap();

    type_line(&mut ctx, &mut app, &format!("{slow} | {slow}"));
    let pids = bin.join("pids");
    let started = |count| {
        fs::read_to_string(&pids)
            .unwrap_or_default()
            .lines()
            .count()
            >= count
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !started(4) {
        assert!(
            std::time::Instant::now() < deadline,
            "{}",
            ctx.redact_buffer()
        );
        settle(&mut ctx, &mut app);
    }

    type_line(&mut ctx, &mut app, "ls zz-one.txt");
    ctx.wait_for_finder(&mut app, |finder| finder.items() == ["zz-one.txt"]);

    let alive = || -> Vec<i32> {
        fs::read_to_string(&pids)
            .unwrap()
            .lines()
            .map(|pid| pid.parse().unwrap())
            // SAFETY: kill(2) with signal 0 only asks whether the process exists.
            .filter(|&pid| unsafe { libc::kill(pid, 0) } == 0)
            .collect()
    };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !alive().is_empty() {
        assert!(
            std::time::Instant::now() < deadline,
            "still running: {:?}",
            alive()
        );
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}
