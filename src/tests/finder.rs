//! The finder: a screen for finding something and going to it, with a preview of the selected item
//! above a filtered list. These are the tests of `.`, the files app.

use super::helpers::finder::{FinderFrame, files_lists_outside_a_repository, has};
use super::helpers::held::Held;
use super::*;
use crate::app::App;
use crate::cmd_log::CmdLogEntry;
use crate::tests::helpers::sh_path;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// A stand-in for `delta cat`: it writes the file with the OSC 1717 records delta writes, and
/// records the arguments of each run in `cat-args` beside it.
pub(super) fn fake_cat(ctx: &TestContext) -> PathBuf {
    let dir = ctx.dir.parent().unwrap().join("fake-cat");
    fs::create_dir_all(&dir).unwrap();
    let script = dir.join("cat.sh");
    fs::write(
        &script,
        r#"echo "$*" >> "$(dirname "$0")/cat-args"
name=""
path=""
while [ $# -gt 0 ]; do
    case "$1" in
        --file-name) name="$2"; shift 2 ;;
        --lines|--highlight-lines) shift 2 ;;
        *) path="$1"; shift ;;
    esac
done
printf '\033]1717;1\033\\\n'
printf '\033]1717;1;f;;;%s\033\\FILE %s\n' "$name" "$name"
n=1
while IFS= read -r line; do
    printf '\033]1717;1;c;%d;;%s\033\\%s\n' "$n" "$name" "$line"
    n=$((n + 1))
done < "$path"
"#,
    )
    .unwrap();
    script
}

/// The arguments of each run of [`fake_cat`].
pub(super) fn cat_args(ctx: &TestContext) -> Vec<String> {
    fs::read_to_string(ctx.dir.parent().unwrap().join("fake-cat").join("cat-args"))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

/// `zz-one.txt` and `zz-two.txt`, which `.zz-` lists alone.
pub(super) fn two_files(ctx: &TestContext) {
    fs::write(ctx.dir.join("zz-one.txt"), "one contents\n").unwrap();
    fs::write(ctx.dir.join("zz-two.txt"), "two contents\n").unwrap();
}

/// What the file a row of [`two_files`] lists contains.
fn contents(row: &str) -> &'static str {
    if row.contains("zz-one") {
        "one contents"
    } else {
        "two contents"
    }
}

/// The app, rendering files with `cat_command`.
fn init(ctx: &mut TestContext, cat_command: Vec<String>) -> App {
    ctx.config().general.diff_renderer.cat_command = cat_command;
    ctx.init_app()
}

/// The app, rendering files with [`fake_cat`].
pub(super) fn init_with_fake_cat(ctx: &mut TestContext) -> App {
    let cat = fake_cat(ctx);
    init(ctx, vec!["sh".into(), sh_path(&cat)])
}

/// The app, rendering files with [`fake_cat`] held by the returned [`Held`].
fn init_with_held_cat(ctx: &mut TestContext) -> (App, Held) {
    let cat = sh_path(&fake_cat(ctx));
    let held = Held::new(&ctx.dir.parent().unwrap().join("held-cat"));
    let app = init(ctx, held.command(&["sh", &cat]));
    (app, held)
}

