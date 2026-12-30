//! search, the app on `,`: a grep command's rows as delta draws them, each going to its
//! file at its line.

use super::helpers::pipeline_app::PipelineAppFrame;
use super::*;
use crate::app::App;
use crate::cmd_log::CmdLogEntry;

/// `zz-a.txt`, whose second line has `zzneedle` in it, and `zz-b.txt`, whose first does.
pub(super) fn needles(ctx: &TestContext) {
    fs::write(
        ctx.dir.join("zz-a.txt"),
        "first line\nthe zzneedle line\nlast line\n",
    )
    .unwrap();
    fs::write(ctx.dir.join("zz-b.txt"), "zzneedle again\n").unwrap();
}

/// The app, with search's source `source` in place of the default, which depends on whether rg
/// is installed.
pub(super) fn init_with_source(ctx: &mut TestContext, source: &str) -> App {
    ctx.config()
        .general
        .apps
        .get_mut("search")
        .unwrap()
        .insert("pipeline".to_owned(), source.to_owned());
    ctx.init_app()
}

/// The app, searching with `git grep`.
fn init_with_git_grep(ctx: &mut TestContext) -> App {
    init_with_source(ctx, "git grep -n --untracked {query}")
}

/// `ctx` with search's `key` doing `target`, `edit` or `alt-edit`, to the selected row's file
/// at its line, as no key does by default.
fn bind_search_key(ctx: &mut TestContext, key: &str, target: &str) {
    ctx.config()
        .general
        .apps
        .get_mut("search")
        .unwrap()
        .insert(key.to_owned(), format!("{target} {{file}} {{line}}"));
}

/// Search for `pattern`, and update until `matched` rows match.
fn search(ctx: &mut TestContext, app: &mut App, pattern: &str, matched: usize) -> PipelineAppFrame {
    ctx.update(app, keys(&format!(",{pattern}")));
    ctx.wait_for_pipeline_app(app, |pipeline_app| pipeline_app.matched() == matched)
}

/// The word of the pipeline app's line in place of search's `{query}`: its command's last.
fn query(pipeline_app: &PipelineAppFrame) -> String {
    crate::pipeline_app::line::parse(&pipeline_app.state().line)
        .unwrap()
        .words
        .and_then(|words| words.last().map(|word| word.value.clone()))
        .unwrap_or_default()
}

/// `rows` without the spaces delta puts between a row's line number and its text.
pub(super) fn rows(rows: Vec<String>) -> Vec<String> {
    rows.into_iter()
        .map(|row| row.replace(":  ", ":"))
        .collect()
}

/// The arguments of the editor run, as `GITU_SHOW_EDITOR=true` runs it.
fn editor_args(app: &App) -> Option<String> {
    app.state
        .current_cmd_log
        .entries
        .iter()
        .find_map(|entry| match &*entry.read().unwrap() {
            CmdLogEntry::Cmd { args, .. }
                if args.trim_start_matches("cmd /C ").starts_with("true ") =>
            {
                Some(args.to_string())
            }
            _ => None,
        })
}

/// right moves the text cursor back after left: into the query, so that what is typed then goes
/// into the query.
#[test]
fn right_moves_the_text_cursor_back_after_left() {
    let mut ctx = setup_clone!();
    let mut app = init_with_git_grep(&mut ctx);
    ctx.update(&mut app, keys(","));

    ctx.update(&mut app, keys("<left><right>x"));

    assert!(ctx.shows_pipeline_app(), "{}", ctx.redact_buffer());
    assert_eq!(
        ctx.pipeline_app().state().line,
        "git grep -n --untracked .x | delta filter "
    );
}

/// Search opens with `.` as its query, listing every line, the query selected so that what is
/// typed first replaces it.
#[test]
fn search_opens_with_dot_as_its_query_selected() {
    let mut ctx = setup_clone!();
    needles(&ctx);
    let mut app = init_with_git_grep(&mut ctx);

    ctx.update(&mut app, keys(","));
    let pipeline_app =
        ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.matched() > 2);
    assert_eq!(query(&pipeline_app), ".");

    ctx.update(&mut app, keys("zzneedle"));
    let pipeline_app =
        ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.matched() == 2);
    assert_eq!(query(&pipeline_app), "zzneedle");
}

/// Moving the text cursor first keeps the starting query, unselected; backspace first clears it.
#[test]
fn moving_first_keeps_the_starting_query_and_backspace_first_clears_it() {
    let mut ctx = setup_clone!();
    let mut app = init_with_git_grep(&mut ctx);

    ctx.update(&mut app, keys(",<left>x"));
    assert_eq!(query(&ctx.pipeline_app()), "x.");

    ctx.update(&mut app, keys("<esc>,<backspace>"));
    assert_eq!(
        ctx.pipeline_app().state().line,
        "git grep -n --untracked  | delta filter "
    );
}

/// tab, and only tab, moves the text cursor to the filter: ctrl+s is not a pipeline app's key.
#[test]
fn ctrl_s_does_not_move_the_text_cursor() {
    let mut ctx = setup_clone!();
    let mut app = init_with_git_grep(&mut ctx);
    ctx.update(&mut app, keys(","));
    let before = ctx.pipeline_app().state().clone();

    ctx.update(&mut app, keys("<ctrl+s>"));

    assert_eq!(ctx.pipeline_app().state().position, before.position);
    assert_eq!(ctx.pipeline_app().state().line, before.line);
}

/// `,` opens search live, with its command, `.` as its query, and an empty filter.
#[test]
fn comma_opens_search_live() {
    let mut ctx = setup_clone!();
    let mut app = init_with_git_grep(&mut ctx);

    ctx.update(&mut app, keys(","));

    let pipeline_app = ctx.pipeline_app();
    assert_eq!(
        pipeline_app.state().line,
        "git grep -n --untracked . | delta filter "
    );
    assert!(pipeline_app.state().live, "{pipeline_app:#?}");
}

#[test]
fn typing_a_pattern_lists_its_matches_with_the_first_previewed_at_its_line() {
    let mut ctx = setup_clone!();
    needles(&ctx);
    let mut app = init_with_git_grep(&mut ctx);

    search(&mut ctx, &mut app, "zzneedle", 2);

    let pipeline_app = ctx.wait_for_pipeline_app(&mut app, |pipeline_app| {
        pipeline_app.preview_text().contains("the zzneedle line")
    });
    assert_eq!(
        rows(pipeline_app.items()),
        ["zz-a.txt:2:the zzneedle line", "zz-b.txt:1:zzneedle again"]
    );
    let cursor = pipeline_app
        .preview
        .iter()
        .find(|row| row.starts_with('▌'))
        .unwrap_or_else(|| panic!("{pipeline_app:#?}"));
    assert!(cursor.contains("the zzneedle line"), "{pipeline_app:#?}");
}

