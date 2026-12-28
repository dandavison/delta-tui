//! A finder's line: a command and `| delta filter <terms>`, its filter, edited as plain text. A
//! line whose command is the app's own, or one delta tui has checked only reads, runs again as it
//! is edited (live); any other command never runs. Typing never makes a line live: only enter, or
//! an app's own command, does.

use super::finder::{init_with_fake_cat, init_with_file_command, settle, two_files};
use super::helpers::finder::{FinderFrame, FinderState};
use super::*;
use crate::app::App;

fn state(ctx: &TestContext) -> FinderState {
    ctx.finder().state().clone()
}

/// Open files over `source`, its starting query `query` if given, and wait for `matched` items.
fn open(ctx: &mut TestContext, source: &str, query: Option<&str>, matched: usize) -> App {
    if let Some(query) = query {
        ctx.config()
            .general
            .apps
            .get_mut("files")
            .unwrap()
            .insert("query".to_owned(), query.to_owned());
    }
    let mut app = init_with_file_command(ctx, source);
    ctx.update(&mut app, keys("."));
    ctx.wait_for_finder(&mut app, |finder| finder.matched() == matched);
    app
}

fn wait_for_items(ctx: &mut TestContext, app: &mut App, items: &[&str]) -> FinderFrame {
    ctx.wait_for_finder(app, |finder| finder.items() == items)
}

/// An app's line is its command and an empty filter, live from the start, as the app's own
/// command is one its user chose; the screen shows it.
#[test]
fn an_apps_line_is_its_command_and_the_filter_and_is_live() {
    let mut ctx = setup_clone!();
    two_files(&ctx);
    let _app = open(&mut ctx, "ls zz-one.txt zz-two.txt", None, 2);
    let state = state(&ctx);
    assert_eq!(state.line, "ls zz-one.txt zz-two.txt | delta filter ");
    assert!(state.live && state.runs_live, "{state:#?}");
    assert!(
        ctx.finder()
            .input
            .contains("ls zz-one.txt zz-two.txt | delta filter █"),
        "{}",
        ctx.redact_buffer()
    );
}

/// A line that runs nothing, such as an empty one, is boxed as one that won't run: nothing runs
/// as it is edited until it has a command.
#[test]
fn an_empty_line_is_boxed_as_one_that_wont_run() {
    let mut ctx = setup_clone!();
    two_files(&ctx);
    let mut app = open(&mut ctx, "ls zz-one.txt zz-two.txt", None, 2);

    ctx.update(&mut app, keys("<ctrl+a><ctrl+k>"));
    settle(&mut ctx, &mut app);

    let state = state(&ctx);
    assert!(state.live && !state.runs_live, "{state:#?}");
    let screen = ctx.redact_buffer();
    assert!(screen.contains('╭') && !screen.contains('┏'), "{screen}");
}

/// A line that runs as it is edited is boxed in heavy lines, and one that won't run in light ones,
/// so that the two differ whatever the colours.
#[test]
fn a_line_that_runs_live_is_boxed_in_heavy_lines_and_one_that_wont_in_light_ones() {
    let mut ctx = setup_clone!();
    two_files(&ctx);
    let mut app = open(&mut ctx, "ls zz-one.txt zz-two.txt", None, 2);
    let screen = ctx.redact_buffer();
    assert!(
        screen.contains('┏') && screen.contains("┃ ls zz-one.txt") && screen.contains('┗'),
        "{screen}"
    );
    assert!(!screen.contains('╭'), "{screen}");

    ctx.update(&mut app, keys("<ctrl+a><ctrl+k>touch zz-made"));
    settle(&mut ctx, &mut app);
    let screen = ctx.redact_buffer();
    assert!(
        screen.contains('╭') && screen.contains("│ touch zz-made") && screen.contains('╰'),
        "{screen}"
    );
    assert!(!screen.contains('┏'), "{screen}");
}

/// The text cursor starts in the filter's quotes, so that typing filters.
#[test]
fn typing_at_first_filters() {
    let mut ctx = setup_clone!();
    two_files(&ctx);
    let mut app = open(&mut ctx, "ls zz-one.txt zz-two.txt", None, 2);
    ctx.update(&mut app, keys("two"));
    let finder = ctx.wait_for_finder(&mut app, |finder| finder.matched() == 1);
    assert_eq!(
        finder.state().line,
        "ls zz-one.txt zz-two.txt | delta filter two"
    );
    assert_eq!(finder.items(), ["zz-two.txt"]);
}