fn wait_for_preview(ctx: &mut TestContext, app: &mut App, text: &str) -> FinderFrame {
    ctx.wait_for_finder(app, |finder| finder.preview_text().contains(text))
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
        ctx.update(app, vec![crossterm::event::Event::FocusGained]);
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Type `keys`, then update until `matched` items match: the list fills from a command on another
/// thread.
pub(super) fn type_and_wait(
    ctx: &mut TestContext,
    app: &mut App,
    keys_: &str,
    matched: usize,
) -> FinderFrame {
    ctx.update(app, keys(keys_));
    ctx.wait_for_finder(app, |finder| finder.matched() == matched)
}

/// Update a few times, as ticks do, for whatever is due to happen to happen.
pub(super) fn settle(ctx: &mut TestContext, app: &mut App) {
    for _ in 0..10 {
        ctx.update(app, vec![crossterm::event::Event::FocusGained]);
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Whether the editor was opened, as `GITU_SHOW_EDITOR=true` opens it.
fn edited(app: &App) -> bool {
    app.state.current_cmd_log.entries.iter().any(|entry| {
        matches!(
            &*entry.read().unwrap(),
            CmdLogEntry::Cmd { args, .. }
                if args.trim_start_matches("cmd /C ").starts_with("true ")
        )
    })
}

#[test]
fn moving_the_cursor_previews_the_selected_file_above_the_list() {
    let mut ctx = setup_clone!();
    two_files(&ctx);
    let mut app = init_with_fake_cat(&mut ctx);

    let first = type_and_wait(&mut ctx, &mut app, ".zz-", 2)
        .selected()
        .unwrap();
    wait_for_preview(&mut ctx, &mut app, contents(&first));

    ctx.update(&mut app, keys("<down>"));
    let second = ctx.finder().selected().unwrap();
    assert_ne!(first, second);
    let finder = wait_for_preview(&mut ctx, &mut app, contents(&second));
    assert!(
        !finder.preview_text().contains(contents(&first)),
        "{finder:#?}"
    );
}

/// files' command, which delta tui chooses by what is installed, is one command, and is what the
/// line shows.
#[test]
fn files_command_is_the_one_chosen_by_what_is_installed() {
    let mut ctx = setup_clone!();
    let mut app = init_with_fake_cat(&mut ctx);

    ctx.update(&mut app, keys("."));

    let finder = ctx.finder();
    let chosen = crate::finder::app::chosen_sources(crate::finder::app::installed);
    assert_eq!(
        finder.state().line,
        format!("{} | delta filter ", chosen["files"])
    );
    assert_eq!(
        finder.input.trim(),
        format!("{} | delta filter █", chosen["files"])
    );
}

/// The text cursor is the terminal's own, so that it has the shape the user's terminal gives it,
/// shown where typing goes, with the char under it drawn as any other; with nothing to type in it
/// is hidden.
#[test]
fn the_text_cursor_is_the_terminals_own() {
    let mut ctx = setup_clone!();
    let mut app = init_with_file_command(&mut ctx, "ls zz-*");
    assert_eq!(ctx.text_cursor(), None);

    ctx.update(&mut app, keys(".zz<left>"));

    let ((x, y), cell) = ctx.text_cursor().expect("the terminal's cursor is shown");
    assert_eq!(cell.symbol, "z");
    assert!(
        !cell.modifier.contains(crate::style::Modifier::REVERSED),
        "{cell:?}"
    );
    let row: String = ctx
        .redact_buffer()
        .lines()
        .nth(y as usize)
        .unwrap()
        .chars()
        .collect();
    assert_eq!(row.chars().nth(x as usize - 1), Some('z'), "{row}");

    ctx.update(&mut app, keys("<esc>"));
    assert_eq!(ctx.text_cursor(), None);
}

/// The input row is the line: the finder's command piped to its filter.
#[test]
fn the_input_row_is_the_line() {
    let mut ctx = setup_clone!();
    let mut app = init_with_file_command(&mut ctx, "ls zz-*");

    ctx.update(&mut app, keys(".zz"));

    assert_eq!(ctx.finder().input.trim(), "ls zz-* | delta filter zz█");
}

/// Every row of the list has a bar at its left edge, as a screen's selected section has, the
/// selected row's being the cursor's.
#[test]
fn every_row_of_the_list_has_a_bar_at_its_left_edge() {
    let mut ctx = setup_clone!();
    two_files(&ctx);
    let mut app = init_with_fake_cat(&mut ctx);

    for presentation in ["list", "tree"] {
        let finder = match presentation {
            "list" => type_and_wait(&mut ctx, &mut app, ".zz-", 2),
            _ => {
                ctx.update(&mut app, keys("<ctrl+l>"));
                ctx.wait_for_finder(&mut app, |finder| finder.state().tree)
            }
        };
        assert!(finder.list.len() > 1, "{presentation}: {finder:#?}");
        assert!(
            finder.list.iter().all(|row| row.starts_with('▌')),
            "{presentation}: {finder:#?}"
        );
    }
}

#[test]
fn typing_does_not_wait_for_the_preview() {
    let mut ctx = setup_clone!();
    two_files(&ctx);
    let (mut app, held) = init_with_held_cat(&mut ctx);

    let started = Instant::now();
    let finder = type_and_wait(&mut ctx, &mut app, ".zz-two", 1);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "the finder waited for the preview"
    );
    assert_eq!(finder.filter(), "zz-two", "{finder:#?}");
    assert_eq!(finder.list.len(), 1, "{finder:#?}");
    assert!(finder.list[0].contains("zz-two.txt"), "{finder:#?}");

    held.release();
    wait_for_preview(&mut ctx, &mut app, "two contents");
}

#[test]
fn the_preview_of_a_file_the_cursor_has_left_is_never_shown() {
    let mut ctx = setup_clone!();
    two_files(&ctx);
    let (mut app, held) = init_with_held_cat(&mut ctx);
    let first = type_and_wait(&mut ctx, &mut app, ".zz-", 2)
        .selected()
        .unwrap();
    wait_for_runs(&mut ctx, &mut app, &held, 1);

    ctx.update(&mut app, keys("<down>"));
    let second = ctx.finder().selected().unwrap();
    held.release();
    wait_for_preview(&mut ctx, &mut app, contents(&second));
    settle(&mut ctx, &mut app);

    for frame in ctx.frames() {
        if let Some(finder) = FinderFrame::parse(frame) {
            assert!(!finder.preview_text().contains(contents(&first)), "{frame}");
        }
    }
}

#[test]
fn keys_that_arrive_together_start_one_preview_for_the_item_they_end_on() {
    let mut ctx = setup_clone!();
    two_files(&ctx);
    let (mut app, held) = init_with_held_cat(&mut ctx);

    type_and_wait(&mut ctx, &mut app, ".zz", 2);
    wait_for_runs(&mut ctx, &mut app, &held, 1);

    ctx.update(&mut app, keys("<down><up><down>"));
    let selected = ctx.finder().selected().unwrap();
    wait_for_runs(&mut ctx, &mut app, &held, 2);
    settle(&mut ctx, &mut app);

    let runs = held.runs();
    assert_eq!(runs.len(), 2, "{runs:#?}");
    assert!(runs[1].args.contains(&selected), "{runs:#?}");
}

/// The last preview stays until the next one is ready, or, if that is slow, a spinner with the
/// next one's file: never a blank preview between them.
#[test]
fn the_last_preview_or_a_spinner_shows_until_the_next_one_is_ready() {
    let mut ctx = setup_clone!();
    two_files(&ctx);
    let (mut app, held) = init_with_held_cat(&mut ctx);
    let first = type_and_wait(&mut ctx, &mut app, ".zz-", 2)
        .selected()
        .unwrap();
    wait_for_runs(&mut ctx, &mut app, &held, 1);
    held.release_run(&held.runs()[0]);
    wait_for_preview(&mut ctx, &mut app, contents(&first));
    let shown = ctx.frames().len();

    ctx.update(&mut app, keys("<down>"));
    let second = ctx.finder().selected().unwrap();
    wait_for_runs(&mut ctx, &mut app, &held, 2);
    settle(&mut ctx, &mut app);
    held.release();
    wait_for_preview(&mut ctx, &mut app, contents(&second));

    for frame in &ctx.frames()[shown..] {
        let finder = FinderFrame::parse(frame).unwrap();
        let preview = finder.preview_text();
        let loading = preview
            .trim_start()
            .starts_with(|c| ('\u{2800}'..='\u{28ff}').contains(&c))
            && preview.contains(&second);
        assert!(
            preview.contains(contents(&first)) || preview.contains(contents(&second)) || loading,
            "{frame}"
        );
    }
}

#[test]
fn a_files_preview_asks_for_only_its_first_lines() {
    let mut ctx = setup_clone!();
    let lines: String = (1..=5000).map(|n| format!("line {n}\n")).collect();
    fs::write(ctx.dir.join("zz-big.txt"), lines).unwrap();
    let mut app = init_with_fake_cat(&mut ctx);

    ctx.update(&mut app, keys(".zz-big"));
    wait_for_preview(&mut ctx, &mut app, "line 1");

    let args = cat_args(&ctx);
    assert!(
        args.iter().all(|args| args.contains("--lines :")),
        "{args:#?}"
    );
}

/// The finder is a screen: what it opens goes on top of it, and coming back finds it as it was,
/// drawn in the first frame after the key.
#[test]
fn enter_opens_the_file_view_and_left_returns_to_the_finder_as_it_was() {
    let mut ctx = setup_clone!();
    for n in 0..30 {
        fs::write(
            ctx.dir.join(format!("zz-{n:02}.txt")),
            format!("file {n}\n"),
        )
        .unwrap();
    }
    // Only these files listed, so that enter opens one with nothing typed.
    let mut app = init_with_file_command(&mut ctx, "ls zz-*");
    type_and_wait(&mut ctx, &mut app, ".", 30);
    ctx.update(&mut app, keys(&"<down>".repeat(15)));
    let before = ctx.finder();
    let selected = before.selected().unwrap();

    ctx.update(&mut app, keys("<enter>"));
    assert!(!ctx.shows_finder(), "{}", ctx.redact_buffer());
    let n = selected.trim_start_matches("zz-").trim_end_matches(".txt");
    let n: u32 = n.parse().unwrap();
    assert!(
        ctx.redact_buffer().contains(&format!("file {n}")),
        "{}",
        ctx.redact_buffer()
    );

    let drawn = ctx.frames().len();
    ctx.update(&mut app, keys("<left>"));
    let after = FinderFrame::parse(&ctx.frames()[drawn]).unwrap();
    assert_eq!(after.input, before.input);
    assert_eq!(after.list, before.list);
}

#[test]
fn returning_from_the_editor_finds_the_finder_as_it_was() {
    let mut ctx = setup_clone!();
    bind_files_key(&mut ctx, "alt+enter", "edit");
    two_files(&ctx);
    let mut app = init_with_fake_cat(&mut ctx);
    let before = type_and_wait(&mut ctx, &mut app, ".zz-two", 1);

    ctx.update(&mut app, keys("<alt+enter>"));

    assert!(edited(&app), "{}", ctx.redact_buffer());
    let after = ctx.finder();
    assert_eq!(after.input, before.input);
    assert_eq!(after.list, before.list);
}

#[test]
fn returning_to_the_finder_previews_the_file_as_it_now_is() {
    let mut ctx = setup_clone!();
    two_files(&ctx);
    let mut app = init_with_fake_cat(&mut ctx);
    ctx.update(&mut app, keys(".zz-one"));
    wait_for_preview(&mut ctx, &mut app, "one contents");
    ctx.update(&mut app, keys("<enter>"));

    fs::write(ctx.dir.join("zz-one.txt"), "one edited\n").unwrap();
    ctx.update(&mut app, keys("<left>"));

    wait_for_preview(&mut ctx, &mut app, "one edited");
}

#[test]
fn esc_closes_the_finder_and_alt_up_recalls_what_was_typed() {
    let mut ctx = setup_clone!();
    two_files(&ctx);
    let mut app = init_with_fake_cat(&mut ctx);
    ctx.update(&mut app, keys(".zz-one<esc>"));
    assert!(!ctx.shows_finder(), "{}", ctx.redact_buffer());

    ctx.update(&mut app, keys("."));
    assert_eq!(ctx.finder().filter(), "");

    ctx.update(&mut app, keys("<alt+up>"));
    assert_eq!(ctx.finder().filter(), "zz-one");
}

/// An edit to a line recalled from history is kept while stepping through it, as in every prompt.
#[test]
fn an_edit_to_a_recalled_line_is_kept_while_stepping_through_history() {
    let mut ctx = setup_clone!();
    two_files(&ctx);
    let mut app = init_with_fake_cat(&mut ctx);
    ctx.update(&mut app, keys(".zz-one<esc>.zz-two<esc>."));

    ctx.update(&mut app, keys("<alt+up>"));
    assert_eq!(ctx.finder().filter(), "zz-two");
    ctx.update(&mut app, keys("x"));
    assert_eq!(ctx.finder().filter(), "zz-twox");

    ctx.update(&mut app, keys("<alt+up>"));
    assert_eq!(ctx.finder().filter(), "zz-one");
    ctx.update(&mut app, keys("<alt+down>"));
    assert_eq!(ctx.finder().filter(), "zz-twox");
}

/// left never closes the finder: esc and ctrl+c do.
#[test]
fn left_at_the_start_does_not_close_the_finder_and_esc_and_ctrl_c_do() {
    let mut ctx = setup_clone!();
    two_files(&ctx);
    let mut app = init_with_fake_cat(&mut ctx);

    ctx.update(&mut app, keys(".zz-one<ctrl+a><left><left>"));
    assert!(ctx.shows_finder(), "{}", ctx.redact_buffer());
    assert_eq!(ctx.finder().filter(), "zz-one");

    ctx.update(&mut app, keys("<esc>"));
    assert!(!ctx.shows_finder(), "{}", ctx.redact_buffer());

    ctx.update(&mut app, keys(".<ctrl+c>"));
    assert!(!ctx.shows_finder(), "{}", ctx.redact_buffer());
}

/// The text cursor also moves with readline's keys, across the whole line.
#[test]
fn ctrl_b_and_ctrl_f_move_the_text_cursor() {
    let mut ctx = setup_clone!();
    let mut app = init_with_file_command(&mut ctx, "ls zz-*");

    ctx.update(&mut app, keys(".ac<ctrl+b>b"));
    assert_eq!(ctx.finder().filter(), "abc");

    ctx.update(&mut app, keys("<ctrl+a><ctrl+f>X"));
    assert_eq!(ctx.finder().state().line, "lXs zz-* | delta filter abc");
}

/// The style of the cells of the row showing `text`, as (fg, bg, modifier), for the cursor bar
/// and for the cell at `x`.
pub(super) fn row_styles(ctx: &TestContext, text: &str, x: usize) -> [(String, String, String); 2] {
    let crate::term::TermBackend::Test { buffer, .. } = &ctx.term else {
        unreachable!();
    };
    let width = buffer.width as usize;
    let row = buffer
        .cells
        .chunks(width)
        .find(|row| {
            row.iter()
                .map(|cell| cell.symbol.as_str())
                .collect::<String>()
                .contains(text)
        })
        .unwrap_or_else(|| panic!("no row with {text}:\n{}", ctx.redact_buffer()));
    let style = |cell: &crate::term::TestCell| {
        (
            format!("{:?}", cell.fg),
            format!("{:?}", cell.bg),
            format!("{:?}", cell.modifier),
        )
    };
    [style(&row[0]), style(&row[x])]
}

/// The finder's selected row looks like a screen's selected line, and what matches the filter is
/// marked as `/` marks a match.
#[test]
fn the_finders_selected_row_and_matches_look_like_a_screens() {
    let mut ctx = setup_clone!();
    two_files(&ctx);
    // Only zz-one.txt listed, so that enter opens it with nothing typed; the filter is typed
    // after coming back.
    let mut app = init_with_file_command(&mut ctx, "ls zz-o*");
    type_and_wait(&mut ctx, &mut app, ".", 1);
    ctx.update(&mut app, keys("<enter><down>"));
    assert!(
        cursor_row(&ctx).contains("one contents"),
        "{}",
        ctx.redact_buffer()
    );
    let on_screen = row_styles(&ctx, "one contents", 2);

    ctx.update(&mut app, keys("<left>"));
    type_and_wait(&mut ctx, &mut app, "zz-on", 1);

    assert_eq!(ctx.highlighted(), vec!["zz-on"]);
    let in_finder = row_styles(&ctx, "▌zz-one.txt", 1 + "zz-one".len());
    assert_eq!(in_finder, on_screen);
}

/// The row the cursor is on.
fn cursor_row(ctx: &TestContext) -> String {
    let screen = ctx.redact_buffer();
    screen
        .lines()
        .find(|line| line.starts_with('▌'))
        .unwrap_or_else(|| panic!("no cursor:\n{screen}"))
        .to_owned()
}

/// Without a `cat-command`, the file view renders a file as a patch through the diff renderer,
/// and so does the preview.
#[test]
fn the_preview_renders_a_file_as_the_file_view_does_without_a_cat_command() {
    let mut ctx = setup_clone!();
    two_files(&ctx);
    let mut app = ctx.init_app();

    ctx.update(&mut app, keys(".zz-one"));

    wait_for_preview(&mut ctx, &mut app, "one contents");
}

/// A `cat-command` that fails is reported in the preview in the words the file view uses.
#[test]
fn a_failing_cat_command_is_reported_alike_in_the_preview_and_the_file_view() {
    let mut ctx = setup_clone!();
    two_files(&ctx);
    let failing = "echo 'cat broke' >&2; exit 1";
    let mut app = init(&mut ctx, vec!["sh".into(), "-c".into(), failing.into()]);
    let message = "sh could not draw this view: cat broke. Check your sh config.";

    ctx.update(&mut app, keys(".zz-one"));
    wait_for_preview(&mut ctx, &mut app, message);

    ctx.update(&mut app, keys("<enter>"));
    assert!(!ctx.shows_finder(), "{}", ctx.redact_buffer());
    assert!(
        ctx.redact_buffer().contains(message),
        "{}",
        ctx.redact_buffer()
    );
}

/// A preview the cursor has moved past is not rendered to the end: a key held down would
/// otherwise start a renderer for every item it passes.
#[test]
fn a_preview_the_cursor_has_left_is_killed() {
    let mut ctx = setup_clone!();
    two_files(&ctx);
    let (mut app, held) = init_with_held_cat(&mut ctx);
    type_and_wait(&mut ctx, &mut app, ".zz-", 2);
    wait_for_runs(&mut ctx, &mut app, &held, 1);
    ctx.update(&mut app, keys("<down>"));
    let second = ctx.finder().selected().unwrap();
    wait_for_runs(&mut ctx, &mut app, &held, 2);

    held.release();
    wait_for_preview(&mut ctx, &mut app, contents(&second));
    settle(&mut ctx, &mut app);

    let runs = held.runs();
    assert!(!runs[0].finished, "{runs:#?}");
    assert!(runs[1].finished, "{runs:#?}");
}

/// The app, listing files with the shell command `file_command`.
pub(super) fn init_with_file_command(ctx: &mut TestContext, file_command: &str) -> App {
    ctx.config()
        .general
        .apps
        .get_mut("files")
        .unwrap()
        .insert("source".to_owned(), file_command.to_owned());
    init_with_fake_cat(ctx)
}

/// `ctx` with the files app's `key` doing `target`, `edit` or `alt-edit`, to the selected file,
/// as no key does by default.
fn bind_files_key(ctx: &mut TestContext, key: &str, target: &str) {
    ctx.config()
        .general
        .apps
        .get_mut("files")
        .unwrap()
        .insert(key.to_owned(), format!("{target} {{text}}"));
}

/// `argv` as one shell command.
fn shell(argv: &[String]) -> String {
    shell_words::join(argv)
}

#[test]
fn dot_lists_what_file_command_prints() {
    let mut ctx = setup_clone!();
    let mut app = init_with_file_command(&mut ctx, "printf 'one.txt\\ntwo.txt\\n'");

    ctx.update(&mut app, keys("."));

    let finder = ctx.wait_for_finder(&mut app, |finder| finder.items().len() == 2);
    assert_eq!(finder.items(), ["one.txt", "two.txt"]);
}

#[test]
fn the_default_file_command_lists_untracked_files_and_not_ignored_ones() {
    // Without fd, the default is find, which lists ignored files, except on Windows.
    if !cfg!(windows) && !has("fd") {
        return;
    }
    let mut ctx = setup_clone!();
    fs::write(ctx.dir.join(".gitignore"), "zz-ignored.txt\n").unwrap();
    fs::write(ctx.dir.join("zz-ignored.txt"), "ignored\n").unwrap();
    fs::write(ctx.dir.join("zz-new.txt"), "new\n").unwrap();
    let mut app = init_with_fake_cat(&mut ctx);

    ctx.update(&mut app, keys(".zz-"));

    let finder = ctx.wait_for_finder(&mut app, |finder| !finder.items().is_empty());
    assert_eq!(finder.items(), ["zz-new.txt"]);
}

#[test]
fn the_default_file_command_lists_files_outside_a_repository() {
    if !files_lists_outside_a_repository() {
        return;
    }
    let mut ctx = setup_clone!();
    // Outside every repository, as `testfiles` is inside this one.
    let outside = temp_dir::TempDir::new().unwrap();
    let standalone = outside.path().join("standalone");
    fs::create_dir_all(standalone.join("sub")).unwrap();
    fs::write(standalone.join("notes.md"), "# Notes\n").unwrap();
    fs::write(standalone.join("sub").join("zz-deep.txt"), "deep\n").unwrap();
    let args = crate::cli::try_parse_with(
        <crate::cli::Args as clap::CommandFactory>::command(),
        [
            "gitu",
            standalone.join("notes.md").to_str().unwrap(),
            "--root",
            standalone.to_str().unwrap(),
        ],
    )
    .unwrap();
    let mut app = ctx.init_app_without_repo(args);

    ctx.update(&mut app, keys(".zz-"));

    let finder = ctx.wait_for_finder(&mut app, |finder| !finder.items().is_empty());
    assert_eq!(finder.items(), ["sub/zz-deep.txt"]);
}

/// The finder opens with what the command has printed so far, and can be typed in while it runs.
#[test]
fn the_finder_does_not_wait_for_file_command_to_finish() {
    let mut ctx = setup_clone!();
    let held = Held::new(&ctx.dir.parent().unwrap().join("held-files"));
    held.print_first("zz-first.txt\nother.txt\n");
    let command = shell(&held.command(&["echo", "zz-second.txt"]));
    let mut app = init_with_file_command(&mut ctx, &command);

    let started = Instant::now();
    ctx.update(&mut app, keys("."));
    let finder = ctx.wait_for_finder(&mut app, |finder| finder.items().len() == 2);
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "the finder waited for the command"
    );
    assert_eq!(finder.items(), ["zz-first.txt", "other.txt"]);

    ctx.update(&mut app, keys("zz"));
    assert_eq!(ctx.finder().items(), ["zz-first.txt"]);

    held.release();
    let finder = ctx.wait_for_finder(&mut app, |finder| finder.items().len() == 2);
    assert_eq!(finder.items(), ["zz-first.txt", "zz-second.txt"]);
}

#[test]
fn the_line_starts_with_the_file_command() {
    let mut ctx = setup_clone!();
    let mut app = init_with_file_command(&mut ctx, "printf 'one.txt\\n'");

    ctx.update(&mut app, keys("."));

    assert_eq!(
        ctx.finder().state().line,
        "printf 'one.txt\\n' | delta filter "
    );
}

/// Coming back to the finder shows the list as it was at once, and runs the command again in the
/// background, since what was done while away may have changed what it lists.
#[test]
fn returning_runs_file_command_again_and_keeps_the_cursor_on_its_item() {
    let mut ctx = setup_clone!();
    fs::write(ctx.dir.join("zz-b.txt"), "b\n").unwrap();
    fs::write(ctx.dir.join("zz-c.txt"), "c\n").unwrap();
    let held = Held::new(&ctx.dir.parent().unwrap().join("held-files"));
    held.release();
    let command = shell(&held.command(&["sh", "-c", "ls zz-*"]));
    let mut app = init_with_file_command(&mut ctx, &command);
    ctx.update(&mut app, keys("."));
    ctx.wait_for_finder(&mut app, |finder| finder.items().len() == 2);
    ctx.update(&mut app, keys("<down>"));
    assert_eq!(ctx.finder().selected().unwrap(), "zz-c.txt");
    ctx.update(&mut app, keys("<enter>"));

    held.hold();
    fs::write(ctx.dir.join("zz-a.txt"), "a\n").unwrap();
    let runs = held.runs().len();
    let drawn = ctx.frames().len();
    ctx.update(&mut app, keys("<left>"));

    let back = FinderFrame::parse(&ctx.frames()[drawn]).unwrap();
    assert_eq!(back.items(), ["zz-b.txt", "zz-c.txt"]);
    // The cursor's row is told by the finder's state, not by the frame, so it is checked
    // while the run is held, as the list is still what that frame showed.
    let now = ctx.finder();
    assert_eq!(now.items(), back.items());
    assert_eq!(now.selected().unwrap(), "zz-c.txt");
    wait_for_runs(&mut ctx, &mut app, &held, runs + 1);

    held.release();
    let finder = ctx.wait_for_finder(&mut app, |finder| finder.items().len() == 3);
    assert_eq!(finder.items(), ["zz-a.txt", "zz-b.txt", "zz-c.txt"]);
    assert_eq!(finder.selected().unwrap(), "zz-c.txt");
}

#[test]
fn if_the_cursors_item_is_gone_after_returning_the_cursor_stays_where_it_was() {
    let mut ctx = setup_clone!();
    for name in ["zz-a.txt", "zz-b.txt", "zz-c.txt"] {
        fs::write(ctx.dir.join(name), "x\n").unwrap();
    }
    let mut app = init_with_file_command(&mut ctx, "ls zz-*");
    ctx.update(&mut app, keys("."));
    ctx.wait_for_finder(&mut app, |finder| finder.items().len() == 3);
    ctx.update(&mut app, keys("<down><enter>"));

    fs::remove_file(ctx.dir.join("zz-b.txt")).unwrap();
    ctx.update(&mut app, keys("<left>"));

    let finder = ctx.wait_for_finder(&mut app, |finder| finder.items().len() == 2);
    assert_eq!(finder.selected().unwrap(), "zz-c.txt");
}

/// What is typed matches an item if each of its words does, in any order, as in fzf.
#[test]
fn a_filter_of_several_words_matches_items_each_word_matches() {
    let mut ctx = setup_clone!();
    let mut app = init_with_file_command(
        &mut ctx,
        "printf 'chasm/lib/activity.go\\nchasm/lib/workflow.go\\nservice/history/activity.go\\n'",
    );
    ctx.update(&mut app, keys("."));
    ctx.wait_for_finder(&mut app, |finder| finder.items().len() == 3);

    ctx.update(&mut app, keys("cha lib act"));
    let finder = ctx.wait_for_finder(&mut app, |finder| finder.items().len() == 1);
    assert_eq!(finder.items(), ["chasm/lib/activity.go"]);

    ctx.update(
        &mut app,
        keys(&format!("{}act cha", "<backspace>".repeat(11))),
    );
    // Its letters are in "service/history/activity.go" too, but scattered.
    let finder = ctx.wait_for_finder(&mut app, |finder| finder.filter() == "act cha");
    assert_eq!(finder.items()[0], "chasm/lib/activity.go");
}

#[test]
fn the_best_matches_come_first() {
    let mut ctx = setup_clone!();
    let mut app = init_with_file_command(
        &mut ctx,
        "printf 'fix-eat-bug\\nfeature/test\\nfeature\\nfeat\\n'",
    );
    ctx.update(&mut app, keys("."));
    ctx.wait_for_finder(&mut app, |finder| finder.items().len() == 4);

    ctx.update(&mut app, keys("feat"));

    let finder = ctx.wait_for_finder(&mut app, |finder| finder.filter() == "feat");
    let items = finder.items();
    assert_eq!(items.len(), 4, "{items:?}");
    assert_eq!(items[0], "feat");
    assert_eq!(items[3], "fix-eat-bug");
}

#[test]
fn lower_case_letters_match_either_case() {
    let mut ctx = setup_clone!();
    let mut app = init_with_file_command(&mut ctx, "printf 'Feature\\nfeature\\nFEATURE\\n'");
    ctx.update(&mut app, keys("."));
    ctx.wait_for_finder(&mut app, |finder| finder.items().len() == 3);

    ctx.update(&mut app, keys("fea"));

    let finder = ctx.wait_for_finder(&mut app, |finder| finder.filter() == "fea");
    assert_eq!(finder.items().len(), 3);
}

/// enter pressed while the list is still coming opens the item meant, once it has arrived.
#[test]
fn enter_before_the_list_is_complete_opens_the_item_once_it_is() {
    let mut ctx = setup_clone!();
    two_files(&ctx);
    let held = Held::new(&ctx.dir.parent().unwrap().join("held-files"));
    let command = shell(&held.command(&["sh", "-c", "ls zz-t*"]));
    let mut app = init_with_file_command(&mut ctx, &command);
    let releaser = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        held.release();
        held
    });

    ctx.update(&mut app, keys(".<enter>"));

    let _held = releaser.join().unwrap();
    assert!(!ctx.shows_finder(), "{}", ctx.redact_buffer());
    assert!(
        ctx.redact_buffer().contains("two contents"),
        "{}",
        ctx.redact_buffer()
    );
}

