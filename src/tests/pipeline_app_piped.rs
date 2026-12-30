//! Rows delta tui is given that lead to files, piped in or listed by a command given on the
//! command line: grep rows and lists of paths, in one pipeline app whatever kind the rows are.

use super::*;
use crate::tests::helpers::sh_path;

/// Files `zz-a.txt`, and `zz-b.txt` in `sub/`.
fn files(ctx: &TestContext) {
    fs::write(ctx.dir.join("zz-a.txt"), "a contents\n").unwrap();
    fs::create_dir_all(ctx.dir.join("sub")).unwrap();
    fs::write(ctx.dir.join("sub").join("zz-b.txt"), "b contents\n").unwrap();
}

/// A list of paths piped in, as fd or find prints one, opens files over them, which can be
/// shown as a tree and gone to.
#[test]
fn paths_piped_in_open_files_over_them() {
    let mut ctx = setup_clone!();
    files(&ctx);

    let mut app = ctx.init_app_with_patch("zz-a.txt\nsub/zz-b.txt\n".to_owned());

    let pipeline_app =
        ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.matched() == 2);
    assert_eq!(pipeline_app.state().name, "files", "{pipeline_app:#?}");
    ctx.update(&mut app, keys("<ctrl+l>"));
    let pipeline_app =
        ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.state().tree);
    assert_eq!(
        pipeline_app.items(),
        ["sub/", "zz-a.txt"],
        "{pipeline_app:#?}"
    );
    ctx.update(&mut app, keys("<ctrl+l>b<enter>"));
    assert!(
        ctx.redact_buffer().contains("b contents"),
        "{}",
        ctx.redact_buffer()
    );
}

/// The input row, without its margin.
fn input_row(ctx: &TestContext) -> String {
    ctx.pipeline_app().input.trim().to_owned()
}

/// Rows piped in show `<stdin>` where the pipeline's command goes, as there is no command to run
/// again.
#[test]
fn rows_piped_in_show_stdin_in_place_of_a_command() {
    let mut ctx = setup_clone!();
    files(&ctx);

    for rows in ["zz-a.txt\nsub/zz-b.txt\n", "zz-a.txt:1:a contents\n"] {
        let mut app = ctx.init_app_with_patch(rows.to_owned());
        ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.matched() > 0);
        assert_eq!(input_row(&ctx), "<stdin> | delta filter █", "{rows}");
        ctx.update(&mut app, keys("zz"));
        assert_eq!(input_row(&ctx), "<stdin> | delta filter zz█", "{rows}");
    }
}

/// A pipeline app over rows piped in is a screen to use, not text paged: it is not taken for empty,
/// which would end delta tui at once, nor printed when it fits, as `--quit-if-one-screen` does
/// with text.
#[test]
fn a_pipeline_app_over_rows_piped_in_stays_open() {
    let mut ctx = setup_clone!();
    files(&ctx);
    let mut app = ctx.init_app_with_patch("zz-a.txt\n".to_owned());
    ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.matched() == 1);

    assert!(!app.is_empty().unwrap());
    assert!(!app.print_if_one_screen(&mut ctx.term).unwrap());
}

/// delta tui started over `command`, given on the command line after `--`.
fn given(ctx: &mut TestContext, command: &[&str]) -> crate::app::App {
    let args = crate::cli::try_parse_with(
        <crate::cli::Args as clap::CommandFactory>::command(),
        ["gitu", "--"].into_iter().chain(command.iter().copied()),
    )
    .unwrap();
    let dir = ctx.dir.clone();
    ctx.init_app_with_args(dir, args)
}

/// A command given with words the shell would read as more than they are, as a pattern with
/// braces or a space, runs as it was given.
#[test]
fn a_command_given_with_braces_in_its_pattern_runs() {
    let mut ctx = setup_clone!();
    files(&ctx);
    let mut app = given(&mut ctx, &["grep", "-n", "-E", "t{1}s", "zz-a.txt"]);
    let pipeline_app =
        ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.matched() == 1);
    assert!(pipeline_app.state().runs_live, "{pipeline_app:#?}");
}

/// A row that is a path, as `rg -l` prints, opens its file at the top.
#[test]
fn a_row_that_is_a_path_opens_its_file() {
    let mut ctx = setup_clone!();
    files(&ctx);
    let mut app = given(&mut ctx, &["ls", "sub/zz-b.txt"]);
    ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.matched() == 1);

    ctx.update(&mut app, keys("<enter>"));

    assert!(
        ctx.redact_buffer().contains("b contents"),
        "{}",
        ctx.redact_buffer()
    );
}