/// The rows are delta's: the search command runs as delta's own subcommand, which knows what
/// the command is, and draws its rows in their colors.
#[test]
fn rows_are_drawn_by_delta_in_its_colors() {
    let mut ctx = setup_clone!();
    needles(&ctx);
    let mut app = init_with_git_grep(&mut ctx);

    search(&mut ctx, &mut app, "again", 1);

    let crate::term::TermBackend::Test { buffer, .. } = &ctx.term else {
        unreachable!();
    };
    let width = buffer.width as usize;
    let y = buffer
        .cells
        .chunks(width)
        .position(|row| {
            row.iter()
                .map(|cell| cell.symbol.as_str())
                .collect::<String>()
                .contains("zz-b.txt:1:")
        })
        .unwrap_or_else(|| panic!("{}", ctx.redact_buffer()));
    // The cell after the cursor's bar, the first of the path.
    assert_eq!(
        format!("{:?}", buffer.cells[y * width + 1].fg),
        "Indexed(5)"
    );
}

/// An item's file and line are those delta's record on its row gives, not what its text says.
#[test]
fn an_items_file_and_line_come_from_the_record_on_its_row() {
    let mut ctx = setup_clone!();
    needles(&ctx);
    ctx.config().general.diff_renderer.grep_command = vec![
        "sh".into(),
        "-c".into(),
        r"printf '\033]1717;1;c;2;;zz-a.txt\033\\elsewhere:9:text\n'".into(),
        "fake-delta".into(),
    ];
    let mut app = init_with_git_grep(&mut ctx);
    search(&mut ctx, &mut app, "x", 1);

    ctx.update(&mut app, keys("<enter>"));

    assert!(
        cursor_row(&ctx).contains("the zzneedle line"),
        "{}",
        ctx.redact_buffer()
    );
}

/// The row the cursor is on.
pub(super) fn cursor_row(ctx: &TestContext) -> String {
    let screen = ctx.redact_buffer();
    screen
        .lines()
        .find(|line| line.starts_with('▌'))
        .unwrap_or_else(|| panic!("no cursor:\n{screen}"))
        .to_owned()
}

#[test]
fn enter_opens_the_file_view_at_the_line() {
    let mut ctx = setup_clone!();
    needles(&ctx);
    let mut app = init_with_git_grep(&mut ctx);
    search(&mut ctx, &mut app, "zzneedle", 2);

    ctx.update(&mut app, keys("<enter>"));

    assert!(app.state.screens.last().unwrap().pipeline_app.is_none());
    assert!(
        cursor_row(&ctx).contains("the zzneedle line"),
        "{}",
        ctx.redact_buffer()
    );
}

#[test]
fn a_key_that_edits_opens_the_editor_at_the_line() {
    let mut ctx = setup_clone!();
    bind_search_key(&mut ctx, "alt+enter", "edit");
    needles(&ctx);
    let mut app = init_with_git_grep(&mut ctx);
    search(&mut ctx, &mut app, "zzneedle", 2);

    ctx.update(&mut app, keys("<alt+enter>"));

    let args = editor_args(&app).unwrap_or_else(|| panic!("{}", ctx.redact_buffer()));
    assert!(args.contains("zz-a.txt"), "{args}");
    assert!(args.contains('2'), "{args}");
}

#[test]
fn the_filter_filters_the_results() {
    let mut ctx = setup_clone!();
    needles(&ctx);
    let mut app = init_with_git_grep(&mut ctx);
    search(&mut ctx, &mut app, "zzneedle", 2);

    ctx.update(&mut app, keys("<tab>zz-b"));

    let pipeline_app =
        ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.matched() == 1);
    assert_eq!(rows(pipeline_app.items()), ["zz-b.txt:1:zzneedle again"]);
    assert_eq!(query(&pipeline_app), "zzneedle", "{pipeline_app:#?}");
}

/// A command delta does not draw, such as `fd`, lists rows without records: a row that is a
/// file's path goes to that file.
#[test]
fn a_row_without_a_record_that_is_a_path_goes_to_that_file() {
    let mut ctx = setup_clone!();
    needles(&ctx);
    let mut app = init_with_source(&mut ctx, "printf '%s\\n' zz-b.txt {query}");
    search(&mut ctx, &mut app, "x", 2);

    ctx.update(&mut app, keys("<enter>"));

    assert!(app.state.screens.last().unwrap().pipeline_app.is_none());
    assert!(
        ctx.redact_buffer().contains("zzneedle again"),
        "{}",
        ctx.redact_buffer()
    );
}

/// Coming back after editing a file runs the search again: the row of the edited line shows the
/// edit, and the cursor stays on it, at the same file and line.
#[test]
fn returning_after_editing_a_file_shows_the_edit_with_the_cursor_on_it() {
    let mut ctx = setup_clone!();
    needles(&ctx);
    let mut app = init_with_git_grep(&mut ctx);
    search(&mut ctx, &mut app, "zzneedle", 2);
    ctx.update(&mut app, keys("<down><enter>"));

    fs::write(ctx.dir.join("zz-b.txt"), "zzneedle edited\n").unwrap();
    ctx.update(&mut app, keys("<left>"));

    let pipeline_app = ctx.wait_for_pipeline_app(&mut app, |pipeline_app| {
        rows(pipeline_app.items()).contains(&"zz-b.txt:1:zzneedle edited".to_owned())
    });
    assert_eq!(
        rows(pipeline_app.selected().into_iter().collect()),
        ["zz-b.txt:1:zzneedle edited"]
    );
}

/// What was searched for is remembered on going to a result, once however often it is gone to,
/// and alt+up recalls it in a new search.
#[test]
fn alt_up_recalls_what_was_searched_for() {
    let mut ctx = setup_clone!();
    needles(&ctx);
    let mut app = init_with_git_grep(&mut ctx);
    search(&mut ctx, &mut app, "again", 1);
    ctx.update(&mut app, keys("<enter><left><esc>"));
    search(&mut ctx, &mut app, "zzneedle", 2);
    ctx.update(&mut app, keys("<enter><left><enter><left><esc>"));

    ctx.update(&mut app, keys(",<alt+up>"));
    let pipeline_app =
        ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.matched() == 2);
    assert_eq!(query(&pipeline_app), "zzneedle");

    ctx.update(&mut app, keys("<alt+up>"));
    let pipeline_app =
        ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.matched() == 1);
    assert_eq!(query(&pipeline_app), "again");

    // Past the newest, the line it started with.
    ctx.update(&mut app, keys("<alt+down><alt+down>"));
    let pipeline_app =
        ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.matched() > 2);
    assert_eq!(query(&pipeline_app), ".");
}