/// enter does not wait for a list that takes too long, and says so.
#[test]
fn enter_says_so_when_the_list_takes_too_long() {
    let mut ctx = setup_clone!();
    two_files(&ctx);
    let held = Held::new(&ctx.dir.parent().unwrap().join("held-files"));
    let command = shell(&held.command(&["sh", "-c", "ls zz-*"]));
    let mut app = init_with_file_command(&mut ctx, &command);

    ctx.update(&mut app, keys(".<enter>"));

    let screen = ctx.redact_buffer();
    assert!(
        screen.contains("The list is still being made: try again when it is"),
        "{screen}"
    );
    assert!(ctx.shows_finder(), "{screen}");
}

/// `a/z.txt`, `a/y.txt`, `a/b/c.txt` and `top.txt`, listed by a `file-command` that sees files
/// created later.
fn tree_files(ctx: &mut TestContext) -> App {
    fs::create_dir_all(ctx.dir.join("a").join("b")).unwrap();
    fs::write(ctx.dir.join("a").join("z.txt"), "z contents\n").unwrap();
    fs::write(ctx.dir.join("a").join("y.txt"), "y contents\n").unwrap();
    fs::write(ctx.dir.join("a").join("b").join("c.txt"), "c contents\n").unwrap();
    fs::write(ctx.dir.join("top.txt"), "top contents\n").unwrap();
    // git's, as Windows has a `find` of its own, and in order, as find's is the directory's.
    init_with_file_command(ctx, "git ls-files --others a top.txt")
}

/// The tree, switched to from `a/z.txt` selected in the list.
fn tree_at_a(ctx: &mut TestContext, app: &mut App) -> FinderFrame {
    type_and_wait(ctx, app, ".a/z.txt", 1);
    ctx.update(app, keys("<ctrl+l>"));
    ctx.finder()
}

/// The tree's rows as drawn, indented, without the cursor's column.
fn tree_rows(finder: &FinderFrame) -> Vec<String> {
    finder
        .list
        .iter()
        .map(|row| {
            row.chars()
                .skip(1)
                .collect::<String>()
                .trim_end()
                .to_owned()
        })
        .collect()
}

/// Switching to the tree moves nothing: it is unfolded down to the file selected in the list,
/// with the cursor on it, directories before files.
#[test]
fn ctrl_l_shows_the_tree_unfolded_down_to_the_selected_file_with_the_cursor_on_it() {
    let mut ctx = setup_clone!();
    let mut app = tree_files(&mut ctx);

    let finder = tree_at_a(&mut ctx, &mut app);

    assert_eq!(
        tree_rows(&finder),
        ["a/", "  b/", "  y.txt", "  z.txt", "top.txt"]
    );
    assert_eq!(finder.selected().unwrap(), "z.txt");
    assert!(finder.state().tree);
}