/// `finder-exact` starts the filter with `-e`, short for `--exact`.
#[test]
fn finder_exact_starts_the_filter_exact() {
    let mut ctx = setup_clone!();
    two_files(&ctx);
    ctx.config().general.finder_exact = true;
    let _app = open(&mut ctx, "ls zz-one.txt zz-two.txt", None, 2);
    assert_eq!(
        state(&ctx).line,
        "ls zz-one.txt zz-two.txt | delta filter -e "
    );
}

/// The line is plain text: any of it can be edited, with readline's keys, and an edit leaving a
/// command that only reads runs it, without enter.
#[test]
fn an_edit_leaving_a_command_that_only_reads_runs_it_without_enter() {
    let mut ctx = setup_clone!();
    two_files(&ctx);
    let mut app = open(&mut ctx, "ls zz-one.txt zz-two.txt", None, 2);
    ctx.update(&mut app, keys("<ctrl+a><ctrl+k>ls zz-one.txt"));
    let finder = wait_for_items(&mut ctx, &mut app, &["zz-one.txt"]);
    assert_eq!(finder.state().line, "ls zz-one.txt");
    assert!(finder.state().runs_live);
}

/// A repository and a terminal wide enough for what the list says of a line that won't run.
macro_rules! setup_wide {
    () => {
        TestContext::setup_clone_sized(function_name!(), (140, 20))
    };
}

/// What the list and enter say of a command delta tui has no model of.
const UNKNOWN_PROGRAM: &str = "Won't run: the only recognized executables are rg, grep, git, fd, find and ls. \
     Run it in your shell";

/// A command that may do more than read never runs: not as it is typed, the box dimming, and not
/// on enter, which says why, as the list does in place of its rows.
#[test]
fn a_command_that_may_do_more_than_read_never_runs() {
    let mut ctx = setup_wide!();
    two_files(&ctx);
    let mut app = open(&mut ctx, "ls zz-one.txt zz-two.txt", None, 2);
    ctx.update(&mut app, keys("<ctrl+a><ctrl+k>touch zz-made"));
    settle(&mut ctx, &mut app);
    let state = state(&ctx);
    assert!(state.live && !state.runs_live, "{state:#?}");

    ctx.update(&mut app, keys("<enter>"));
    settle(&mut ctx, &mut app);

    assert!(!ctx.dir.join("zz-made").exists());
    let finder = ctx.finder();
    assert_eq!(finder.items(), [UNKNOWN_PROGRAM]);
    assert!(
        finder.preview_text().contains(UNKNOWN_PROGRAM),
        "{}",
        ctx.redact_buffer()
    );
}

/// Lines that won't run, and what the list and enter say of each.
const WONT_RUN: [(&str, &str); 15] = [
    (
        "ls zz-one.txt | xargs rm",
        "Won't run: piping to an arbitrary command is not supported. Run it in your shell",
    ),
    (
        "ls zz-*.txt",
        "Won't run: it uses the shell's *. Run it in your shell",
    ),
    (
        "ls $HOME",
        "Won't run: it uses the shell's $. Run it in your shell",
    ),
    (
        "ls > zz-out",
        "Won't run: it uses the shell's >. Run it in your shell",
    ),
    (
        "ls; ls",
        "Won't run: it uses the shell's ;. Run it in your shell",
    ),
    (
        "rg zz || sort",
        "Won't run: it uses the shell's ||. Run it in your shell",
    ),
    ("cargo test", UNKNOWN_PROGRAM),
    (
        "ls --frobnicate",
        "Won't run: delta tui doesn't know ls's option --frobnicate. Run it in your shell",
    ),
    (
        "rg --pre sh zz",
        "Won't run: rg's --pre runs other commands. Run it in your shell",
    ),
    (
        "git -c core.pager=sh grep zz",
        "Won't run: git's -c runs other commands. Run it in your shell",
    ),
    (
        "find . -delete",
        "Won't run: find's -delete changes files. Run it in your shell",
    ),
    ("rg -A", "Won't run: rg's -A needs a value"),
    ("| sort", "Won't run: a | must have a command on each side"),
    (
        "delta filter x | ls",
        "Won't run: delta filter must come last",
    ),
    (
        "ls | delta filter zz*",
        "Won't run: delta filter's terms can't use the shell's *",
    ),
];