/// alt+up recalls the whole line, its filter with it.
#[test]
fn alt_up_recalls_the_whole_line() {
    let mut ctx = setup_clone!();
    needles(&ctx);
    let mut app = init_with_git_grep(&mut ctx);
    search(&mut ctx, &mut app, "zzneedle", 2);
    ctx.update(&mut app, keys("<tab>zz-b"));
    ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.matched() == 1);
    ctx.update(&mut app, keys("<esc>"));

    search(&mut ctx, &mut app, "zz", 2);
    ctx.update(&mut app, keys("<alt+up>"));
    let pipeline_app =
        ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.matched() == 1);
    assert_eq!(
        pipeline_app.state().line,
        "git grep -n --untracked zzneedle | delta filter zz-b"
    );
}

/// `ctx` with `general.alt_editor` set to a program that writes its arguments to `opened` in the
/// repository.
#[cfg(unix)]
pub(super) fn with_recording_alt_editor(ctx: &mut TestContext) {
    use std::os::unix::fs::PermissionsExt;
    let bin = ctx.dir.join(".git").join("alt-editor");
    fs::write(&bin, "#!/bin/sh\necho \"$*\" >> opened\n").unwrap();
    fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
    ctx.config().general.alt_editor = Some(bin.to_str().unwrap().to_owned());
}

/// Update until `opened` in the repository has something in it, and return it.
pub(super) fn wait_for_opened(ctx: &mut TestContext, app: &mut App) -> String {
    let path = ctx.dir.join("opened");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let opened = fs::read_to_string(&path).unwrap_or_default();
        if !opened.is_empty() {
            return opened;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "{}",
            ctx.redact_buffer()
        );
        ctx.update(app, vec![crossterm::event::Event::FocusGained]);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

#[cfg(unix)]
#[test]
fn a_key_that_alt_edits_opens_the_alt_editor_at_the_line() {
    let mut ctx = setup_clone!();
    bind_search_key(&mut ctx, "alt+enter", "alt-edit");
    needles(&ctx);
    with_recording_alt_editor(&mut ctx);
    let mut app = init_with_git_grep(&mut ctx);
    search(&mut ctx, &mut app, "zzneedle", 2);

    ctx.update(&mut app, keys("<alt+enter>"));

    assert_eq!(wait_for_opened(&mut ctx, &mut app), "zz-a.txt:2\n");
    assert!(ctx.shows_pipeline_app(), "{}", ctx.redact_buffer());
}

/// Whether `rg` is installed. Without it, a test that needs it checks nothing, unless
/// `GITU_REQUIRE_RG` is set, as it is in CI.
pub(super) fn has_rg() -> bool {
    let found = std::process::Command::new("rg")
        .arg("--version")
        .output()
        .is_ok();
    assert!(
        found || std::env::var_os("GITU_REQUIRE_RG").is_none(),
        "rg is not installed"
    );
    found
}

/// `a.txt` and `sub/b.txt` with `foo` in them, and `c.py`, which a search of `*.txt` leaves out.
fn foos(ctx: &TestContext) {
    fs::write(ctx.dir.join("a.txt"), "é foo ü foo\r\n").unwrap();
    fs::create_dir_all(ctx.dir.join("sub")).unwrap();
    fs::write(ctx.dir.join("sub").join("b.txt"), "x foo").unwrap();
    fs::write(ctx.dir.join("c.py"), "foo\n").unwrap();
}

/// ctrl+r replaces every match of the search with what is typed, as it is: `$1` is not a group.
#[test]
fn ctrl_r_replaces_every_match_with_what_is_typed() {
    if !has_rg() {
        return;
    }
    let mut ctx = setup_clone!();
    foos(&ctx);
    let mut app = init_with_source(&mut ctx, "rg {query} -g '*.txt'");
    search(&mut ctx, &mut app, "foo", 2);

    ctx.update(&mut app, keys("<ctrl+r>bär $1<enter>"));

    assert_eq!(
        fs::read_to_string(ctx.dir.join("a.txt")).unwrap(),
        "é bär $1 ü bär $1\r\n",
        "{}",
        ctx.redact_buffer()
    );
    assert_eq!(
        fs::read_to_string(ctx.dir.join("sub").join("b.txt")).unwrap(),
        "x bär $1"
    );
    assert_eq!(fs::read_to_string(ctx.dir.join("c.py")).unwrap(), "foo\n");
    let screen = ctx.redact_buffer();
    assert!(screen.contains("Replaced 3 matches in 2 files"), "{screen}");
    ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.matched() == 0);
}

/// ctrl+r typed with the keys that change the search replaces the matches of the new search.
#[test]
fn ctrl_r_replaces_the_search_typed_just_before_it() {
    if !has_rg() {
        return;
    }
    let mut ctx = setup_clone!();
    fs::write(ctx.dir.join("a.txt"), "foo bar\n").unwrap();
    fs::write(ctx.dir.join("b.txt"), "bar\n").unwrap();
    let mut app = init_with_source(&mut ctx, "rg {query} -g '*.txt'");
    search(&mut ctx, &mut app, "foo", 1);

    ctx.update(
        &mut app,
        keys("<backspace><backspace><backspace>bar<ctrl+r>baz<enter>"),
    );

    assert_eq!(
        fs::read_to_string(ctx.dir.join("a.txt")).unwrap(),
        "foo baz\n",
        "{}",
        ctx.redact_buffer()
    );
    assert_eq!(fs::read_to_string(ctx.dir.join("b.txt")).unwrap(), "baz\n");
}

/// ctrl+r on a line whose search won't run replaces nothing: the list is an earlier search's.
#[test]
fn ctrl_r_on_a_search_that_wont_run_replaces_nothing() {
    if !has_rg() {
        return;
    }
    let mut ctx = setup_clone!();
    fs::write(ctx.dir.join("a.txt"), "foo bar\n").unwrap();
    let mut app = init_with_source(&mut ctx, "rg {query} -g '*.txt'");
    search(&mut ctx, &mut app, "foo", 1);

    ctx.update(&mut app, keys("<ctrl+a><ctrl+k>rg --frob bar"));
    settle(&mut ctx, &mut app);
    ctx.update(&mut app, keys("<ctrl+r>baz<enter>"));

    assert_eq!(
        fs::read_to_string(ctx.dir.join("a.txt")).unwrap(),
        "foo bar\n",
        "{}",
        ctx.redact_buffer()
    );
}

#[test]
fn ctrl_r_with_nothing_typed_replaces_nothing() {
    if !has_rg() {
        return;
    }
    let mut ctx = setup_clone!();
    foos(&ctx);
    let mut app = init_with_source(&mut ctx, "rg {query} -g '*.txt'");
    search(&mut ctx, &mut app, "foo", 2);

    ctx.update(&mut app, keys("<ctrl+r><enter>"));

    assert_eq!(
        fs::read_to_string(ctx.dir.join("a.txt")).unwrap(),
        "é foo ü foo\r\n"
    );
    assert!(ctx.shows_pipeline_app(), "{}", ctx.redact_buffer());
}