/// right on a folded directory unfolds it where it is; on an unfolded one it goes to its first
/// entry; enter on a file opens the file view.
#[test]
fn right_unfolds_a_directory_in_place_and_enter_opens_a_file() {
    let mut ctx = setup_clone!();
    let mut app = tree_files(&mut ctx);
    tree_at_a(&mut ctx, &mut app);

    ctx.update(&mut app, keys("<up><up><right>"));
    let finder = ctx.finder();
    assert_eq!(
        tree_rows(&finder),
        ["a/", "  b/", "    c.txt", "  y.txt", "  z.txt", "top.txt"]
    );
    assert_eq!(finder.selected().unwrap(), "b/");

    ctx.update(&mut app, keys("<right>"));
    assert_eq!(ctx.finder().selected().unwrap(), "c.txt");

    ctx.update(&mut app, keys("<enter>"));
    assert!(!ctx.shows_finder(), "{}", ctx.redact_buffer());
    assert!(
        ctx.redact_buffer().contains("c contents"),
        "{}",
        ctx.redact_buffer()
    );
}

/// left on an unfolded directory folds it, and elsewhere goes to the directory above; at the top
/// it does nothing, as left never closes a finder.
#[test]
fn left_folds_a_directory_or_goes_to_the_one_above() {
    let mut ctx = setup_clone!();
    let mut app = tree_files(&mut ctx);
    tree_at_a(&mut ctx, &mut app);

    ctx.update(&mut app, keys("<left>"));
    let finder = ctx.finder();
    assert_eq!(finder.selected().unwrap(), "a/");
    assert_eq!(tree_rows(&finder).len(), 5);

    ctx.update(&mut app, keys("<left>"));
    let finder = ctx.finder();
    assert_eq!(tree_rows(&finder), ["a/", "top.txt"]);
    assert_eq!(finder.selected().unwrap(), "a/");

    ctx.update(&mut app, keys("<left>"));
    let finder = ctx.finder();
    assert_eq!(tree_rows(&finder), ["a/", "top.txt"]);
    assert!(ctx.shows_finder());
}

/// Switching back to the list puts its cursor on the file the tree's cursor is on.
#[test]
fn ctrl_l_back_puts_the_lists_cursor_on_the_file_selected_in_the_tree() {
    let mut ctx = setup_clone!();
    let mut app = tree_files(&mut ctx);
    type_and_wait(&mut ctx, &mut app, ".", 4);
    ctx.update(&mut app, keys("<ctrl+l>"));
    // To the top, a/ folded, then unfolded, and up from the end to y.txt, above z.txt and
    // top.txt, whether b/ is unfolded or not.
    ctx.update(&mut app, keys(&"<up>".repeat(6)));
    ctx.update(&mut app, keys("<left>"));
    assert_eq!(tree_rows(&ctx.finder()), ["a/", "top.txt"]);
    ctx.update(&mut app, keys("<right>"));
    ctx.update(&mut app, keys(&"<down>".repeat(6)));
    ctx.update(&mut app, keys("<up><up>"));
    assert_eq!(ctx.finder().selected().unwrap(), "y.txt");

    ctx.update(&mut app, keys("<ctrl+l>"));

    let finder = ctx.finder();
    assert!(!finder.state().tree);
    assert_eq!(finder.selected().unwrap(), "a/y.txt");
}

#[test]
fn ctrl_l_goes_back_to_the_list_with_its_filter() {
    let mut ctx = setup_clone!();
    let mut app = tree_files(&mut ctx);
    tree_at_a(&mut ctx, &mut app);

    ctx.update(&mut app, keys("<ctrl+l>"));

    let finder = ctx.finder();
    assert_eq!(finder.filter(), "a/z.txt");
    assert_eq!(finder.selected().unwrap(), "a/z.txt");
}

#[test]
fn a_key_that_edits_opens_the_editor_on_a_file_in_the_tree() {
    let mut ctx = setup_clone!();
    bind_files_key(&mut ctx, "alt+enter", "edit");
    let mut app = tree_files(&mut ctx);
    tree_at_a(&mut ctx, &mut app);

    ctx.update(&mut app, keys("<alt+enter>"));

    assert!(edited(&app), "{}", ctx.redact_buffer());
}

/// The tree's input row, without the box around it: what is typed, with the text cursor.
fn tree_input(ctx: &TestContext) -> String {
    ctx.finder().input.trim().to_owned()
}

/// In the tree, nothing typed, the input row is empty; typing starts a path from the tree's root,
/// which the row shows as it is typed.
#[test]
fn typing_in_the_tree_starts_a_path_from_the_trees_root() {
    let mut ctx = setup_clone!();
    let mut app = tree_files(&mut ctx);
    let before = tree_at_a(&mut ctx, &mut app);
    assert_eq!(before.input.trim(), "", "{before:#?}");

    ctx.update(&mut app, keys("zx"));

    let after = ctx.finder();
    assert_eq!(tree_rows(&after), tree_rows(&before));
    assert_eq!(tree_input(&ctx), "zx█");
}

/// A path typed is from the tree's root whatever is selected: moving the cursor keeps what is
/// typed as it is.
#[test]
fn moving_in_the_tree_keeps_a_path_typed_from_the_root() {
    let mut ctx = setup_clone!();
    let mut app = tree_files(&mut ctx);
    tree_at_a(&mut ctx, &mut app);

    ctx.update(&mut app, keys("new"));
    assert_eq!(tree_input(&ctx), "new█");

    ctx.update(&mut app, keys("<up><up>"));
    assert_eq!(ctx.finder().selected().unwrap(), "b/");
    assert_eq!(tree_input(&ctx), "new█");

    ctx.update(&mut app, keys("<down><down><down>"));
    assert_eq!(ctx.finder().selected().unwrap(), "top.txt");
    assert_eq!(tree_input(&ctx), "new█");
}

/// What is typed in the tree is edited with readline's keys, as every text input is.
#[test]
fn a_path_typed_in_the_tree_is_edited_with_readline_keys() {
    let mut ctx = setup_clone!();
    let mut app = tree_files(&mut ctx);
    tree_at_a(&mut ctx, &mut app);

    ctx.update(&mut app, keys("one two<ctrl+w>three<ctrl+a>X<ctrl+e>Y"));
    assert_eq!(tree_input(&ctx), "Xone threeY█");

    ctx.update(&mut app, keys("<alt+b><backspace>"));
    assert_eq!(tree_input(&ctx), "XonethreeY");

    ctx.update(&mut app, keys("<ctrl+a><ctrl+k>"));
    assert_eq!(tree_input(&ctx), "");
    assert!(ctx.shows_finder());
    assert!(ctx.finder().state().tree);
}

/// With a path typed, left and right move the text cursor, as in any text field, and fold
/// nothing; with nothing typed, they fold and unfold.
#[test]
fn left_and_right_move_the_text_cursor_in_a_path_typed_in_the_tree() {
    let mut ctx = setup_clone!();
    let mut app = tree_files(&mut ctx);
    let before = tree_at_a(&mut ctx, &mut app);

    ctx.update(&mut app, keys("ab<left>X<right>Y"));
    let finder = ctx.finder();
    assert_eq!(tree_input(&ctx), "aXbY█");
    assert_eq!(tree_rows(&finder), tree_rows(&before));
    assert_eq!(finder.selected().unwrap(), "z.txt");

    ctx.update(&mut app, keys("<ctrl+u><left>"));
    assert_eq!(ctx.finder().selected().unwrap(), "a/");
    ctx.update(&mut app, keys("<left>"));
    assert_eq!(tree_rows(&ctx.finder()), ["a/", "top.txt"]);
    ctx.update(&mut app, keys("<right>"));
    assert_eq!(tree_rows(&ctx.finder()), tree_rows(&before));
}

/// esc clears a path typed in the tree, and with nothing typed closes the finder.
#[test]
fn esc_clears_a_path_typed_in_the_tree_then_closes_the_finder() {
    let mut ctx = setup_clone!();
    let mut app = tree_files(&mut ctx);
    tree_at_a(&mut ctx, &mut app);

    ctx.update(&mut app, keys("new<esc>"));
    assert!(ctx.shows_finder());
    assert_eq!(tree_input(&ctx), "");
    assert_eq!(ctx.finder().selected().unwrap(), "z.txt");

    ctx.update(&mut app, keys("<esc>"));
    assert!(!ctx.shows_finder(), "{}", ctx.redact_buffer());
}

/// ctrl+l goes back to the list as it was, and drops a path typed in the tree.
#[test]
fn ctrl_l_drops_a_path_typed_in_the_tree() {
    let mut ctx = setup_clone!();
    let mut app = tree_files(&mut ctx);
    tree_at_a(&mut ctx, &mut app);

    ctx.update(&mut app, keys("new<ctrl+l>"));
    let finder = ctx.finder();
    assert!(!finder.state().tree);
    assert_eq!(finder.filter(), "a/z.txt");

    ctx.update(&mut app, keys("<ctrl+l>"));
    assert!(ctx.finder().state().tree);
    assert_eq!(tree_input(&ctx), "");
}

/// [`tree_files`] with `a/common-one.txt` and `a/common-two.txt` too.
fn tree_files_in_common(ctx: &mut TestContext) -> App {
    fs::create_dir_all(ctx.dir.join("a")).unwrap();
    fs::write(ctx.dir.join("a").join("common-one.txt"), "one\n").unwrap();
    fs::write(ctx.dir.join("a").join("common-two.txt"), "two\n").unwrap();
    tree_files(ctx)
}

/// tab completes a path typed in the tree from what is on disk: the one entry it starts, a
/// directory with its `/`.
#[test]
fn tab_completes_a_path_typed_in_the_tree_to_the_one_entry_it_starts() {
    let mut ctx = setup_clone!();
    let mut app = tree_files_in_common(&mut ctx);
    tree_at_a(&mut ctx, &mut app);

    ctx.update(&mut app, keys("a/y<tab>"));
    assert_eq!(tree_input(&ctx), "a/y.txt█");

    ctx.update(&mut app, keys("<ctrl+u>a/b<tab>"));
    assert_eq!(tree_input(&ctx), "a/b/█");

    ctx.update(&mut app, keys("<tab>"));
    assert_eq!(tree_input(&ctx), "a/b/c.txt█");
}

/// tab completes as much as the entries a path starts have in common, then goes through them,
/// round, and shift+tab goes back.
#[test]
fn tab_completes_what_entries_have_in_common_then_goes_through_them() {
    let mut ctx = setup_clone!();
    let mut app = tree_files_in_common(&mut ctx);
    tree_at_a(&mut ctx, &mut app);

    for (key, typed) in [
        ("a/c<tab>", "a/common-█"),
        ("<tab>", "a/common-one.txt█"),
        ("<tab>", "a/common-two.txt█"),
        ("<tab>", "a/common-one.txt█"),
        ("<shift+tab>", "a/common-two.txt█"),
        ("<shift+tab>", "a/common-one.txt█"),
    ] {
        ctx.update(&mut app, keys(key));
        assert_eq!(tree_input(&ctx), typed, "{key}");
    }
}

/// enter on a path typed that exists goes to it in the tree, unfolding the directories above it,
/// and clears what is typed.
#[test]
fn enter_on_a_path_typed_that_exists_goes_to_it_in_the_tree() {
    let mut ctx = setup_clone!();
    let mut app = tree_files(&mut ctx);
    tree_at_a(&mut ctx, &mut app);

    ctx.update(&mut app, keys("a/b/c.txt<enter>"));

    let finder = ctx.finder();
    assert!(ctx.shows_finder());
    assert_eq!(
        tree_rows(&finder),
        ["a/", "  b/", "    c.txt", "  y.txt", "  z.txt", "top.txt"]
    );
    assert_eq!(finder.selected().unwrap(), "c.txt");
    assert_eq!(tree_input(&ctx), "");
}