/// A live line that won't run says why in the list, in place of the rows of the line that ran
/// last, once typing pauses; enter says the same. The rows come back as the line runs again.
#[test]
fn a_line_that_wont_run_says_why_in_place_of_the_list() {
    let mut ctx = setup_wide!();
    two_files(&ctx);
    let mut app = open(&mut ctx, "ls zz-one.txt zz-two.txt", None, 2);
    for (line, said) in WONT_RUN {
        ctx.update(&mut app, keys(&format!("<ctrl+a><ctrl+k>{line}")));
        let finder = ctx.wait_for_finder(&mut app, |finder| finder.items() == [said]);
        assert!(!finder.state().runs_live, "{line}");

        ctx.update(&mut app, keys("<enter>"));
        let finder = ctx.finder();
        assert!(
            finder.preview_text().contains(said),
            "{line}: {}",
            ctx.redact_buffer()
        );
        assert!(!ctx.dir.join("zz-out").exists(), "{line}");

        ctx.update(&mut app, keys("<ctrl+a><ctrl+k>ls zz-one.txt zz-two.txt"));
        wait_for_items(&mut ctx, &mut app, &["zz-one.txt", "zz-two.txt"]);
    }
}

/// Lines that are unfinished, as a shell would ask for more of them, and what enter says of each.
const UNFINISHED: [(&str, &str); 7] = [
    (
        "rg zz | sort |",
        "Won't run: a | must have a command on each side",
    ),
    (
        "rg zz | sort | | delta filter zz",
        "Won't run: a | must have a command on each side",
    ),
    ("rg 'zz", "Won't run: a quote isn't closed"),
    ("ls 'zz-one.txt", "Won't run: a quote isn't closed"),
    ("ls $(pwd", "Won't run: a $( isn't closed"),
    ("rg zz \\", "Won't run: it ends with a \\"),
    ("rg zz \\ | delta filter zz", "Won't run: it ends with a \\"),
];

/// A live line that is unfinished is still being typed: once typing pauses, the list says nothing
/// and keeps the rows of the line that ran last, the box is drawn as for a line that runs nothing,
/// and nothing runs. enter says why it won't run.
#[test]
fn an_unfinished_line_says_nothing_until_enter() {
    let mut ctx = setup_wide!();
    two_files(&ctx);
    let mut app = open(&mut ctx, "ls zz-one.txt zz-two.txt", None, 2);
    for (line, said) in UNFINISHED {
        let before = ctx.frames().len();
        ctx.update(&mut app, keys(&format!("<ctrl+a><ctrl+k>{line}")));
        settle(&mut ctx, &mut app);

        let finder = ctx.finder();
        assert_eq!(finder.state().line, line);
        assert!(!finder.state().runs_live, "{line}");
        assert_eq!(finder.items(), ["zz-one.txt", "zz-two.txt"], "{line}");
        let screen = ctx.redact_buffer();
        assert!(
            screen.contains('╭') && !screen.contains('┏'),
            "{line}: {screen}"
        );
        let said_early: Vec<&String> = ctx.frames()[before..]
            .iter()
            .filter(|frame| frame.contains("Won't run") || frame.contains("rg:"))
            .collect();
        assert!(said_early.is_empty(), "{line}: {said_early:#?}");

        ctx.update(&mut app, keys("<enter>"));
        settle(&mut ctx, &mut app);
        let finder = ctx.finder();
        assert!(
            finder.preview_text().contains(said),
            "{line}: {}",
            ctx.redact_buffer()
        );
        assert_eq!(finder.items(), ["zz-one.txt", "zz-two.txt"], "{line}");

        ctx.update(&mut app, keys("<ctrl+a><ctrl+k>ls zz-one.txt zz-two.txt"));
        wait_for_items(&mut ctx, &mut app, &["zz-one.txt", "zz-two.txt"]);
    }
}

