use super::*;

fn setup(ctx: TestContext) -> TestContext {
    commit(
        &ctx.dir,
        "file",
        "unchanged-top\noriginal\nunchanged-bottom\n",
    );
    commit(
        &ctx.dir,
        "file",
        "unchanged-top\nSELECT-THIS-LINE\nunchanged-bottom\n",
    );
    ctx
}

fn setup_shifted(ctx: TestContext) -> TestContext {
    // commit A: file with target line at position 2
    commit(&ctx.dir, "file", "top\nSELECT-THIS-LINE\nbottom\n");
    // commit B: prepends 5 lines, pushing SELECT-THIS-LINE to position 7 in HEAD
    commit(
        &ctx.dir,
        "file",
        "added1\nadded2\nadded3\nadded4\nadded5\ntop\nSELECT-THIS-LINE\nbottom\n",
    );
    ctx
}

fn setup_runs(ctx: TestContext) -> TestContext {
    commit(&ctx.dir, "file", "a1\na2\na3\n");
    commit(&ctx.dir, "file", "a1\na2\na3\nb1\nb2\n");
    ctx
}

/// `ctx` with the usual test renderer, which draws diffs, made to draw no blame.
fn drawing_no_blame(mut ctx: TestContext) -> TestContext {
    let awk = crate::tests::pager::annotating_renderer()[1].clone();
    ctx.config().general.diff_renderer.command = vec![
        "sh".into(),
        "-c".into(),
        r#"awk "$1" | sed -E '/[0-9a-f]{7,} \(/d'"#.into(),
        "sh".into(),
        awk,
    ];
    ctx
}

#[test]
fn blame_from_hunk() {
    snapshot!(setup(setup_clone!()), "ll<enter>B");
}

#[test]
fn blame_navigate_code_line() {
    snapshot!(setup(setup_clone!()), "ll<enter>B<ctrl+j>");
}

/// Where the renderer draws no blame, gitu draws it, with a header row per
/// commit, and enter on a header opens that commit.
#[test]
fn blame_enter_on_header() {
    snapshot!(
        drawing_no_blame(setup(setup_clone!())),
        "ll<enter>Bk<enter>"
    );
}

#[test]
fn blame_enter_on_code_line() {
    snapshot!(setup(setup_clone!()), "ll<enter>B<enter>");
}

#[test]
fn blame_re_blame_from_header() {
    snapshot!(drawing_no_blame(setup(setup_clone!())), "ll<enter>BB");
}

#[test]
fn blame_re_blame_from_code_line() {
    snapshot!(setup(setup_clone!()), "ll<enter>BB");
}

#[test]
fn blame_from_hunk_shifted_lines() {
    snapshot!(setup_shifted(setup_clone!()), "llj<enter>B");
}

/// Blame is drawn by the renderer, as git blame's output is by delta, one row
/// per line, in place of gitu's own drawing with a header row per commit.
#[test]
fn blame_lines_are_drawn_by_the_renderer() {
    let mut ctx = setup(setup_clone!());
    // The usual test renderer, with each line of git blame's output marked.
    let awk = crate::tests::pager::annotating_renderer()[1].clone();
    ctx.config().general.diff_renderer.command = vec![
        "sh".into(),
        "-c".into(),
        r#"awk "$1" | sed -E '/[0-9a-f]{7,} \(/s/$/ <blame row/'"#.into(),
        "sh".into(),
        awk,
    ];
    let mut app = ctx.init_app();
    ctx.update(&mut app, keys("ll<enter>B"));

    let screen = ctx.redact_buffer();
    let rows: Vec<&str> = screen
        .lines()
        .filter(|row| row.contains("<blame row"))
        .collect();
    assert_eq!(rows.len(), 3, "{screen}");
    assert!(rows[1].contains("SELECT-THIS-LINE"), "{screen}");
    assert!(!screen.contains("modify file"), "{screen}");
}

/// Blaming a file git does not have at the commit (a typo in `delta tui blame
/// <file>`) says what git said, rather than showing an empty blame.
#[test]
fn blaming_a_file_git_does_not_have_says_why() {
    let ctx = setup(setup_clone!());
    let repo = git2::Repository::open(&ctx.dir).unwrap();

    let error = crate::git::blame(
        &repo,
        &crate::git::BlameCommand::of_file("no-such-file", None),
    )
    .unwrap_err();

    assert!(
        error.to_string().contains("no such path 'no-such-file'"),
        "{error}"
    );
}