/// A path typed that exists but is not listed is shown, with its directory's entries on disk.
#[test]
fn enter_on_a_path_typed_that_is_not_listed_shows_it_in_the_tree() {
    let mut ctx = setup_clone!();
    fs::create_dir_all(ctx.dir.join("zz-other").join("deep")).unwrap();
    fs::write(ctx.dir.join("zz-other").join("deep").join("thing.txt"), "").unwrap();
    fs::write(ctx.dir.join("zz-other").join("deep").join("more.txt"), "").unwrap();
    let mut app = tree_files(&mut ctx);
    tree_at_a(&mut ctx, &mut app);

    // a/ folded, so that every row is shown, and on top.txt, at the top.
    ctx.update(&mut app, keys("<left><left><down>"));

    ctx.update(&mut app, keys("zz-other/deep/thing.txt<enter>"));

    let finder = ctx.finder();
    assert_eq!(
        tree_rows(&finder),
        [
            "a/",
            "zz-other/",
            "  deep/",
            "    more.txt",
            "    thing.txt",
            "top.txt"
        ]
    );
    assert_eq!(finder.selected().unwrap(), "thing.txt");
}

/// enter on a path typed that does not exist, and y, creates the file, and the directories it is
/// in, and opens it in the file view; coming back, the tree's cursor is on it.
#[test]
fn enter_on_a_new_path_typed_in_the_tree_creates_the_file_and_opens_it() {
    let mut ctx = setup_clone!();
    let mut app = tree_files(&mut ctx);
    tree_at_a(&mut ctx, &mut app);

    ctx.update(&mut app, keys("a/x/y/zz-new.txt<enter>y"));

    let path = ctx.dir.join("a").join("x").join("y").join("zz-new.txt");
    assert!(path.is_file());
    assert_eq!(fs::read_to_string(&path).unwrap(), "");
    assert!(!ctx.shows_finder(), "{}", ctx.redact_buffer());
    assert!(!edited(&app));

    ctx.update(&mut app, keys("<left>"));
    let finder = ctx.wait_for_finder(&mut app, |finder| {
        finder.selected().as_deref() == Some("zz-new.txt")
    });
    assert!(finder.state().tree);
    assert_eq!(tree_input(&ctx), "");
}

/// enter on a path typed that ends in `/` and does not exist, and y, creates that directory, and
/// the tree shows it, unfolded, with the cursor on it.
#[test]
fn enter_on_a_new_path_typed_with_a_trailing_slash_creates_a_directory() {
    let mut ctx = setup_clone!();
    let mut app = tree_files(&mut ctx);
    tree_at_a(&mut ctx, &mut app);

    // a/ folded, so that every row is shown, and on top.txt, at the top.
    ctx.update(&mut app, keys("<left><left><down>"));

    ctx.update(&mut app, keys("new-dir/sub/<enter>y"));

    assert!(ctx.dir.join("new-dir").join("sub").is_dir());
    let finder = ctx.finder();
    assert_eq!(tree_rows(&finder), ["a/", "new-dir/", "  sub/", "top.txt"]);
    assert_eq!(finder.selected().unwrap(), "sub/");
    assert_eq!(tree_input(&ctx), "");
}

/// A file that can't be created is not: the command log says why, and what is typed is kept.
#[cfg(unix)]
#[test]
fn a_path_typed_in_the_tree_that_cant_be_created_says_why() {
    use std::os::unix::fs::PermissionsExt;
    let mut ctx = setup_clone!();
    let mut app = tree_files(&mut ctx);
    tree_at_a(&mut ctx, &mut app);
    let dir = ctx.dir.join("a");
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).unwrap();
    let writable = fs::write(dir.join("probe"), "").is_ok();

    ctx.update(&mut app, keys("a/zz-new.txt<enter>y"));
    let screen = ctx.redact_buffer();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    if writable {
        // As root, which writes in any directory.
        return;
    }

    assert!(ctx.shows_finder(), "{screen}");
    assert!(screen.contains("Couldn't create a/zz-new.txt:"), "{screen}");
    assert_eq!(tree_input(&ctx), "a/zz-new.txt█");
}

/// A path typed is from the tree's root, not the selected directory: with a nested directory
/// selected, a name alone is created at the root.
#[test]
fn a_new_path_typed_with_a_nested_directory_selected_is_created_at_the_root() {
    let mut ctx = setup_clone!();
    let mut app = tree_files(&mut ctx);
    tree_at_a(&mut ctx, &mut app);
    ctx.update(&mut app, keys("<up><up>"));
    assert_eq!(ctx.finder().selected().unwrap(), "b/");

    ctx.update(&mut app, keys("zz-a.txt<enter>y"));

    assert!(ctx.dir.join("zz-a.txt").is_file());
    assert!(!ctx.dir.join("a").join("b").join("zz-a.txt").exists());
    assert!(!ctx.dir.join("a").join("zz-a.txt").exists());
}

/// enter on a path typed that does not exist asks before creating it, saying what it creates.
#[test]
fn enter_on_a_new_path_typed_in_the_tree_asks_before_creating_it() {
    let mut ctx = setup_clone!();
    let mut app = tree_files(&mut ctx);
    tree_at_a(&mut ctx, &mut app);

    ctx.update(&mut app, keys("a/zz-new.txt<enter>"));
    let screen = ctx.redact_buffer();
    assert!(screen.contains("Create a/zz-new.txt? [y/n]"), "{screen}");
    assert!(!ctx.dir.join("a").join("zz-new.txt").exists());
}

/// A directory to create is asked about as a directory.
#[test]
fn enter_on_a_new_directory_typed_in_the_tree_asks_before_creating_it() {
    let mut ctx = setup_clone!();
    let mut app = tree_files(&mut ctx);
    tree_at_a(&mut ctx, &mut app);

    ctx.update(&mut app, keys("new-dir/sub/<enter>"));
    let screen = ctx.redact_buffer();
    assert!(
        screen.contains("Create directory new-dir/sub/? [y/n]"),
        "{screen}"
    );
    assert!(!ctx.dir.join("new-dir").exists());
}

/// y to the question creates the file.
#[test]
fn y_creates_a_new_path_typed_in_the_tree() {
    let mut ctx = setup_clone!();
    let mut app = tree_files(&mut ctx);
    tree_at_a(&mut ctx, &mut app);

    ctx.update(&mut app, keys("a/zz-new.txt<enter>y"));

    assert!(ctx.dir.join("a").join("zz-new.txt").is_file());
}

/// n or esc to the question creates nothing, and keeps what is typed.
#[test]
fn n_or_esc_creates_nothing_and_keeps_the_path_typed_in_the_tree() {
    for answer in ["n", "<esc>"] {
        let mut ctx = setup_clone!();
        let mut app = tree_files(&mut ctx);
        tree_at_a(&mut ctx, &mut app);

        ctx.update(&mut app, keys(&format!("a/zz-new.txt<enter>{answer}")));

        assert!(!ctx.dir.join("a").join("zz-new.txt").exists(), "{answer}");
        assert!(ctx.shows_finder(), "{answer}: {}", ctx.redact_buffer());
        assert!(ctx.finder().state().tree, "{answer}");
        assert_eq!(tree_input(&ctx), "a/zz-new.txt█", "{answer}");
        let screen = ctx.redact_buffer();
        assert!(!screen.contains("[y/n]"), "{answer}: {screen}");
    }
}

/// enter on a path typed that exists goes to it without asking.
#[test]
fn enter_on_a_path_typed_that_exists_goes_to_it_without_asking() {
    let mut ctx = setup_clone!();
    let mut app = tree_files(&mut ctx);
    tree_at_a(&mut ctx, &mut app);

    ctx.update(&mut app, keys("a/y.txt<enter>"));

    assert_eq!(ctx.finder().selected().unwrap(), "y.txt");
    assert_eq!(tree_input(&ctx), "");
    for frame in ctx.frames() {
        assert!(!frame.contains("[y/n]"), "{frame}");
    }
}

/// tab completes a path typed from the tree's root whatever is selected.
#[test]
fn tab_completes_a_path_typed_in_the_tree_from_the_root_whatever_is_selected() {
    let mut ctx = setup_clone!();
    let mut app = tree_files(&mut ctx);
    tree_at_a(&mut ctx, &mut app);

    for (keys_typed, selected) in [
        ("", "z.txt"),
        ("<up><up>", "b/"),
        ("<down><down><down>", "top.txt"),
    ] {
        ctx.update(&mut app, keys(keys_typed));
        assert_eq!(ctx.finder().selected().unwrap(), selected);

        ctx.update(&mut app, keys("<ctrl+u>top<tab>"));
        assert_eq!(tree_input(&ctx), "top.txt█", "{selected}");

        ctx.update(&mut app, keys("<ctrl+u>a/b/<tab>"));
        assert_eq!(tree_input(&ctx), "a/b/c.txt█", "{selected}");
    }
}

/// Every frame that asks a question asks only `question`.
fn asked_only(ctx: &TestContext, question: &str) {
    let asked: Vec<&String> = ctx
        .frames()
        .iter()
        .filter(|f| f.contains("[y/n]"))
        .collect();
    assert!(!asked.is_empty(), "{}", ctx.redact_buffer());
    for frame in asked {
        assert!(frame.contains(question), "{frame}");
    }
}

/// A new file typed in directories that don't exist is created in them, made as `mkdir -p`
/// makes them, after the one question, and opened in the file view.
#[test]
fn a_new_file_typed_in_the_tree_is_created_with_its_missing_directories() {
    let mut ctx = setup_clone!();
    let mut app = tree_files(&mut ctx);
    tree_at_a(&mut ctx, &mut app);

    ctx.update(&mut app, keys("zz-x/zz-y/zz.txt<enter>y"));

    let path = ctx.dir.join("zz-x").join("zz-y").join("zz.txt");
    assert!(path.is_file(), "{}", ctx.redact_buffer());
    assert_eq!(fs::read_to_string(&path).unwrap(), "");
    assert!(!ctx.shows_finder(), "{}", ctx.redact_buffer());
    asked_only(&ctx, "Create zz-x/zz-y/zz.txt? [y/n]");
}

/// A new directory typed in a directory that doesn't exist is created with it, after the one
/// question.
#[test]
fn a_new_directory_typed_in_the_tree_is_created_with_its_missing_directories() {
    let mut ctx = setup_clone!();
    let mut app = tree_files(&mut ctx);
    tree_at_a(&mut ctx, &mut app);

    ctx.update(&mut app, keys("zz-p/zz-q/<enter>y"));

    assert!(ctx.dir.join("zz-p").join("zz-q").is_dir());
    assert!(ctx.shows_finder());
    asked_only(&ctx, "Create directory zz-p/zz-q/? [y/n]");
}

/// enter with nothing typed does what it did: on a directory, unfolds or folds it.
#[test]
fn enter_with_nothing_typed_in_the_tree_unfolds_a_directory() {
    let mut ctx = setup_clone!();
    let mut app = tree_files(&mut ctx);
    tree_at_a(&mut ctx, &mut app);

    ctx.update(&mut app, keys("<up><up><enter>"));
    assert_eq!(
        tree_rows(&ctx.finder()),
        ["a/", "  b/", "    c.txt", "  y.txt", "  z.txt", "top.txt"]
    );

    ctx.update(&mut app, keys("<enter>"));
    assert_eq!(
        tree_rows(&ctx.finder()),
        ["a/", "  b/", "  y.txt", "  z.txt", "top.txt"]
    );
}

/// A directory has no preview: its entries are in the tree.
#[test]
fn a_directorys_preview_is_empty() {
    let mut ctx = setup_clone!();
    let mut app = tree_files(&mut ctx);
    tree_at_a(&mut ctx, &mut app);
    wait_for_preview(&mut ctx, &mut app, "z contents");

    ctx.update(&mut app, keys("<up><up>"));
    settle(&mut ctx, &mut app);

    let finder = ctx.finder();
    assert!(finder.preview_text().trim().is_empty(), "{finder:#?}");
}