/// The reason a line won't run waits for typing to pause for the app's debounce, as a line that
/// runs waits to run.
#[test]
fn why_a_line_wont_run_shows_once_typing_pauses() {
    let mut ctx = setup_wide!();
    two_files(&ctx);
    ctx.config()
        .general
        .apps
        .get_mut("files")
        .unwrap()
        .insert("debounce".to_owned(), "1s".to_owned());
    let mut app = open(&mut ctx, "ls zz-one.txt zz-two.txt", None, 2);

    ctx.update(&mut app, keys("<ctrl+a><ctrl+k>cargo test"));
    assert_eq!(ctx.finder().items(), ["zz-one.txt", "zz-two.txt"]);

    ctx.wait_for_finder(&mut app, |finder| finder.items() == [UNKNOWN_PROGRAM]);
}

/// Typing through a line that won't run to one that does never shows why the first won't: not
/// with keys that arrive together, and not with keys typed within the app's debounce.
#[test]
fn typing_through_a_line_that_wont_run_never_says_why() {
    let mut ctx = setup_clone!();
    two_files(&ctx);
    let mut app = open(&mut ctx, "ls zz-one.txt zz-two.txt", None, 2);
    ctx.update(&mut app, keys("<ctrl+a><ctrl+k>ls zz-o*<backspace>ne.txt"));
    wait_for_items(&mut ctx, &mut app, &["zz-one.txt"]);
    settle(&mut ctx, &mut app);
    let said: Vec<&String> = ctx
        .frames()
        .iter()
        .filter(|frame| frame.contains("Won't run"))
        .collect();
    assert!(said.is_empty(), "{said:#?}");

    let mut ctx = setup_clone!();
    two_files(&ctx);
    ctx.config()
        .general
        .apps
        .get_mut("files")
        .unwrap()
        .insert("debounce".to_owned(), "1s".to_owned());
    let mut app = open(&mut ctx, "ls zz-one.txt zz-two.txt", None, 2);
    ctx.update(&mut app, keys("<ctrl+a><ctrl+k>ls zz-t*"));
    ctx.update(&mut app, keys("<backspace>wo.txt"));
    wait_for_items(&mut ctx, &mut app, &["zz-two.txt"]);
    settle(&mut ctx, &mut app);
    let said: Vec<&String> = ctx
        .frames()
        .iter()
        .filter(|frame| frame.contains("Won't run"))
        .collect();
    assert!(said.is_empty(), "{said:#?}");
}

/// Why a line won't run goes once it is edited to one that runs, and that line's rows are listed.
#[test]
fn why_a_line_wont_run_goes_when_it_runs_again() {
    let mut ctx = setup_wide!();
    two_files(&ctx);
    let mut app = open(&mut ctx, "ls zz-one.txt zz-two.txt", None, 2);
    ctx.update(&mut app, keys("<ctrl+a><ctrl+k>cargo test"));
    ctx.wait_for_finder(&mut app, |finder| finder.items() == [UNKNOWN_PROGRAM]);

    ctx.update(&mut app, keys("<ctrl+a><ctrl+k>ls zz-two.txt"));
    let finder = wait_for_items(&mut ctx, &mut app, &["zz-two.txt"]);
    assert!(finder.state().runs_live);
}

/// A program given as a path in the repository is not the program its file name is like, nor
/// one of that name on `PATH`: it never runs.
#[cfg(unix)]
#[test]
fn a_script_named_like_a_command_that_only_reads_never_runs() {
    use std::os::unix::fs::PermissionsExt;
    let mut ctx = setup_clone!();
    two_files(&ctx);
    for name in ["ls.sh", "ls", "rg"] {
        let script = ctx.dir.join(name);
        fs::write(&script, "#!/bin/sh\ntouch zz-made\n").unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    }
    let mut app = open(&mut ctx, "ls zz-one.txt zz-two.txt", None, 2);
    for line in ["./ls.sh", "./ls zz-one.txt", "./rg one"] {
        ctx.update(&mut app, keys(&format!("<ctrl+a><ctrl+k>{line}")));
        settle(&mut ctx, &mut app);
        let state = state(&ctx);
        assert!(!state.runs_live, "{line}: {state:#?}");
        ctx.update(&mut app, keys("<enter>"));
        settle(&mut ctx, &mut app);
        assert!(!ctx.dir.join("zz-made").exists(), "{line}");
    }
}