#[test]
fn ctrl_r_with_a_search_that_is_not_rg_says_replace_needs_rg() {
    let mut ctx = setup_clone!();
    needles(&ctx);
    let mut app = init_with_git_grep(&mut ctx);
    search(&mut ctx, &mut app, "zzneedle", 2);

    ctx.update(&mut app, keys("<ctrl+r>"));

    let screen = ctx.redact_buffer();
    assert!(
        screen.contains("Replace needs rg: search with rg to replace"),
        "{screen}"
    );
    assert_eq!(
        fs::read_to_string(ctx.dir.join("zz-b.txt")).unwrap(),
        "zzneedle again\n"
    );
}

/// delta tui started as `delta tui <args>`.
fn init_with_command_line(ctx: &mut TestContext, args: &[&str]) -> App {
    let args = crate::cli::try_parse_with(
        <crate::cli::Args as clap::CommandFactory>::command(),
        std::iter::once("gitu").chain(args.iter().copied()),
    )
    .unwrap();
    let dir = ctx.dir.clone();
    ctx.init_app_with_args(dir, args)
}

/// alt+up and alt+down step through one history from start to end: a command with no query, as one
/// delta tui has no model of, whose history recalls one with a query goes on through commands, and
/// the query is not given a command; alt+down past the newest gives back the command that was
/// there.
#[test]
fn stepping_through_the_commands_history_stays_in_it() {
    let mut ctx = setup_clone!();
    needles(&ctx);
    let mut app = init_with_command_line(
        &mut ctx,
        &["--", "git", "grep", "-n", "--untracked", "zzneedle"],
    );
    let history = crate::prompt::HistoryKind::PipelineApp("search".to_owned(), "line");
    for line in [
        "git grep -n -e older | delta filter ",
        "git grep -n -e newer | delta filter ",
    ] {
        app.state.prompt.remember(&history, line).unwrap();
    }
    ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.matched() == 2);
    let line = |ctx: &TestContext| ctx.pipeline_app().state().line.clone();

    ctx.update(&mut app, keys("<alt+up>"));
    assert_eq!(line(&ctx), "git grep -n -e newer | delta filter ");
    ctx.update(&mut app, keys("<alt+up>"));
    assert_eq!(line(&ctx), "git grep -n -e older | delta filter ");
    ctx.update(&mut app, keys("<alt+down><alt+down>"));
    assert_eq!(
        line(&ctx),
        "git grep -n --untracked zzneedle | delta filter "
    );
}

/// `delta tui git grep …` opens search with that command, its matches to be filtered.
#[test]
fn search_opens_with_a_git_grep_command_given_on_the_command_line() {
    let mut ctx = setup_clone!();
    needles(&ctx);

    let mut app =
        init_with_command_line(&mut ctx, &["git", "grep", "-n", "--untracked", "zzneedle"]);

    let pipeline_app =
        ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.matched() == 2);
    assert_eq!(
        pipeline_app.state().line,
        "git grep -n --untracked zzneedle | delta filter "
    );
    assert!(pipeline_app.state().live, "{pipeline_app:#?}");
    ctx.update(&mut app, keys("zz-b"));
    let pipeline_app =
        ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.matched() == 1);
    assert_eq!(rows(pipeline_app.items()), ["zz-b.txt:1:zzneedle again"]);
}

/// The command given is run again as it is edited, as one typed in search is.
#[test]
fn a_command_given_on_the_command_line_runs_again_as_it_is_edited() {
    let mut ctx = setup_clone!();
    needles(&ctx);
    let mut app =
        init_with_command_line(&mut ctx, &["git", "grep", "-n", "--untracked", "zzneedle"]);
    ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.matched() == 2);

    ctx.update(&mut app, keys("<shift+tab><ctrl+w>again"));

    let pipeline_app =
        ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.matched() == 1);
    assert_eq!(rows(pipeline_app.items()), ["zz-b.txt:1:zzneedle again"]);
}

/// grep's rows, which delta does not draw, go to the file and line they start with.
#[test]
fn a_grep_row_delta_does_not_draw_goes_to_its_file_at_its_line() {
    let mut ctx = setup_clone!();
    needles(&ctx);
    let mut app = init_with_command_line(&mut ctx, &["grep", "-rn", "the zzneedle", "."]);
    ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.matched() == 1);

    ctx.update(&mut app, keys("<enter>"));

    assert!(
        cursor_row(&ctx).contains("the zzneedle line"),
        "{}",
        ctx.redact_buffer()
    );
}

/// Closing search opened from the command line ends delta tui, as there is nothing under it.
#[test]
fn esc_in_search_opened_from_the_command_line_quits() {
    let mut ctx = setup_clone!();
    needles(&ctx);
    let mut app = init_with_command_line(&mut ctx, &["grep", "-rn", "zzneedle", "."]);

    ctx.update(&mut app, keys("<esc>"));

    assert!(app.state.quit);
}

#[test]
fn delta_tui_git_runs_only_git_grep() {
    let mut ctx = setup_clone!();
    let args = crate::cli::try_parse_with(
        <crate::cli::Args as clap::CommandFactory>::command(),
        ["gitu", "git", "log"],
    )
    .unwrap();
    let dir = ctx.dir.clone();

    let error = ctx.try_init_app_with_args(dir, args).err().unwrap();

    assert_eq!(
        error.to_string(),
        "delta tui git runs only git grep: run delta tui git grep <pattern>"
    );
}

/// `git grep` with delta tui as git's pager opens search with git's command.
#[test]
fn git_grep_paged_by_delta_tui_opens_search_with_its_command() {
    let mut ctx = setup_clone!();
    needles(&ctx);

    let mut app = ctx.init_app_as_pager_of(&["git", "grep", "-n", "--untracked", "zzneedle"]);

    let pipeline_app =
        ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.matched() == 2);
    assert_eq!(
        pipeline_app.state().line,
        "git grep -n --untracked zzneedle | delta filter "
    );
}

/// `git grep` run in a directory searches only that directory, as search does when it runs it
/// again, with paths from the project's root.
#[test]
fn git_grep_paged_by_delta_tui_in_a_directory_searches_that_directory() {
    let mut ctx = setup_clone!();
    needles(&ctx);
    fs::create_dir_all(ctx.dir.join("sub")).unwrap();
    fs::write(ctx.dir.join("sub").join("zz-c.txt"), "zzneedle in sub\n").unwrap();
    let sub = ctx.dir.join("sub");

    let mut app =
        ctx.init_app_as_pager_of_in(sub, &["git", "grep", "-n", "--untracked", "zzneedle"]);

    let pipeline_app =
        ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.matched() == 1);
    assert_eq!(
        rows(pipeline_app.items()),
        ["sub/zz-c.txt:1:zzneedle in sub"]
    );
    assert_eq!(
        pipeline_app.state().line,
        "git -C sub grep --full-name -n --untracked zzneedle | delta filter "
    );
}