/// A directory in the list, as `git ls-files` lists a submodule, has no preview either, rather
/// than an error saying it cannot be read.
#[test]
fn a_directory_in_the_list_has_no_preview() {
    let mut ctx = setup_clone!();
    fs::create_dir_all(ctx.dir.join("zz-dir")).unwrap();
    fs::write(ctx.dir.join("zz-file.txt"), "zz-file contents\n").unwrap();
    let mut app = init_with_file_command(&mut ctx, "printf 'zz-file.txt\\nzz-dir\\n'");
    type_and_wait(&mut ctx, &mut app, ".zz-file", 1);
    wait_for_preview(&mut ctx, &mut app, "zz-file contents");

    let retyped = format!("{}zz-dir", "<backspace>".repeat(7));
    type_and_wait(&mut ctx, &mut app, &retyped, 1);
    settle(&mut ctx, &mut app);

    let finder = ctx.finder();
    assert_eq!(finder.selected().unwrap(), "zz-dir");
    assert!(finder.preview_text().trim().is_empty(), "{finder:#?}");
}

#[test]
fn returning_to_the_tree_from_a_file_finds_it_as_it_was() {
    let mut ctx = setup_clone!();
    let mut app = tree_files(&mut ctx);
    tree_at_a(&mut ctx, &mut app);
    ctx.update(&mut app, keys("<up><up><right>"));
    let before = ctx.finder();

    ctx.update(&mut app, keys("<down><enter>"));
    ctx.update(&mut app, keys("<left>"));

    let after = ctx.finder();
    assert_eq!(tree_rows(&after), tree_rows(&before));
    assert_eq!(after.selected().unwrap(), "c.txt");
}

/// `zz-top/dir/` and `zz-top/file.txt`, listed by `ls zz-top`, which lists the directory `dir`
/// by its name alone, without its entries: `dir/sub/deep.txt`, `dir/one.txt`, `dir/.hidden` and
/// `dir/.git/HEAD`.
fn listed_directory(ctx: &mut TestContext) -> App {
    directory_files(ctx);
    init_with_file_command(ctx, "ls zz-top")
}

/// The files of [`listed_directory`].
fn directory_files(ctx: &TestContext) {
    let dir = ctx.dir.join("zz-top").join("dir");
    fs::create_dir_all(dir.join("sub")).unwrap();
    fs::create_dir_all(dir.join(".git")).unwrap();
    fs::write(dir.join("sub").join("deep.txt"), "deep contents\n").unwrap();
    fs::write(dir.join("one.txt"), "one contents\n").unwrap();
    fs::write(dir.join(".hidden"), "hidden contents\n").unwrap();
    fs::write(dir.join(".git").join("HEAD"), "ref\n").unwrap();
    fs::write(ctx.dir.join("zz-top").join("file.txt"), "file contents\n").unwrap();
}

/// A directory the list lists, as `ls` lists one, is a directory in the tree, which unfolds to
/// show its entries on disk, hidden ones too but not `.git`, one level at a time; a file among
/// them opens as a listed one does.
#[test]
fn a_listed_directory_unfolds_in_the_tree_to_its_entries_on_disk() {
    let mut ctx = setup_clone!();
    let mut app = listed_directory(&mut ctx);
    type_and_wait(&mut ctx, &mut app, ".file.txt", 1);
    ctx.update(&mut app, keys("<ctrl+l>"));
    assert_eq!(
        tree_rows(&ctx.finder()),
        ["zz-top/", "  dir/", "  file.txt"]
    );

    ctx.update(&mut app, keys("<up><right>"));
    let finder = ctx.finder();
    assert_eq!(
        tree_rows(&finder),
        [
            "zz-top/",
            "  dir/",
            "    sub/",
            "    .hidden",
            "    one.txt",
            "  file.txt"
        ]
    );
    assert_eq!(finder.selected().unwrap(), "dir/");

    ctx.update(&mut app, keys("<down><right>"));
    // The list's six rows, which file.txt is below.
    assert_eq!(
        tree_rows(&ctx.finder()),
        [
            "zz-top/",
            "  dir/",
            "    sub/",
            "      deep.txt",
            "    .hidden",
            "    one.txt"
        ]
    );

    ctx.update(&mut app, keys("<down>"));
    let finder = wait_for_preview(&mut ctx, &mut app, "deep contents");
    assert_eq!(finder.selected().unwrap(), "deep.txt");

    ctx.update(&mut app, keys("<enter>"));
    assert!(!ctx.shows_finder(), "{}", ctx.redact_buffer());
    assert!(
        ctx.redact_buffer().contains("deep contents"),
        "{}",
        ctx.redact_buffer()
    );
}

/// enter on a directory in the list, which has no file to open, shows the tree unfolded at it,
/// with the cursor on it; ctrl+l goes back to it in the list.
#[test]
fn enter_on_a_directory_in_the_list_shows_the_tree_unfolded_at_it() {
    let mut ctx = setup_clone!();
    let mut app = listed_directory(&mut ctx);
    type_and_wait(&mut ctx, &mut app, ".dir", 1);
    assert_eq!(ctx.finder().selected().unwrap(), "zz-top/dir");

    ctx.update(&mut app, keys("<enter>"));

    let finder = ctx.finder();
    assert!(finder.state().tree, "{finder:#?}");
    assert_eq!(
        tree_rows(&finder),
        [
            "zz-top/",
            "  dir/",
            "    sub/",
            "    .hidden",
            "    one.txt",
            "  file.txt"
        ]
    );
    assert_eq!(finder.selected().unwrap(), "dir/");

    ctx.update(&mut app, keys("<ctrl+l>"));
    let finder = ctx.finder();
    assert!(!finder.state().tree);
    assert_eq!(finder.selected().unwrap(), "zz-top/dir");
}

/// A directory that has listed entries shows those alone, though it is listed too and has others
/// on disk.
#[test]
fn a_listed_directory_with_listed_entries_shows_only_those() {
    let mut ctx = setup_clone!();
    directory_files(&ctx);
    let mut app = init_with_file_command(&mut ctx, "printf 'zz-top/dir\\nzz-top/dir/one.txt\\n'");
    type_and_wait(&mut ctx, &mut app, ".one", 1);

    ctx.update(&mut app, keys("<ctrl+l>"));

    assert_eq!(
        tree_rows(&ctx.finder()),
        ["zz-top/", "  dir/", "    one.txt"]
    );
}

/// Unfolding a directory that can't be read shows nothing under it, and says why.
#[cfg(unix)]
#[test]
fn unfolding_a_directory_that_cant_be_read_says_why() {
    use std::os::unix::fs::PermissionsExt;
    let mut ctx = setup_clone!();
    let mut app = listed_directory(&mut ctx);
    let dir = ctx.dir.join("zz-top").join("dir");
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o000)).unwrap();
    let readable = fs::read_dir(&dir).is_ok();
    type_and_wait(&mut ctx, &mut app, ".file.txt", 1);
    ctx.update(&mut app, keys("<ctrl+l><up><right>"));
    let rows = tree_rows(&ctx.finder());
    let screen = ctx.redact_buffer();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
    if readable {
        // As root, which reads any directory.
        return;
    }

    assert_eq!(rows, ["zz-top/", "  dir/", "  file.txt"]);
    assert!(screen.contains("Couldn't read zz-top/dir/"), "{screen}");
}

/// The finder on top of the screen stack.
fn finder_of(app: &mut App) -> &mut crate::finder::Finder {
    app.state
        .screens
        .last_mut()
        .unwrap()
        .finder
        .as_deref_mut()
        .unwrap()
}

/// The finder over a held command that echoes its query, starting as `query`, selected, so that
/// what is typed first replaces it.
fn over_held_query(ctx: &mut TestContext, held: &Held, query: &str) -> App {
    let command = shell(&held.command(&["echo"])) + " {query}";
    ctx.config()
        .general
        .apps
        .get_mut("files")
        .unwrap()
        .insert("query".to_owned(), query.to_owned());
    let mut app = init_with_file_command(ctx, &command);
    ctx.update(&mut app, keys("."));
    app
}

#[test]
fn each_change_to_the_command_runs_it_again_and_kills_the_run_before() {
    let mut ctx = setup_clone!();
    let held = Held::new(&ctx.dir.parent().unwrap().join("held-files"));
    let mut app = over_held_query(&mut ctx, &held, "a");
    wait_for_runs(&mut ctx, &mut app, &held, 1);

    ctx.update(&mut app, keys("b"));
    wait_for_runs(&mut ctx, &mut app, &held, 2);
    ctx.update(&mut app, keys("c"));
    wait_for_runs(&mut ctx, &mut app, &held, 3);

    held.release();
    ctx.wait_for_finder(&mut app, |finder| finder.items() == ["bc"]);
    settle(&mut ctx, &mut app);
    let runs = held.runs();
    assert!(!runs[0].finished && !runs[1].finished, "{runs:#?}");
    assert!(runs[2].finished, "{runs:#?}");
}

/// A run that is superseded is killed with the processes it started.
#[cfg(unix)]
#[test]
fn a_superseded_run_is_killed_with_the_processes_it_started() {
    use std::os::unix::fs::PermissionsExt;
    let mut ctx = setup_clone!();
    let outside = ctx.dir.parent().unwrap().to_owned();
    let pids = outside.join("zz-pids");
    let source = outside.join("zz-source");
    fs::write(
        &source,
        format!(
            "#!/bin/sh\nsleep 30 &\necho $! >> '{}'\nwait\n",
            pids.display()
        ),
    )
    .unwrap();
    fs::set_permissions(&source, fs::Permissions::from_mode(0o755)).unwrap();
    ctx.config()
        .general
        .apps
        .get_mut("files")
        .unwrap()
        .insert("query".to_owned(), "a".to_owned());
    let mut app = init_with_file_command(&mut ctx, &format!("{} {{query}}", source.display()));
    let started = |ctx: &mut TestContext, app: &mut App, n: usize| -> Vec<i32> {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let pids: Vec<i32> = fs::read_to_string(&pids)
                .unwrap_or_default()
                .lines()
                .map(|pid| pid.parse().unwrap())
                .collect();
            if pids.len() >= n {
                return pids;
            }
            assert!(Instant::now() < deadline, "{}", ctx.redact_buffer());
            ctx.update(app, vec![crossterm::event::Event::FocusGained]);
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    let alive = |pid: i32| unsafe { libc::kill(pid, 0) } == 0;

    ctx.update(&mut app, keys("."));
    started(&mut ctx, &mut app, 1);
    ctx.update(&mut app, keys("b"));
    let pids = started(&mut ctx, &mut app, 2);

    let deadline = Instant::now() + Duration::from_secs(5);
    while alive(pids[0]) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(10));
    }
    let first_alive = alive(pids[0]);
    for pid in pids {
        unsafe { libc::kill(pid, libc::SIGKILL) };
    }
    assert!(!first_alive, "the first run's sleep is still running");
}

#[test]
fn rows_of_a_run_that_was_superseded_never_show() {
    let mut ctx = setup_clone!();
    let held = Held::new(&ctx.dir.parent().unwrap().join("held-files"));
    let mut app = over_held_query(&mut ctx, &held, "first");
    wait_for_runs(&mut ctx, &mut app, &held, 1);

    ctx.update(&mut app, keys("<ctrl+w>second"));
    wait_for_runs(&mut ctx, &mut app, &held, 2);
    held.release_run(&held.runs()[1]);
    ctx.wait_for_finder(&mut app, |finder| finder.items() == ["second"]);
    held.release_run(&held.runs()[0]);
    settle(&mut ctx, &mut app);

    for frame in ctx.frames() {
        if let Some(finder) = FinderFrame::parse(frame) {
            assert!(!finder.items().contains(&"first".to_owned()), "{frame}");
        }
    }
}