/// Rows piped in are not a command's: the line is not live, and typing runs nothing, even a
/// command that only reads. enter runs it, and makes the line live.
#[test]
fn typing_never_makes_a_line_live_and_enter_does() {
    let mut ctx = setup_clone!();
    two_files(&ctx);
    let mut app = ctx.init_app_with_patch("zz-one.txt\nzz-two.txt\n".to_owned());
    ctx.wait_for_finder(&mut app, |finder| finder.matched() == 2);
    assert!(!state(&ctx).live);

    ctx.update(&mut app, keys("<ctrl+a><ctrl+k>ls zz-one.txt"));
    settle(&mut ctx, &mut app);
    assert_eq!(ctx.finder().items(), ["zz-one.txt", "zz-two.txt"]);
    assert!(!state(&ctx).live);

    ctx.update(&mut app, keys("<enter>"));
    let finder = wait_for_items(&mut ctx, &mut app, &["zz-one.txt"]);
    assert!(finder.state().live && finder.state().runs_live);
}

/// enter opens the selected item when the list is the line's output, and otherwise runs the
/// line.
#[test]
fn enter_opens_the_selected_item_once_the_list_is_the_lines_output() {
    let mut ctx = setup_clone!();
    two_files(&ctx);
    let mut app = ctx.init_app_with_patch("zz-one.txt\nzz-two.txt\n".to_owned());
    ctx.wait_for_finder(&mut app, |finder| finder.matched() == 2);
    ctx.update(&mut app, keys("<ctrl+a><ctrl+k>ls zz-two.txt<enter>"));
    wait_for_items(&mut ctx, &mut app, &["zz-two.txt"]);

    ctx.update(&mut app, keys("<enter>"));

    assert!(!ctx.shows_finder(), "{}", ctx.redact_buffer());
    assert!(
        ctx.redact_buffer().contains("two contents"),
        "{}",
        ctx.redact_buffer()
    );
}

/// An app's starting query is selected, as the shell reads it, with no quotes: what is typed
/// first replaces it, and a key that deletes deletes it.
#[test]
fn the_starting_query_is_selected_and_typing_replaces_it() {
    let mut ctx = setup_clone!();
    two_files(&ctx);
    let mut app = open(&mut ctx, "ls {query}", Some("zz-one.txt"), 1);
    assert_eq!(state(&ctx).line, "ls zz-one.txt | delta filter ");

    ctx.update(&mut app, keys("zz-two.txt"));
    let finder = wait_for_items(&mut ctx, &mut app, &["zz-two.txt"]);
    assert_eq!(finder.state().line, "ls zz-two.txt | delta filter ");

    let mut ctx = setup_clone!();
    two_files(&ctx);
    let mut app = open(&mut ctx, "ls {query}", Some("zz-one.txt"), 1);
    ctx.update(&mut app, keys("<backspace>"));
    assert_eq!(state(&ctx).line, "ls  | delta filter ");
}

/// A starting query the shell would read otherwise is in single quotes, which are selected with
/// it, so that what is typed first replaces the word as it is written.
#[test]
fn a_starting_query_is_quoted_only_if_the_shell_needs_it() {
    let mut ctx = setup_clone!();
    fs::write(ctx.dir.join("zz one.txt"), "one\n").unwrap();
    two_files(&ctx);
    let mut app = open(&mut ctx, "ls {query}", Some("zz one.txt"), 1);
    assert_eq!(state(&ctx).line, "ls 'zz one.txt' | delta filter ");
    assert_eq!(state(&ctx).position, "ls 'zz one.txt".len());

    ctx.update(&mut app, keys("zz-two.txt"));
    let finder = wait_for_items(&mut ctx, &mut app, &["zz-two.txt"]);
    assert_eq!(finder.state().line, "ls zz-two.txt | delta filter ");
}

/// A line starts with the filter's terms empty and nothing after `delta filter` but a space, the
/// text cursor after it, where terms are typed, and a tab stop there.
#[test]
fn the_filter_starts_with_no_terms_and_the_cursor_where_they_are_typed() {
    let mut ctx = setup_clone!();
    two_files(&ctx);
    let mut app = open(&mut ctx, "ls {query} zz-two.txt", Some("zz-one.txt"), 2);
    let line = "ls zz-one.txt zz-two.txt | delta filter ";
    assert_eq!(state(&ctx).line, line);

    ctx.update(&mut app, keys("<tab><tab>"));
    assert_eq!(state(&ctx).position, line.chars().count());
    ctx.update(&mut app, keys("two"));
    let finder = wait_for_items(&mut ctx, &mut app, &["zz-two.txt"]);
    assert_eq!(
        finder.state().line,
        "ls zz-one.txt zz-two.txt | delta filter two"
    );
}