/// A command given on the command line can be shown as a tree of the files its rows have,
/// whether its rows are paths or matches with lines; coming back from the tree, the cursor is
/// on the first row of the file the tree's cursor was on.
#[test]
fn a_command_given_can_be_shown_as_a_tree_of_its_rows_files() {
    let mut ctx = setup_clone!();
    files(&ctx);
    let mut app = given(
        &mut ctx,
        &["grep", "-n", "contents", "zz-a.txt", "sub/zz-b.txt"],
    );
    ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.matched() == 2);

    ctx.update(&mut app, keys("<ctrl+l>"));
    let pipeline_app =
        ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.state().tree);
    assert_eq!(
        pipeline_app.items(),
        ["sub/", "zz-a.txt"],
        "{pipeline_app:#?}"
    );

    // From zz-a.txt, where the tree starts, to sub/zz-b.txt.
    ctx.update(&mut app, keys("<up><right><down>"));
    assert_eq!(ctx.pipeline_app().selected().unwrap(), "zz-b.txt");
    ctx.update(&mut app, keys("<ctrl+l>"));
    assert_eq!(
        ctx.pipeline_app().selected().unwrap(),
        "sub/zz-b.txt:1:b contents"
    );
}

#[test]
fn paths_piped_in_in_a_directory_go_to_files_there() {
    let mut ctx = setup_clone!();
    files(&ctx);
    let args = crate::cli::Args {
        dir: Some(ctx.dir.join("sub")),
        ..crate::cli::Args::default()
    };
    let mut app = ctx.init_app_with_patch_and_args(args, "zz-b.txt\n".to_owned());
    ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.matched() == 1);

    ctx.update(&mut app, keys("<enter>"));

    assert!(
        ctx.redact_buffer().contains("b contents"),
        "{}",
        ctx.redact_buffer()
    );
}

/// `git ls-files` in a subdirectory, with delta tui as its pager, lists paths relative to there,
/// though git runs its pager in the root: each opens its file, not one of the same name in the
/// root.
#[test]
fn paths_git_lists_in_a_subdirectory_go_to_files_there() {
    let mut ctx = setup_clone!();
    files(&ctx);
    fs::write(ctx.dir.join("zz-b.txt"), "root contents\n").unwrap();
    let mut app = ctx.init_app_with_paths_git_listed_in("sub/", "zz-b.txt\n".to_owned());
    let pipeline_app =
        ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.matched() == 1);
    assert_eq!(pipeline_app.state().name, "files", "{pipeline_app:#?}");

    ctx.update(&mut app, keys("<enter>"));

    assert!(
        ctx.redact_buffer().contains("b contents"),
        "{}",
        ctx.redact_buffer()
    );
}

/// An absolute path listed by a command given in a subdirectory opens its file.
#[test]
fn an_absolute_path_listed_in_a_subdirectory_opens_its_file() {
    let mut ctx = setup_clone!();
    files(&ctx);
    let file = ctx.dir.join("sub").join("zz-b.txt");
    let mut args = crate::cli::try_parse_with(
        <crate::cli::Args as clap::CommandFactory>::command(),
        ["gitu", "--", "ls", &sh_path(&file)],
    )
    .unwrap();
    args.dir = Some(ctx.dir.join("sub"));
    let dir = ctx.dir.clone();
    let mut app = ctx.init_app_with_args(dir, args);
    ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.matched() == 1);

    ctx.update(&mut app, keys("<enter>"));

    assert!(
        ctx.redact_buffer().contains("b contents"),
        "{}",
        ctx.redact_buffer()
    );
}

/// An absolute path piped in, chosen in the tree, opens its file.
#[test]
fn an_absolute_path_chosen_in_the_tree_opens_its_file() {
    let mut ctx = setup_clone!();
    files(&ctx);
    let file = ctx.dir.join("zz-a.txt");
    let mut app = ctx.init_app_with_patch(format!("{}\n", file.to_str().unwrap()));
    ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.matched() == 1);
    ctx.update(&mut app, keys("<ctrl+l>"));
    ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.state().tree);

    ctx.update(&mut app, keys("<enter>"));

    assert!(
        ctx.redact_buffer().contains("a contents"),
        "{}",
        ctx.redact_buffer()
    );
}

/// Whether the pipeline app's selected row was drawn by the renderer: the stand-in for delta draws
/// a path in magenta, color 5.
fn drawn(app: &crate::app::App) -> bool {
    let pipeline_app = app
        .state
        .screens
        .last()
        .unwrap()
        .pipeline_app
        .as_ref()
        .unwrap();
    pipeline_app
        .list
        .selected_item()
        .and_then(|item| item.rendered.as_ref())
        .is_some_and(|row| {
            row.spans
                .iter()
                .any(|(_, style)| style.fg == Some(crate::style::Color::Indexed(5)))
        })
}