#[test]
fn rows_of_a_run_show_while_it_runs_filtered_by_the_filter() {
    let mut ctx = setup_clone!();
    let held = Held::new(&ctx.dir.parent().unwrap().join("held-files"));
    held.release();
    let mut app = over_held_query(&mut ctx, &held, "x");
    ctx.update(&mut app, keys("<tab>an<shift+tab>"));
    held.hold();
    held.print_first("apple\nbanana\n");

    ctx.update(&mut app, keys("y"));

    let finder = ctx.wait_for_finder(&mut app, |finder| finder.items() == ["banana"]);
    let runs = held.runs();
    assert!(!runs.last().unwrap().finished, "{runs:#?} {finder:#?}");
}

#[test]
fn typing_in_the_line_does_not_wait_for_its_command() {
    let mut ctx = setup_clone!();
    let held = Held::new(&ctx.dir.parent().unwrap().join("held-files"));
    let mut app = over_held_query(&mut ctx, &held, "x");

    for (n, c) in "abcde".chars().enumerate() {
        let started = Instant::now();
        ctx.update(&mut app, keys(&c.to_string()));
        assert!(started.elapsed() < Duration::from_secs(5), "waited at {n}");
        let line = ctx.finder().state().line.clone();
        let so_far: String = "abcde".chars().take(n + 1).collect();
        assert!(
            line.ends_with(&format!(" {so_far} | delta filter ")),
            "{line}"
        );
    }
}

#[test]
fn keys_that_arrive_together_run_the_command_once() {
    let mut ctx = setup_clone!();
    let held = Held::new(&ctx.dir.parent().unwrap().join("held-files"));
    let mut app = over_held_query(&mut ctx, &held, "x");
    wait_for_runs(&mut ctx, &mut app, &held, 1);

    ctx.update(&mut app, keys("abc"));
    wait_for_runs(&mut ctx, &mut app, &held, 2);
    settle(&mut ctx, &mut app);

    let runs = held.runs();
    assert_eq!(runs.len(), 2, "{runs:#?}");
    assert!(runs[1].args.ends_with("abc"), "{runs:#?}");
}

#[test]
fn keys_typed_within_the_debounce_run_the_command_once() {
    let mut ctx = setup_clone!();
    let held = Held::new(&ctx.dir.parent().unwrap().join("held-files"));
    let mut app = over_held_query(&mut ctx, &held, "x");
    wait_for_runs(&mut ctx, &mut app, &held, 1);
    finder_of(&mut app).app.debounce = Duration::from_secs(1);

    ctx.update(&mut app, keys("a"));
    // Long enough for a run started by `a` to have recorded itself, and well within the
    // debounce.
    std::thread::sleep(Duration::from_millis(300));
    settle(&mut ctx, &mut app);
    ctx.update(&mut app, keys("b"));
    wait_for_runs(&mut ctx, &mut app, &held, 2);
    std::thread::sleep(Duration::from_millis(1200));
    settle(&mut ctx, &mut app);

    let runs = held.runs();
    assert_eq!(runs.len(), 2, "{runs:#?}");
    assert!(runs[1].args.ends_with("ab"), "{runs:#?}");
}

#[test]
fn returning_to_the_finder_keeps_its_line() {
    let mut ctx = setup_clone!();
    fs::write(ctx.dir.join("x-one"), "one\n").unwrap();
    let mut app = init_with_file_command(&mut ctx, "printf '%s\\n' {query}");
    ctx.update(&mut app, keys("."));
    ctx.update(&mut app, keys("x-one"));
    ctx.wait_for_finder(&mut app, |finder| finder.items() == ["x-one"]);
    ctx.update(&mut app, keys("<tab><tab>one<shift+tab>"));
    let before = ctx.finder();
    assert_eq!(
        before.state().line,
        "printf '%s\\n' 'x-one' | delta filter one"
    );

    ctx.update(&mut app, keys("<enter><left>"));

    let after = ctx.finder();
    assert_eq!(after.input, before.input);
    assert_eq!(after.state(), before.state());
}

#[test]
fn a_command_that_fails_shows_its_error_in_the_list_and_the_finder_stays_usable() {
    let mut ctx = setup_clone!();
    let mut app = init_with_file_command(&mut ctx, "echo oops >&2; exit 3");

    ctx.update(&mut app, keys("."));
    let finder = ctx.wait_for_finder(&mut app, |finder| {
        finder.list.iter().any(|row| row.contains("oops"))
    });
    assert!(finder.selected().is_none(), "{finder:#?}");

    fs::write(ctx.dir.join("a.txt"), "a\n").unwrap();
    ctx.update(&mut app, keys("<ctrl+u>ls a.txt"));
    ctx.wait_for_finder(&mut app, |finder| finder.items() == ["a.txt"]);
}

/// A command that fails shows what it said as it said it: the command is on the line above.
#[test]
fn a_command_that_fails_shows_what_it_said_as_it_said_it() {
    let mut ctx = setup_clone!();
    let mut app = init_with_file_command(&mut ctx, "echo oops >&2; exit 3");

    ctx.update(&mut app, keys("."));
    let finder = ctx.wait_for_finder(&mut app, |finder| {
        finder.list.iter().any(|row| row.contains("oops"))
    });
    let row = finder.list.iter().find(|row| row.contains("oops")).unwrap();
    assert_eq!(
        row.trim_start_matches(['▌', ' ']).trim_end(),
        "oops",
        "{finder:#?}"
    );
}

/// enter on a row that isn't a path, as `ls -l` prints, says it can't open a file.
#[test]
fn enter_on_a_row_that_is_not_a_path_says_so() {
    let mut ctx = setup_clone!();
    two_files(&ctx);
    let mut app = init_with_file_command(&mut ctx, "ls -l zz-one.txt");
    ctx.update(&mut app, keys("."));
    ctx.wait_for_finder(&mut app, |finder| finder.items().len() == 1);

    ctx.update(&mut app, keys("<enter>"));

    let screen = ctx.redact_buffer();
    assert!(
        screen.contains("Cannot open file: this row's output format is not recognized"),
        "{screen}"
    );
}

/// A path or command wider than the terminal is cut, so that each of the finder's rows stays one
/// row.
#[test]
fn rows_wider_than_the_terminal_are_cut() {
    let mut ctx = setup_clone!();
    let long = "d/".repeat(60) + "file.txt";
    let command = format!("printf '{long}\\nshort.txt\\n'");
    let mut app = init_with_file_command(&mut ctx, &command);

    let finder = type_and_wait(&mut ctx, &mut app, ".", 2);

    assert_eq!(finder.items().len(), 2, "{finder:#?}");
    assert!(finder.items()[1] == "short.txt", "{finder:#?}");
    assert!(finder.input.chars().count() <= 80, "{finder:#?}");
}

#[test]
fn enter_opens_a_file_whose_name_has_a_space() {
    let mut ctx = setup_clone!();
    fs::write(ctx.dir.join("zz a b.txt"), "spaced contents\n").unwrap();
    let mut app = init_with_file_command(&mut ctx, "printf '%s\\n' 'zz a b.txt'");
    type_and_wait(&mut ctx, &mut app, ".", 1);

    ctx.update(&mut app, keys("<enter>"));

    let screen = ctx.redact_buffer();
    assert!(!ctx.shows_finder(), "{screen}");
    assert!(screen.contains("spaced contents"), "{screen}");
}

#[cfg(unix)]
#[test]
fn a_key_that_alt_edits_opens_the_file_in_the_alt_editor() {
    let mut ctx = setup_clone!();
    bind_files_key(&mut ctx, "alt+enter", "alt-edit");
    two_files(&ctx);
    super::finder_search::with_recording_alt_editor(&mut ctx);
    let mut app = init_with_fake_cat(&mut ctx);
    type_and_wait(&mut ctx, &mut app, ".zz-two", 1);

    ctx.update(&mut app, keys("<alt+enter>"));

    assert_eq!(
        super::finder_search::wait_for_opened(&mut ctx, &mut app),
        "zz-two.txt\n"
    );
}

/// tab moves the text cursor between the line's tab stops, and never moves the list's cursor.
#[test]
fn tab_does_not_move_the_finders_cursor() {
    let mut ctx = setup_clone!();
    two_files(&ctx);
    let mut app = init_with_fake_cat(&mut ctx);
    let finder = type_and_wait(&mut ctx, &mut app, ".zz-", 2);
    let selected = finder.selected();

    ctx.update(&mut app, keys("<tab>"));

    assert_eq!(ctx.finder().selected(), selected);
}

/// Within what is typed, left and right move the text cursor.
#[test]
fn left_and_right_move_the_text_cursor_within_what_is_typed() {
    let mut ctx = setup_clone!();
    let mut app = init_with_fake_cat(&mut ctx);

    ctx.update(&mut app, keys(".ac<left>b<left><left><right>X"));

    assert!(ctx.shows_finder(), "{}", ctx.redact_buffer());
    assert_eq!(ctx.finder().filter(), "aXbc");
}

/// enter opens the selected file in the file view, with a filter typed as without.
#[test]
fn enter_opens_the_file_view() {
    let mut ctx = setup_clone!();
    two_files(&ctx);
    let mut app = init_with_fake_cat(&mut ctx);
    type_and_wait(&mut ctx, &mut app, ".zz-two", 1);

    ctx.update(&mut app, keys("<enter>"));

    assert!(!ctx.shows_finder(), "{}", ctx.redact_buffer());
    assert!(!edited(&app), "{}", ctx.redact_buffer());
    assert!(
        ctx.redact_buffer().contains("two contents"),
        "{}",
        ctx.redact_buffer()
    );
}

/// right only moves the text cursor, and at the end of the text does nothing: it never opens the
/// item, with text typed or without.
#[test]
fn right_never_opens_the_item() {
    let mut ctx = setup_clone!();
    two_files(&ctx);
    let mut app = init_with_file_command(&mut ctx, "printf 'zz-two.txt\\n'");
    type_and_wait(&mut ctx, &mut app, ".zz-two", 1);

    ctx.update(&mut app, keys("<left><right><right><right>"));
    assert!(ctx.shows_finder(), "{}", ctx.redact_buffer());
    assert_eq!(ctx.finder().filter(), "zz-two");

    ctx.update(&mut app, keys("<ctrl+u>"));
    ctx.wait_for_finder(&mut app, |finder| finder.matched() == 1);
    ctx.update(&mut app, keys("<right>"));
    assert!(ctx.shows_finder(), "{}", ctx.redact_buffer());
}

/// Moving the text cursor, by a character or a word, does not run the line's command again: only
/// a change to the line does.
#[test]
fn moving_the_text_cursor_does_not_run_the_command_again() {
    let mut ctx = setup_clone!();
    let held = Held::new(&ctx.dir.parent().unwrap().join("held-files"));
    held.release();
    let mut app = over_held_query(&mut ctx, &held, "a");
    wait_for_runs(&mut ctx, &mut app, &held, 1);
    ctx.update(&mut app, keys("<space>bc"));
    wait_for_runs(&mut ctx, &mut app, &held, 2);
    settle(&mut ctx, &mut app);
    let runs = held.runs().len();

    ctx.update(
        &mut app,
        keys("<alt+left><alt+b><left><alt+right><alt+f><ctrl+a><ctrl+e>"),
    );
    std::thread::sleep(Duration::from_millis(300));
    settle(&mut ctx, &mut app);

    assert_eq!(held.runs().len(), runs, "{:#?}", held.runs());
}

/// alt+left and alt+right move the text cursor by a word.
#[test]
fn alt_left_and_alt_right_move_the_text_cursor_by_a_word() {
    let mut ctx = setup_clone!();
    let mut app = init_with_fake_cat(&mut ctx);

    ctx.update(
        &mut app,
        keys(".ab cd<alt+left>X<alt+left><alt+left><alt+right>Y"),
    );

    assert_eq!(ctx.finder().filter(), "abY Xcd");
}