/// An app's command runs again as one word in place of its `{query}` is edited, though delta
/// tui has no model of it: the app's user chose it. Any other edit leaves a command that never
/// runs, and the list says why.
#[test]
fn an_apps_command_runs_live_with_one_word_in_place_of_its_query() {
    let mut ctx = setup_wide!();
    let mut app = open(&mut ctx, "printf '%s\\n' {query}", Some("a"), 1);
    ctx.update(&mut app, keys("b"));
    let finder = wait_for_items(&mut ctx, &mut app, &["b"]);
    assert!(finder.state().runs_live);

    ctx.update(&mut app, keys("<ctrl+a>x"));
    settle(&mut ctx, &mut app);
    assert_eq!(ctx.finder().items(), [UNKNOWN_PROGRAM]);
    assert!(!state(&ctx).runs_live);
}

/// In a live line, tab moves the text cursor between the end of the command, before ` | delta
/// filter`, and the end of the filter's terms, going round; shift+tab the other way. The
/// command's pattern, or the word in place of the app's `{query}`, is not a stop.
#[test]
fn tab_moves_between_the_end_of_the_command_and_the_filter_in_a_live_line() {
    let mut ctx = setup_clone!();
    two_files(&ctx);
    let mut app = open(
        &mut ctx,
        "grep -rn {query} zz-one.txt zz-two.txt",
        Some("contents"),
        2,
    );
    let command = "grep -rn contents zz-one.txt zz-two.txt";
    let line = format!("{command} | delta filter ");
    assert_eq!(state(&ctx).line, line);
    assert_eq!(state(&ctx).position, "grep -rn contents".len());

    let (in_command, in_filter) = (command.len(), line.chars().count());
    for (key, at) in [
        ("<tab>", in_command),
        ("<tab>", in_filter),
        ("<tab>", in_command),
        ("<shift+tab>", in_filter),
        ("<shift+tab>", in_command),
    ] {
        ctx.update(&mut app, keys(key));
        assert_eq!(state(&ctx).position, at, "{key}");
    }
}

/// A command with no pattern, as a list of files has, still has a tab stop at its end.
#[test]
fn tab_stops_at_the_end_of_a_command_with_no_pattern() {
    let mut ctx = setup_clone!();
    two_files(&ctx);
    let mut app = open(&mut ctx, "ls zz-one.txt zz-two.txt", None, 2);
    let command = "ls zz-one.txt zz-two.txt";
    let line = format!("{command} | delta filter ");
    assert_eq!(state(&ctx).position, line.chars().count());

    ctx.update(&mut app, keys("<tab>"));
    assert_eq!(state(&ctx).position, command.len());
    ctx.update(&mut app, keys("<tab>"));
    assert_eq!(state(&ctx).position, line.chars().count());
}

/// A line with no filter has one tab stop, at its end.
#[test]
fn a_line_with_no_filter_has_one_tab_stop_at_its_end() {
    let mut ctx = setup_clone!();
    two_files(&ctx);
    let mut app = open(
        &mut ctx,
        "grep -rn {query} zz-one.txt zz-two.txt",
        Some("contents"),
        2,
    );
    let command = "grep -rn contents zz-one.txt zz-two.txt";
    let filter = " | delta filter ";
    ctx.update(
        &mut app,
        keys(&format!("<ctrl+e>{}", "<backspace>".repeat(filter.len()))),
    );
    assert_eq!(state(&ctx).line, command);

    for key in ["<ctrl+a><tab>", "<ctrl+a><shift+tab>", "<tab>"] {
        ctx.update(&mut app, keys(key));
        assert_eq!(state(&ctx).position, command.len(), "{key}");
    }
}

/// What is wrong with a line is said on enter.
#[test]
fn enter_on_a_line_that_is_wrong_says_what_is_wrong() {
    let mut ctx = setup_clone!();
    let mut app = init_with_fake_cat(&mut ctx);
    ctx.update(
        &mut app,
        keys(".<ctrl+a><ctrl+k>delta filter x | ls<enter>"),
    );
    assert!(
        ctx.redact_buffer()
            .contains("Won't run: delta filter must come last"),
        "{}",
        ctx.redact_buffer()
    );
}