/// Grep rows piped in are drawn by delta, as rows of a command delta tui runs are, whatever
/// wrote them.
#[test]
fn grep_rows_piped_in_are_drawn_by_delta() {
    let mut ctx = setup_clone!();
    files(&ctx);

    let mut app = ctx.init_app_with_patch("zz-a.txt:1:a contents\n".to_owned());

    ctx.wait_for_state(&mut app, |_, app| drawn(app));
}

/// Rows of a grep command delta tui runs that delta does not run itself are drawn by delta too.
#[test]
fn grep_rows_of_any_command_are_drawn_by_delta() {
    let mut ctx = setup_clone!();
    files(&ctx);

    let mut app = given(&mut ctx, &["grep", "-rn", "a contents", "."]);

    ctx.wait_for_state(&mut app, |_, app| drawn(app));
}

/// ctrl+r over an rg command given in a subdirectory replaces the matches it lists there, and
/// none elsewhere in the repository.
#[test]
fn ctrl_r_over_a_command_given_in_a_subdirectory_replaces_only_there() {
    if !super::pipeline_app_search::has_rg() {
        return;
    }
    let mut ctx = setup_clone!();
    fs::create_dir_all(ctx.dir.join("sub")).unwrap();
    fs::write(ctx.dir.join("top.txt"), "zzfoo\n").unwrap();
    fs::write(ctx.dir.join("sub").join("in.txt"), "zzfoo\n").unwrap();
    let mut args = crate::cli::try_parse_with(
        <crate::cli::Args as clap::CommandFactory>::command(),
        ["gitu", "--", "rg", "zzfoo"],
    )
    .unwrap();
    args.dir = Some(ctx.dir.join("sub"));
    let dir = ctx.dir.clone();
    let mut app = ctx.init_app_with_args(dir, args);
    ctx.wait_for_pipeline_app(&mut app, |pipeline_app| pipeline_app.matched() == 1);

    ctx.update(&mut app, keys("<ctrl+r>bar<enter>"));

    assert_eq!(
        fs::read_to_string(ctx.dir.join("sub").join("in.txt")).unwrap(),
        "bar\n",
        "{}",
        ctx.redact_buffer()
    );
    assert_eq!(
        fs::read_to_string(ctx.dir.join("top.txt")).unwrap(),
        "zzfoo\n"
    );
}

/// A command line given as one argument after `--` is read as a pipeline app's line is, so that a
/// pipeline can be given: it runs live, and its rows are what its last command makes them.
#[test]
fn a_pipeline_given_as_one_argument_runs_live() {
    let mut ctx = setup_clone!();
    files(&ctx);
    // Not sort, as Windows has a sort of its own, which runs in its place.
    let mut app = given(&mut ctx, &["ls zz-a.txt sub/zz-b.txt | tail -n 1"]);

    let pipeline_app = ctx.wait_for_pipeline_app(&mut app, |pipeline_app| {
        pipeline_app.items() == ["zz-a.txt"]
    });
    assert!(pipeline_app.state().runs_live, "{pipeline_app:#?}");
    assert_eq!(
        input_row(&ctx),
        "ls zz-a.txt sub/zz-b.txt | tail -n 1 | delta filter █"
    );

    ctx.update(&mut app, keys("<enter>"));

    assert!(
        ctx.redact_buffer().contains("a contents"),
        "{}",
        ctx.redact_buffer()
    );
}

/// One argument after `--` is a command line even without a pipe: its words are split as the
/// shell splits them.
#[test]
fn a_command_line_given_as_one_argument_is_split_into_words() {
    let mut ctx = setup_clone!();
    files(&ctx);
    let mut app = given(&mut ctx, &["ls 'zz-a.txt'"]);

    let pipeline_app = ctx.wait_for_pipeline_app(&mut app, |pipeline_app| {
        pipeline_app.items() == ["zz-a.txt"]
    });
    assert!(pipeline_app.state().runs_live, "{pipeline_app:#?}");
    assert_eq!(input_row(&ctx), "ls 'zz-a.txt' | delta filter █");
}

/// A command line given ending in the filter keeps its filter, whose terms filter the list.
#[test]
fn a_command_line_given_with_the_filter_is_filtered_by_it() {
    let mut ctx = setup_clone!();
    files(&ctx);
    let mut app = given(&mut ctx, &["ls zz-a.txt sub/zz-b.txt | delta filter zz-b"]);

    let pipeline_app = ctx.wait_for_pipeline_app(&mut app, |pipeline_app| {
        pipeline_app.items() == ["sub/zz-b.txt"]
    });
    assert!(pipeline_app.state().runs_live, "{pipeline_app:#?}");
    assert_eq!(
        input_row(&ctx),
        "ls zz-a.txt sub/zz-b.txt | delta filter zz-b█"
    );
}