/// Grep output piped in, from a command delta tui did not find, opens search over the rows
/// piped: they can be filtered and gone to, and there is no command to run again.
#[test]
fn grep_output_piped_in_opens_search_over_its_rows() {
    let mut ctx = setup_clone!();
    needles(&ctx);

    let mut app = ctx.init_app_with_patch(
        "zz-a.txt:2:the zzneedle line\nzz-b.txt:1:zzneedle again\n".to_owned(),
    );

    let pipeline_app =
        ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.matched() == 2);
    assert_eq!(pipeline_app.state().line, "<stdin> | delta filter ");
    ctx.update(&mut app, keys("zz-a"));
    let pipeline_app =
        ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.matched() == 1);
    assert_eq!(pipeline_app.filter(), "zz-a", "{pipeline_app:#?}");
    ctx.update(&mut app, keys("<enter>"));
    assert!(
        cursor_row(&ctx).contains("the zzneedle line"),
        "{}",
        ctx.redact_buffer()
    );
}

#[test]
fn text_piped_in_that_is_not_grep_output_is_paged() {
    let mut ctx = setup_clone!();
    needles(&ctx);

    let app = ctx.init_app_with_patch("zz-a.txt:2:the zzneedle line\nhello\n".to_owned());

    assert!(app.state.screens.last().unwrap().pipeline_app.is_none());
    assert!(
        ctx.redact_buffer().contains("hello"),
        "{}",
        ctx.redact_buffer()
    );
}

/// A pattern starting with `-` is read as an option, as in the shell, and searched for after
/// `-e`: the line, no longer the app's source with one word for its query, runs live as any line
/// passing the check does.
#[test]
fn a_pattern_starting_with_a_dash_is_searched_for_after_e() {
    let mut ctx = setup_clone!();
    fs::write(ctx.dir.join("zz-flags.txt"), "use --zz-flag here\n").unwrap();
    let mut app = init_with_git_grep(&mut ctx);

    ctx.update(&mut app, keys(",--zz-flag"));
    settle(&mut ctx, &mut app);
    let state = ctx.pipeline_app().state().clone();
    assert_eq!(
        state.line,
        "git grep -n --untracked --zz-flag | delta filter "
    );
    assert!(state.live && !state.runs_live, "{state:#?}");

    ctx.update(
        &mut app,
        keys("<ctrl+a><ctrl+k>git grep -n --untracked -e --zz-flag"),
    );
    let pipeline_app =
        ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.matched() == 1);
    assert!(pipeline_app.state().runs_live, "{pipeline_app:#?}");
    assert_eq!(
        rows(pipeline_app.items()),
        ["zz-flags.txt:1:use --zz-flag here"]
    );
}

/// A search that matches nothing lists nothing: grep commands exit 1 then, which is not a
/// failure.
#[test]
fn a_search_that_matches_nothing_lists_nothing_and_says_nothing() {
    let mut ctx = setup_clone!();
    needles(&ctx);
    let mut app = init_with_git_grep(&mut ctx);
    search(&mut ctx, &mut app, "zzneedle", 2);

    ctx.update(&mut app, keys("zzqx"));
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        settle(&mut ctx, &mut app);
        let pipeline_app = app
            .state
            .screens
            .last()
            .unwrap()
            .pipeline_app
            .as_deref()
            .unwrap();
        if pipeline_app.list.is_settled() && !pipeline_app.list.is_busy() {
            break;
        }
        assert!(std::time::Instant::now() < deadline);
    }
    settle(&mut ctx, &mut app);

    let pipeline_app = ctx.pipeline_app();
    assert_eq!(pipeline_app.list, Vec::<String>::new(), "{pipeline_app:#?}");
}

/// Update a few times, as ticks do.
fn settle(ctx: &mut TestContext, app: &mut App) {
    for _ in 0..10 {
        ctx.update(app, vec![crossterm::event::Event::FocusGained]);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// ctrl+r replaces the matches the search lists, which the user's rg config has a say in.
#[test]
fn ctrl_r_replaces_the_matches_listed_under_the_users_rg_config() {
    if !has_rg() {
        return;
    }
    let mut ctx = setup_clone!();
    fs::write(ctx.dir.join("a.txt"), "Foo foo\n").unwrap();
    let rg_config = ctx.dir.parent().unwrap().join("ripgreprc");
    fs::write(&rg_config, "--ignore-case\n").unwrap();
    temp_env::with_var("RIPGREP_CONFIG_PATH", Some(&rg_config), || {
        let mut app = init_with_source(&mut ctx, "rg {query} -g a.txt");
        search(&mut ctx, &mut app, "foo", 1);

        ctx.update(&mut app, keys("<ctrl+r>bar<enter>"));

        assert_eq!(
            fs::read_to_string(ctx.dir.join("a.txt")).unwrap(),
            "bar bar\n",
            "{}",
            ctx.redact_buffer()
        );
    });
}

/// What is typed in place of search's `{query}` is checked as any other line is: an option that
/// runs commands, such as rg's `--pre`, stops the line running live, and its program never runs.
#[cfg(unix)]
#[test]
fn a_query_that_makes_the_search_run_commands_never_runs() {
    use std::os::unix::fs::PermissionsExt;
    if !has_rg() {
        return;
    }
    let mut ctx = setup_clone!();
    needles(&ctx);
    let pre = ctx.dir.join("zz-pre");
    fs::write(&pre, "#!/bin/sh\ntouch zz-made\ncat \"$1\"\n").unwrap();
    fs::set_permissions(&pre, fs::Permissions::from_mode(0o755)).unwrap();
    let mut app = init_with_source(&mut ctx, "rg {query} zz-a.txt zz-b.txt");
    ctx.update(&mut app, keys(","));
    ctx.update(&mut app, keys("--pre=./zz-pre"));
    settle(&mut ctx, &mut app);
    std::thread::sleep(std::time::Duration::from_millis(200));
    settle(&mut ctx, &mut app);

    let state = ctx.pipeline_app().state().clone();
    assert_eq!(
        state.line,
        "rg --pre=./zz-pre zz-a.txt zz-b.txt | delta filter "
    );
    assert!(state.live && !state.runs_live, "{state:#?}");
    assert!(!ctx.dir.join("zz-made").exists());
}

/// A repository with `zzneedle` in `zz-a.txt` and `zz-b.txt`, and in `sub/zz-c.txt`, and the
/// directory `sub`.
fn needles_in_sub(ctx: &TestContext) -> std::path::PathBuf {
    needles(ctx);
    let sub = ctx.dir.join("sub");
    fs::create_dir_all(&sub).unwrap();
    fs::write(sub.join("zz-c.txt"), "zzneedle in sub\n").unwrap();
    sub
}

/// delta tui started as `delta tui <args>` in `dir`.
fn command_line_in(dir: &std::path::Path, args: &[&str]) -> crate::cli::Args {
    let args = crate::cli::try_parse_with(
        <crate::cli::Args as clap::CommandFactory>::command(),
        std::iter::once("gitu").chain(args.iter().copied()),
    )
    .unwrap();
    crate::cli::Args {
        dir: Some(dir.to_path_buf()),
        ..args
    }
}

/// A search command given in a directory runs there, as it would in the shell, and its items
/// go to their files from there.
#[test]
fn a_command_given_in_a_directory_runs_there() {
    let mut ctx = setup_clone!();
    let sub = needles_in_sub(&ctx);
    let args = command_line_in(&sub, &["git", "grep", "-n", "--untracked", "zzneedle"]);
    let dir = ctx.dir.clone();
    let mut app = ctx.init_app_with_args(dir, args);

    let pipeline_app =
        ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.matched() == 1);
    assert_eq!(rows(pipeline_app.items()), ["zz-c.txt:1:zzneedle in sub"]);
    ctx.update(&mut app, keys("<enter>"));

    assert!(
        cursor_row(&ctx).contains("zzneedle in sub"),
        "{}",
        ctx.redact_buffer()
    );
}

/// Grep output piped in from a directory has paths from that directory.
#[test]
fn grep_output_piped_in_in_a_directory_goes_to_files_there() {
    let mut ctx = setup_clone!();
    let sub = needles_in_sub(&ctx);
    let args = command_line_in(&sub, &[]);
    let mut app = ctx.init_app_with_patch_and_args(args, "zz-c.txt:1:zzneedle in sub\n".to_owned());
    ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.matched() == 1);

    ctx.update(&mut app, keys("<enter>"));

    assert!(
        cursor_row(&ctx).contains("zzneedle in sub"),
        "{}",
        ctx.redact_buffer()
    );
}