/// The preview takes the same rows whatever it shows, so the input row stays where it is as the
/// cursor moves.
#[test]
fn the_input_row_stays_put_as_the_cursor_moves_through_the_tree() {
    let mut ctx = setup_clone!();
    let mut app = tree_files(&mut ctx);
    tree_at_a(&mut ctx, &mut app);
    let drawn = ctx.frames().len();

    for _ in 0..4 {
        ctx.update(&mut app, keys("<up>"));
        settle(&mut ctx, &mut app);
    }

    let rows: std::collections::BTreeSet<usize> = ctx.frames()[drawn..]
        .iter()
        .filter_map(|frame| FinderFrame::parse(frame))
        .map(|finder| finder.preview.len())
        .collect();
    assert_eq!(rows.len(), 1, "{rows:?}");
}

/// A run of the command again shows the rows listed before until it lists rows of its own, so
/// that the list does not empty and fill again as a query is typed.
#[test]
fn the_list_shows_what_it_listed_until_a_new_run_lists_something() {
    let mut ctx = setup_clone!();
    let held = Held::new(&ctx.dir.parent().unwrap().join("held-files"));
    held.release();
    let mut app = over_held_query(&mut ctx, &held, "old");
    ctx.wait_for_finder(&mut app, |finder| finder.items() == ["old"]);
    held.hold();
    let drawn = ctx.frames().len();

    ctx.update(&mut app, keys("<ctrl+w>new"));
    wait_for_runs(&mut ctx, &mut app, &held, 2);
    settle(&mut ctx, &mut app);
    held.release();
    ctx.wait_for_finder(&mut app, |finder| finder.items() == ["new"]);

    for frame in &ctx.frames()[drawn..] {
        if let Some(finder) = FinderFrame::parse(frame) {
            assert!(!finder.items().is_empty(), "{frame}");
        }
    }
}

/// A finder over `item-00` to `item-29` in a terminal tall enough for a list of 12 rows.
fn thirty_items(test: &str) -> (TestContext, App) {
    let mut ctx = TestContext::setup_clone_sized(test, (80, 40));
    let names: Vec<String> = (0..30).map(|n| format!("item-{n:02}")).collect();
    let mut app = init_with_file_command(&mut ctx, &format!("printf '%s\\n' {}", names.join(" ")));
    type_and_wait(&mut ctx, &mut app, ".", 30);
    (ctx, app)
}

/// The item on the list's first row.
fn top(ctx: &TestContext) -> String {
    ctx.finder().items()[0].clone()
}

/// As in fzf, the list scrolls only when the cursor comes within 3 rows of its bottom, and
/// then a row at a time.
#[test]
fn the_list_scrolls_only_near_its_bottom_a_row_at_a_time() {
    let (mut ctx, mut app) = thirty_items(function_name!());
    assert_eq!(ctx.finder().list.len(), 12);

    ctx.update(&mut app, keys(&"<down>".repeat(8)));
    assert_eq!(ctx.finder().selected().unwrap(), "item-08");
    assert_eq!(top(&ctx), "item-00");

    ctx.update(&mut app, keys("<down>"));
    assert_eq!(top(&ctx), "item-01");
    ctx.update(&mut app, keys("<down>"));
    assert_eq!(top(&ctx), "item-02");
}

/// Moving back up, the list stays until the cursor comes within 3 rows of its top.
#[test]
fn moving_up_the_list_scrolls_only_near_its_top() {
    let (mut ctx, mut app) = thirty_items(function_name!());
    ctx.update(&mut app, keys(&"<down>".repeat(10)));
    assert_eq!(top(&ctx), "item-02");

    ctx.update(&mut app, keys(&"<up>".repeat(5)));
    assert_eq!(ctx.finder().selected().unwrap(), "item-05");
    assert_eq!(top(&ctx), "item-02");

    ctx.update(&mut app, keys("<up>"));
    assert_eq!(top(&ctx), "item-01");
}

/// The cursor stops at the ends of the list, and at the end the list is full.
#[test]
fn the_cursor_stops_at_the_ends_of_the_list() {
    let (mut ctx, mut app) = thirty_items(function_name!());

    ctx.update(&mut app, keys("<up>"));
    assert_eq!(ctx.finder().selected().unwrap(), "item-00");

    ctx.update(&mut app, keys(&"<down>".repeat(40)));
    let finder = ctx.finder();
    assert_eq!(finder.selected().unwrap(), "item-29");
    assert_eq!(finder.list.len(), 12);
    assert_eq!(finder.items()[11], "item-29");
}

/// pagedown moves the cursor down a page of the list, its rows less one, as in fzf, and the list
/// scrolls as it does when the cursor moves; the cursor stops at the list's end.
#[test]
fn pagedown_moves_the_cursor_a_page_down_the_list() {
    let (mut ctx, mut app) = thirty_items(function_name!());

    ctx.update(&mut app, keys("<pagedown>"));
    assert_eq!(ctx.finder().selected().unwrap(), "item-11");
    assert_eq!(top(&ctx), "item-03");

    ctx.update(&mut app, keys("<pagedown>"));
    assert_eq!(ctx.finder().selected().unwrap(), "item-22");
    assert_eq!(top(&ctx), "item-14");

    ctx.update(&mut app, keys("<pagedown>"));
    let finder = ctx.finder();
    assert_eq!(finder.selected().unwrap(), "item-29");
    assert_eq!(finder.items()[11], "item-29");
}

/// pageup moves the cursor up a page of the list, its rows less one, and stops at its start.
#[test]
fn pageup_moves_the_cursor_a_page_up_the_list() {
    let (mut ctx, mut app) = thirty_items(function_name!());
    ctx.update(&mut app, keys(&"<down>".repeat(29)));
    assert_eq!(top(&ctx), "item-18");

    ctx.update(&mut app, keys("<pageup>"));
    assert_eq!(ctx.finder().selected().unwrap(), "item-18");
    assert_eq!(top(&ctx), "item-15");

    ctx.update(&mut app, keys("<pageup><pageup>"));
    assert_eq!(ctx.finder().selected().unwrap(), "item-00");
    assert_eq!(top(&ctx), "item-00");
}

/// In the tree, pagedown and pageup move the cursor a page of the tree's rows, less one.
#[test]
fn pagedown_and_pageup_move_the_cursor_a_page_of_the_tree() {
    let mut ctx = TestContext::setup_clone_sized(function_name!(), (80, 40));
    let names: Vec<String> = (0..30).map(|n| format!("item-{n:02}")).collect();
    for name in &names {
        fs::write(ctx.dir.join(name), "").unwrap();
    }
    let mut app = init_with_file_command(&mut ctx, &format!("printf '%s\\n' {}", names.join(" ")));
    type_and_wait(&mut ctx, &mut app, ".item", 30);
    ctx.update(&mut app, keys("<ctrl+l>"));
    assert!(ctx.finder().state().tree);
    assert_eq!(ctx.finder().selected().unwrap(), "item-00");

    ctx.update(&mut app, keys("<pagedown>"));
    assert_eq!(ctx.finder().selected().unwrap(), "item-11");
    assert_eq!(top(&ctx).trim(), "item-03");

    ctx.update(&mut app, keys("<pagedown><pagedown>"));
    assert_eq!(ctx.finder().selected().unwrap(), "item-29");

    ctx.update(&mut app, keys("<pageup>"));
    assert_eq!(ctx.finder().selected().unwrap(), "item-18");
    ctx.update(&mut app, keys("<pageup><pageup>"));
    assert_eq!(ctx.finder().selected().unwrap(), "item-00");
}

/// A turn of the mouse wheel at row `row` of the screen.
fn wheel(down: bool, row: u16) -> Vec<crossterm::event::Event> {
    use crossterm::event::{Event, KeyModifiers, MouseEvent, MouseEventKind};
    vec![Event::Mouse(MouseEvent {
        kind: if down {
            MouseEventKind::ScrollDown
        } else {
            MouseEventKind::ScrollUp
        },
        column: 10,
        row,
        modifiers: KeyModifiers::NONE,
    })]
}

/// With mouse support, the wheel over the preview scrolls it.
#[test]
fn the_mouse_wheel_scrolls_the_preview() {
    let mut ctx = setup_clone!();
    let lines: String = (1..=60).map(|n| format!("line {n:02}\n")).collect();
    fs::write(ctx.dir.join("zz-long.txt"), lines).unwrap();
    ctx.config().general.mouse_support = true;
    let mut app = init_with_fake_cat(&mut ctx);
    type_and_wait(&mut ctx, &mut app, ".zz-long", 1);
    wait_for_preview(&mut ctx, &mut app, "line 01");

    ctx.update(&mut app, wheel(true, 3));

    let preview = ctx.finder().preview_text();
    assert!(!preview.contains("line 01"), "{preview}");
    ctx.update(&mut app, wheel(false, 3));
    let preview = ctx.finder().preview_text();
    assert!(preview.contains("line 01"), "{preview}");
}

/// With mouse support, the wheel over the list moves the cursor, as in fzf.
#[test]
fn the_mouse_wheel_over_the_list_moves_the_cursor() {
    let mut ctx = setup_clone!();
    two_files(&ctx);
    ctx.config().general.mouse_support = true;
    let mut app = init_with_fake_cat(&mut ctx);
    let finder = type_and_wait(&mut ctx, &mut app, ".zz-", 2);
    let first = finder.selected().unwrap();

    // The list's rows are the last of the screen's 20.
    ctx.update(&mut app, wheel(true, 18));

    let selected = ctx.finder().selected().unwrap();
    assert_ne!(selected, first);
    ctx.update(&mut app, wheel(false, 18));
    assert_eq!(ctx.finder().selected().unwrap(), first);
}

/// What the filter matches, as fzf does: each term fuzzily by default; with `finder-exact`, each
/// term as it is written, unless it starts with `'`, which makes it fuzzy, as `fzf --exact` does.
#[test]
fn finder_exact_matches_each_term_as_it_is_written() {
    // What is typed, as the shell reads it: `'` is in quotes to be part of a term.
    for (exact, typed, filter, matched) in [
        (false, "or.rs", "or.rs", 2),
        (true, "or.rs", "or.rs", 1),
        (true, "\"'or.rs\"", "'or.rs", 2),
        (true, "ops rev", "ops rev", 1),
    ] {
        let mut ctx = TestContext::setup_clone(&format!("finder_exact_{exact}_{filter}"));
        ctx.config().general.finder_exact = exact;
        let mut app =
            init_with_file_command(&mut ctx, "printf '%s\\n' src/error.rs src/ops/revert.rs");
        type_and_wait(&mut ctx, &mut app, ".", 2);

        ctx.update(&mut app, keys(typed));

        let finder = ctx.wait_for_finder(&mut app, |finder| finder.filter() == filter);
        settle(&mut ctx, &mut app);
        assert_eq!(
            ctx.finder().matched(),
            matched,
            "exact {exact}, {filter}: {finder:#?}"
        );
    }
}

/// A letter the user binds to going back, as `h` in vim, is typed in a finder, as every letter
/// is: only left goes back, and in a finder it moves the text cursor.
#[test]
fn a_letter_bound_to_going_back_is_typed_in_a_finder() {
    let mut ctx = setup_clone!();
    two_files(&ctx);
    ctx.config().bindings =
        crate::config::configured("", "[delta]\n\tbind = root.fold-or-back h\n").bindings;
    let mut app = init_with_file_command(&mut ctx, "ls zz-*");
    type_and_wait(&mut ctx, &mut app, ".", 2);

    ctx.update(&mut app, keys("h"));

    assert!(ctx.shows_finder(), "{}", ctx.redact_buffer());
    let state = super::helpers::finder::FinderState::of(&app).unwrap();
    assert_eq!(state.filter, "h");
}