/// A renderer that fails to draw the blame leaves gitu's own drawing of it,
/// under what went wrong.
#[test]
fn a_renderer_that_fails_to_draw_blame_says_why() {
    let mut ctx = setup(setup_clone!());
    let awk = crate::tests::pager::annotating_renderer()[1].clone();
    ctx.config().general.diff_renderer.command = vec![
        "sh".into(),
        "-c".into(),
        "input=$(cat); case \"$input\" in *'(Author Name'*) \
         echo 'Invalid color or style attribute: line' >&2; exit 2;; esac; \
         printf '%s\\n' \"$input\" | awk \"$1\""
            .into(),
        "sh".into(),
        awk,
    ];
    let mut app = ctx.init_app();
    ctx.update(&mut app, keys("ll<enter>B"));

    let buffer = ctx.redact_buffer();
    assert!(
        buffer.contains("Invalid color or style attribute: line"),
        "{buffer}"
    );
    assert!(buffer.contains("SELECT-THIS-LINE"), "{buffer}");
}

/// The rows of the blame, without the screen's blank rows.
fn blame_rows(ctx: &mut TestContext, input: &str) -> Vec<String> {
    let mut app = ctx.init_app();
    ctx.update(&mut app, keys(input));
    ctx.redact_buffer()
        .lines()
        .filter(|row| row.contains("(Author Name"))
        .map(str::to_owned)
        .collect()
}

/// The lines a commit last changed form a run, which folds as one.
#[test]
fn blame_run_folds() {
    let mut ctx = setup_runs(setup_clone!());
    let rows = blame_rows(&mut ctx, "ll<enter>B<tab>");
    assert_eq!(rows.len(), 4, "{rows:#?}");
    assert!(
        rows[3].starts_with("▌") && rows[3].contains(" b1"),
        "{rows:#?}"
    );
}

/// alt+k and alt+j move from one commit's run of lines to the next.
#[test]
fn blame_moves_between_runs() {
    let mut ctx = setup_runs(setup_clone!());
    let rows = blame_rows(&mut ctx, "ll<enter>B<alt+k>");
    assert!(
        rows[0].starts_with("▌") && rows[0].contains(" a1 "),
        "{rows:#?}"
    );
    let rows = blame_rows(&mut ctx, "ll<enter>B<alt+k><alt+j>");
    assert!(
        rows[3].starts_with("▌") && rows[3].contains(" b1"),
        "{rows:#?}"
    );
}

/// `[pager] blame = delta tui`: `git blame` opens the blame screen, which asks
/// git what the user asked, here only lines 4 and 5.
#[test]
fn paging_git_blame_opens_the_blame_screen_for_the_command() {
    let mut ctx = setup_runs(setup_clone!());
    let mut app = ctx.init_app_as_pager_of(&["git", "blame", "-L", "4,5", "file"]);
    let rows: Vec<String> = ctx
        .redact_buffer()
        .lines()
        .filter(|row| row.contains("(Author Name"))
        .map(str::to_owned)
        .collect();
    assert_eq!(rows.len(), 2, "{rows:#?}");
    assert!(rows[0].contains(" b1"), "{rows:#?}");

    // The rows are the blame screen's: enter opens the commit of the line.
    ctx.update(&mut app, keys("<enter>"));
    let screen = ctx.redact_buffer();
    assert!(screen.contains("+b1"), "{screen}");
}

/// The file is named as the user named it, relative to where they ran git.
#[test]
fn paging_git_blame_in_a_subdirectory() {
    let ctx = setup_clone!();
    std::fs::create_dir(ctx.dir.join("sub")).unwrap();
    commit(&ctx.dir, "sub/file", "in-sub\n");
    let mut ctx = ctx;
    let mut app = ctx.init_app_as_pager_of_in(ctx.dir.join("sub"), &["git", "blame", "file"]);
    ctx.update(&mut app, keys("<enter>"));
    let screen = ctx.redact_buffer();
    assert!(screen.contains("+in-sub"), "{screen}");
}

/// Output meant for programs, not people, is paged as git wrote it.
#[test]
fn paging_git_blame_porcelain_shows_its_text() {
    let mut ctx = setup_runs(setup_clone!());
    ctx.init_app_as_pager_of(&["git", "blame", "--porcelain", "file"]);
    let screen = ctx.redact_buffer();
    assert!(screen.contains("author Author Name"), "{screen}");
}

/// Blaming again from a line last changed before the file was renamed blames
/// the file by the name it had then.
#[test]
fn re_blame_from_a_line_older_than_a_rename() {
    let mut ctx = setup_clone!();
    commit(&ctx.dir, "f", "a0\nx2\nx3\nx4\nx5\nx6\n");
    commit(&ctx.dir, "f", "a1\nx2\nx3\nx4\nx5\nx6\n");
    run(&ctx.dir, &["git", "mv", "f", "g"]);
    commit(&ctx.dir, "g", "a1\nx2\nx3\nx4\nx5\nx6\nb1\n");
    let mut app = ctx.init_app_as_pager_of(&["git", "blame", "g"]);
    ctx.update(&mut app, keys("B"));
    let screen = ctx.redact_buffer();
    assert!(screen.contains(") a0"), "{screen}");
}