/// A search command given outside a git repository runs where it was given.
#[test]
fn a_command_given_outside_a_repository_runs_there() {
    let mut ctx = setup_clone!();
    let outside = temp_dir::TempDir::new().unwrap();
    fs::write(outside.path().join("notes.txt"), "a zzneedle here\n").unwrap();
    let args = command_line_in(outside.path(), &["grep", "-rn", "zzneedle", "."]);
    let mut app = ctx.init_app_without_repo(args);

    let pipeline_app =
        ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.matched() == 1);
    assert_eq!(
        rows(pipeline_app.items()),
        ["./notes.txt:1:a zzneedle here"]
    );
    ctx.update(&mut app, keys("<enter>"));

    assert!(
        cursor_row(&ctx).contains("a zzneedle here"),
        "{}",
        ctx.redact_buffer()
    );
}

/// A command delta tui knows only reads, given after `--`, opens search over what it prints.
#[test]
fn a_command_after_dashes_opens_search_over_what_it_prints() {
    let mut ctx = setup_clone!();
    needles(&ctx);
    let mut app = init_with_command_line(&mut ctx, &["--", "ls", "zz-b.txt"]);

    let pipeline_app =
        ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.matched() == 1);
    assert_eq!(pipeline_app.state().line, "ls zz-b.txt | delta filter ");
    ctx.update(&mut app, keys("<enter>"));

    assert!(
        ctx.redact_buffer().contains("zzneedle again"),
        "{}",
        ctx.redact_buffer()
    );
}

/// tab moves the text cursor from the query to the filter, and round to the query again;
/// shift+tab the other way.
#[test]
fn tab_moves_between_the_query_and_the_filter() {
    let mut ctx = setup_clone!();
    needles(&ctx);
    let mut app = init_with_git_grep(&mut ctx);
    search(&mut ctx, &mut app, "zzneedle", 2);
    let line = "git grep -n --untracked zzneedle | delta filter ";
    let (in_query, in_filter) = (line.find(" |").unwrap(), line.chars().count());

    for (key, at) in [
        ("<tab>", in_filter),
        ("<tab>", in_query),
        ("<shift+tab>", in_filter),
        ("<shift+tab>", in_query),
    ] {
        ctx.update(&mut app, keys(key));
        assert_eq!(ctx.pipeline_app().state().position, at, "{key}");
    }
}

/// The preview of a result is the file view enter opens, with the result's line highlighted
/// as the file view highlights its cursor's line, rendered with `cat-command` as delta tui
/// renders files.
#[test]
fn the_preview_highlights_the_results_line_as_the_file_view_does() {
    let mut ctx = setup_clone!();
    needles(&ctx);
    let cat = super::pipeline_app::fake_cat(&ctx);
    ctx.config().general.diff_renderer.cat_command =
        vec!["sh".into(), cat.to_str().unwrap().replace('\\', "/")];
    let mut app = init_with_git_grep(&mut ctx);
    search(&mut ctx, &mut app, "'the zzneedle'", 1);
    ctx.wait_for_pipeline_app(&mut app, |pipeline_app| {
        pipeline_app
            .preview
            .iter()
            .any(|row| row.starts_with('▌') && row.contains("the zzneedle line"))
    });
    let in_preview = super::pipeline_app::row_styles(&ctx, "▌the zzneedle line", 2);

    ctx.update(&mut app, keys("<enter>"));

    let in_file_view = super::pipeline_app::row_styles(&ctx, "▌the zzneedle line", 2);
    assert_eq!(in_preview, in_file_view);
}

/// The preview asks `cat-command` to highlight the result's line, as `delta cat
/// --highlight-lines` does.
#[test]
fn the_preview_asks_cat_command_to_highlight_the_results_line() {
    let mut ctx = setup_clone!();
    needles(&ctx);
    let cat = super::pipeline_app::fake_cat(&ctx);
    ctx.config().general.diff_renderer.cat_command =
        vec!["sh".into(), cat.to_str().unwrap().replace('\\', "/")];
    let mut app = init_with_git_grep(&mut ctx);

    search(&mut ctx, &mut app, "'the zzneedle'", 1);
    ctx.wait_for_pipeline_app(&mut app, |pipeline_app| {
        pipeline_app.preview_text().contains("the zzneedle line")
    });

    let args = super::pipeline_app::cat_args(&ctx);
    assert!(
        args.iter()
            .any(|args| args.contains("--highlight-lines 2 ") && args.contains("zz-a.txt")),
        "{args:?}"
    );
}

/// The screen's rows, without trailing spaces.
fn screen_rows(ctx: &TestContext) -> Vec<String> {
    ctx.redact_buffer()
        .lines()
        .take_while(|row| !row.starts_with("styles_hash:"))
        .map(|row| row.trim_end_matches('|').trim_end().to_owned())
        .collect()
}

/// As in rgi, the input row is the command with what is typed in it, and nothing else, above
/// the line over the results; there is no footer.
#[test]
fn the_input_row_is_the_command_with_the_query_in_it_above_the_results() {
    let mut ctx = setup_clone!();
    needles(&ctx);
    let mut app = init_with_git_grep(&mut ctx);
    search(&mut ctx, &mut app, "zzneedle", 2);

    let rows = screen_rows(&ctx);
    let separator = rows
        .iter()
        .rposition(|row| row.starts_with('┗') && row.ends_with('┛'))
        .unwrap();
    assert_eq!(
        // The cursor, at the end of the query, is on the space after it.
        rows[separator - 1],
        format!(
            "┃{:78}┃",
            " git grep -n --untracked zzneedle█| delta filter "
        )
    );
    assert!(rows[separator + 1].contains("zz-a.txt:2:"), "{rows:#?}");
    assert!(rows[separator + 2].contains("zz-b.txt:1:"), "{rows:#?}");
    assert!(
        rows[separator + 3..]
            .iter()
            .all(|row| row.trim().is_empty()),
        "{rows:#?}"
    );
}

/// What is typed stays where it is as more is typed: nothing before it on its row changes,
/// such as a count of matches whose digits grow.
#[test]
fn what_is_typed_stays_still_as_more_is_typed() {
    let mut ctx = setup_clone!();
    for n in 0..12 {
        fs::write(ctx.dir.join(format!("zz-{n}.txt")), "zzneedle\n").unwrap();
    }
    let mut app = init_with_git_grep(&mut ctx);
    ctx.update(&mut app, keys(","));
    let drawn = ctx.frames().len();

    for c in "zzneedle".chars() {
        ctx.update(&mut app, keys(&c.to_string()));
        settle(&mut ctx, &mut app);
    }
    ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.matched() == 12);

    // Where the query starts in each frame with some of it typed.
    let columns: std::collections::BTreeSet<usize> = ctx.frames()[drawn..]
        .iter()
        .filter_map(|frame| {
            let row = frame.lines().find(|row| row.contains("--untracked z"))?;
            Some(row[..row.find("--untracked z")?].chars().count())
        })
        .collect();
    assert_eq!(columns.len(), 1, "{columns:?}");
}

/// Search's filter matches a row's path, not its text: the pattern found the text, and the
/// filter narrows the results to where they are.
#[test]
fn the_filter_matches_a_rows_path() {
    let mut ctx = setup_clone!();
    needles(&ctx);
    let mut app = init_with_git_grep(&mut ctx);
    search(&mut ctx, &mut app, "zzneedle", 2);

    // "again" is in zz-b.txt's row's text, and in neither path.
    ctx.update(&mut app, keys("<tab>again"));
    let pipeline_app =
        ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.filter() == "again");
    settle(&mut ctx, &mut app);
    assert_eq!(ctx.pipeline_app().matched(), 0, "{pipeline_app:#?}");

    ctx.update(&mut app, keys(&format!("{}zz-b", "<backspace>".repeat(5))));
    let pipeline_app =
        ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.matched() == 1);
    assert_eq!(rows(pipeline_app.items()), ["zz-b.txt:1:zzneedle again"]);
}

/// enter typed with a query, before the search for it has run, opens a row of its results, not
/// of the search before.
#[test]
fn enter_typed_with_a_query_opens_a_row_of_its_results() {
    let mut ctx = setup_clone!();
    needles(&ctx);
    let mut app = init_with_git_grep(&mut ctx);
    ctx.update(&mut app, keys(","));
    ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.matched() > 2);

    ctx.update(&mut app, keys("zzneedle<enter>"));

    assert!(
        cursor_row(&ctx).contains("zzneedle"),
        "{}",
        ctx.redact_buffer()
    );
}

/// ctrl+r replaces matches only in the files of the rows the filter leaves.
#[test]
fn ctrl_r_replaces_only_in_the_files_the_filter_leaves() {
    if !has_rg() {
        return;
    }
    let mut ctx = setup_clone!();
    foos(&ctx);
    let mut app = init_with_source(&mut ctx, "rg {query} -g '*.txt'");
    search(&mut ctx, &mut app, "foo", 2);
    ctx.update(&mut app, keys("<tab><tab>sub/"));
    ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.matched() == 1);

    ctx.update(&mut app, keys("<ctrl+r>bar<enter>"));

    assert_eq!(
        fs::read_to_string(ctx.dir.join("sub").join("b.txt")).unwrap(),
        "x bar",
        "{}",
        ctx.redact_buffer()
    );
    assert_eq!(
        fs::read_to_string(ctx.dir.join("a.txt")).unwrap(),
        "é foo ü foo\r\n"
    );
    let screen = ctx.redact_buffer();
    assert!(screen.contains("Replaced 1 match in 1 file"), "{screen}");
}

/// What the preview shows and asks `cat-command` for, with `fake_cat` as `cat-command`: the
/// result at `file`'s line `line`, with that line highlighted.
fn assert_previewed_at(ctx: &mut TestContext, app: &mut App, file: &str, line: usize) {
    let text = fs::read_to_string(ctx.dir.join(file.trim_start_matches("./"))).unwrap();
    let wanted = text.lines().nth(line - 1).unwrap().to_owned();
    ctx.wait_for_pipeline_app(app, |pipeline_app| {
        pipeline_app
            .preview
            .iter()
            .any(|row| row.starts_with('▌') && row.contains(&wanted))
    });
    let args = super::pipeline_app::cat_args(ctx);
    assert!(
        args.iter()
            .any(|args| args.contains(&format!("--highlight-lines {line} ")) && args.contains(file)),
        "{args:?}"
    );
}

/// `ctx` with `fake_cat` as `cat-command`.
fn with_fake_cat(ctx: &mut TestContext) {
    let cat = super::pipeline_app::fake_cat(ctx);
    ctx.config().general.diff_renderer.cat_command =
        vec!["sh".into(), cat.to_str().unwrap().replace('\\', "/")];
}

/// A git grep without `-n` is run with it, so that its results are previewed at their line;
/// the line stays as typed.
#[test]
fn a_git_grep_typed_without_line_numbers_previews_each_result_at_its_line() {
    let mut ctx = setup_clone!();
    needles(&ctx);
    with_fake_cat(&mut ctx);
    let mut app = init_with_git_grep(&mut ctx);
    ctx.update(&mut app, keys(","));

    ctx.update(
        &mut app,
        keys("<ctrl+a><ctrl+k>git grep --untracked 'the zzneedle'"),
    );

    ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.matched() == 1);
    assert_previewed_at(&mut ctx, &mut app, "zz-a.txt", 2);
    assert_eq!(
        ctx.pipeline_app().state().line,
        "git grep --untracked 'the zzneedle'"
    );
}

/// enter on a result of a git grep without `-n` opens the file view at its line.
#[test]
fn enter_on_a_git_grep_without_line_numbers_opens_the_file_view_at_the_line() {
    let mut ctx = setup_clone!();
    needles(&ctx);
    let mut app = init_with_command_line(&mut ctx, &["git", "grep", "--untracked", "zzneedle"]);
    let pipeline_app =
        ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.matched() == 2);
    assert_eq!(
        pipeline_app.state().line,
        "git grep --untracked zzneedle | delta filter "
    );
    assert_eq!(
        rows(pipeline_app.items()),
        ["zz-a.txt:2:the zzneedle line", "zz-b.txt:1:zzneedle again"]
    );

    ctx.update(&mut app, keys("<enter>"));

    assert!(
        cursor_row(&ctx).contains("the zzneedle line"),
        "{}",
        ctx.redact_buffer()
    );
}

/// An app whose source is a git grep without `-n` has its results at their lines.
#[test]
fn an_apps_git_grep_without_line_numbers_previews_each_result_at_its_line() {
    let mut ctx = setup_clone!();
    needles(&ctx);
    with_fake_cat(&mut ctx);
    let mut app = init_with_source(&mut ctx, "git grep --untracked {query}");

    search(&mut ctx, &mut app, "'the zzneedle'", 1);

    assert_previewed_at(&mut ctx, &mut app, "zz-a.txt", 2);
    assert_eq!(
        ctx.pipeline_app().state().line,
        "git grep --untracked 'the zzneedle' | delta filter "
    );
}

/// A `git grep` without `-n` paged by delta tui is run again with it.
#[test]
fn git_grep_without_line_numbers_paged_by_delta_tui_goes_to_each_results_line() {
    let mut ctx = setup_clone!();
    needles(&ctx);
    let mut app = ctx.init_app_as_pager_of(&["git", "grep", "--untracked", "the zzneedle"]);
    let pipeline_app =
        ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.matched() == 1);
    assert_eq!(
        pipeline_app.state().line,
        "git grep --untracked 'the zzneedle' | delta filter "
    );

    ctx.update(&mut app, keys("<enter>"));

    assert!(
        cursor_row(&ctx).contains("the zzneedle line"),
        "{}",
        ctx.redact_buffer()
    );
}

/// A grep without `-n` is run with it, so that its results are previewed and opened at their
/// line; the line stays as typed.
#[test]
fn a_grep_without_line_numbers_goes_to_each_results_line() {
    let mut ctx = setup_clone!();
    needles(&ctx);
    with_fake_cat(&mut ctx);
    let mut app = init_with_command_line(&mut ctx, &["grep", "-r", "the zzneedle", "."]);
    let pipeline_app =
        ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.matched() == 1);
    assert_eq!(
        pipeline_app.state().line,
        "grep -r 'the zzneedle' . | delta filter "
    );
    assert_previewed_at(&mut ctx, &mut app, "zz-a.txt", 2);

    ctx.update(&mut app, keys("<enter>"));

    assert!(
        cursor_row(&ctx).contains("the zzneedle line"),
        "{}",
        ctx.redact_buffer()
    );
}

/// A git grep that lists the files with matches still lists them: it is not given `-n`.
#[test]
fn a_git_grep_listing_files_lists_paths() {
    let mut ctx = setup_clone!();
    needles(&ctx);
    let mut app =
        init_with_command_line(&mut ctx, &["git", "grep", "--untracked", "-l", "zzneedle"]);

    let pipeline_app =
        ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.matched() == 2);

    assert_eq!(pipeline_app.items(), ["zz-a.txt", "zz-b.txt"]);
    assert_eq!(
        pipeline_app.state().line,
        "git grep --untracked -l zzneedle | delta filter "
    );
}

/// A pipeline app whose list and preview are complete draws nothing until something changes, so
/// that the terminal is not kept busy drawing the same frame.
#[test]
fn nothing_is_drawn_while_nothing_changes() {
    let mut ctx = setup_clone!();
    needles(&ctx);
    let mut app = init_with_git_grep(&mut ctx);
    search(&mut ctx, &mut app, "zzneedle", 2);
    ctx.wait_for_pipeline_app(&mut app, |pipeline_app| {
        pipeline_app.preview_text().contains("the zzneedle line")
    });
    ctx.update(&mut app, vec![crossterm::event::Event::FocusGained]);
    let drawn = ctx.frames().len();
    for _ in 0..5 {
        ctx.update(&mut app, vec![crossterm::event::Event::FocusGained]);
    }
    assert_eq!(ctx.frames().len(), drawn);
}

/// A result far down a long file is previewed at its line, and opened there, without holding up
/// the UI: finding the line takes time proportional to the file's length, not to its square.
#[test]
fn a_result_far_down_a_long_file_does_not_hold_up_the_ui() {
    const LINES: usize = 20_000;
    let mut ctx = setup_clone!();
    let mut text = "a line\n".repeat(LINES - 1);
    text.push_str("the zzneedle line\n");
    fs::write(ctx.dir.join("zz-long.txt"), text).unwrap();
    let mut app = init_with_git_grep(&mut ctx);
    search(&mut ctx, &mut app, "zzneedle", 1);
    let mut longest = std::time::Duration::ZERO;
    let started = std::time::Instant::now();
    while !ctx
        .pipeline_app()
        .preview_text()
        .contains("the zzneedle line")
    {
        assert!(started.elapsed().as_secs() < 60, "no preview of the line");
        let update = std::time::Instant::now();
        ctx.update(&mut app, vec![crossterm::event::Event::FocusGained]);
        longest = longest.max(update.elapsed());
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let enter = std::time::Instant::now();
    ctx.update(&mut app, keys("<enter>"));
    let entered = enter.elapsed();
    assert!(
        longest.as_secs() < 5 && entered.as_secs() < 5,
        "previewing held up the UI for {longest:?}, opening for {entered:?}"
    );
    assert!(cursor_row(&ctx).contains("the zzneedle line"));
}

/// Which features the user's config enables, which delta reads the config and loads its syntaxes
/// to say, is asked only to render a preview, not each time delta tui looks for something new.
#[test]
fn the_config_is_not_read_again_while_nothing_is_rendered() {
    let mut ctx = setup_clone!();
    needles(&ctx);
    let asked = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let counted = std::sync::Arc::clone(&asked);
    ctx.config().general.diff_renderer.enabled_features =
        crate::config::EnabledFeatures::new(move |_| {
            counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            vec![]
        });
    let mut app = init_with_git_grep(&mut ctx);
    search(&mut ctx, &mut app, "zzneedle", 2);
    ctx.wait_for_pipeline_app(&mut app, |pipeline_app| {
        pipeline_app.preview_text().contains("the zzneedle line")
    });
    let before = asked.load(std::sync::atomic::Ordering::SeqCst);
    assert!(before > 0);
    for _ in 0..5 {
        ctx.update(&mut app, vec![crossterm::event::Event::FocusGained]);
    }
    assert_eq!(asked.load(std::sync::atomic::Ordering::SeqCst), before);
}
