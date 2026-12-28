//! prs, the app for choosing a GitHub PR to review.

use super::pr::{FakeGitHub, init_app, setup};
use super::*;
use crate::app::App;
use crate::tests::helpers::sh_path;
use std::sync::Arc;

/// The key the tests open prs with, which has no key of its own.
const KEY: char = 'W';

/// A stand-in for `gh`: `gh pr list` prints PR 7 and PR 8 as the prs app's source asks gh to,
/// `gh pr view` prints a PR's description as its preview asks, `gh issue list` prints issues 3
/// and 4 that match `--search`, `gh issue view` prints an issue and a comment as markdown, and
/// each run's arguments are recorded in `gh-args` beside it.
pub(super) fn fake_gh(ctx: &TestContext) -> String {
    let dir = ctx.dir.parent().unwrap().join("fake-gh");
    fs::create_dir_all(&dir).unwrap();
    let script = dir.join("gh");
    fs::write(
        &script,
        r##"echo "$*" >> "$(dirname "$0")/gh-args"
case "$1 $2" in
"pr list")
    echo '{"display":"#7 Add a feature (alice)","id":"7","number":"7","url":"https://github.com/o/r/pull/7"}'
    echo '{"display":"#8 Fix a bug (bob)","id":"8","number":"8","url":"https://github.com/o/r/pull/8"}'
    ;;
"pr view")
    for arg in "$@"; do case "$arg" in --web) exit 0 ;; esac; done
    printf '# PR %s\n\nThe description of %s\n' "$3" "$3"
    ;;
"issue list")
    query=""
    while [ $# -gt 0 ]; do case "$1" in --search) query="$2"; shift 2 ;; *) shift ;; esac; done
    echo '{"display":"#3 Crash on start (open, carol)","id":"3","number":"3","url":"https://github.com/o/r/issues/3"}' | grep -i -- "$query"
    echo '{"display":"#4 Slow search (closed, dave)","id":"4","number":"4","url":"https://github.com/o/r/issues/4"}' | grep -i -- "$query"
    exit 0
    ;;
"issue view")
    for arg in "$@"; do case "$arg" in --web) exit 0 ;; esac; done
    printf '# Issue %s\n\nWhat happened in %s\n\n## erin\n\nA comment on %s\n' "$3" "$3" "$3"
    ;;
esac
"##,
    )
    .unwrap();
    format!("sh {}", sh_path(&script))
}

/// What the stand-in for `gh` was asked, run by run.
pub(super) fn gh_args(ctx: &TestContext) -> Vec<String> {
    fs::read_to_string(ctx.dir.parent().unwrap().join("fake-gh").join("gh-args"))
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

/// The app on `main`, with GitHub's PR 7 the branch `feature`, prs on [`KEY`], and `gh` in prs'
/// commands the stand-in for it.
fn init_with_prs(ctx: &mut TestContext) -> (App, Arc<FakeGitHub>) {
    let github = setup(ctx);
    run(&ctx.dir, &["git", "checkout", "main"]);
    let gh = fake_gh(ctx);
    let config = ctx.config();
    config.general.markdown_renderer = super::markdown::fake_markdown_renderer();
    let prs = config.general.apps.get_mut("prs").unwrap();
    for value in prs.values_mut() {
        *value = value.replace("gh ", &format!("{gh} "));
    }
    config
        .general
        .diff_renderer
        .feature_keys
        .insert("prs".to_owned(), KEY.into());
    let app = init_app(ctx, &github);
    (app, github)
}

fn open(ctx: &mut TestContext, app: &mut App) {
    ctx.update(app, keys(&KEY.to_string()));
    ctx.wait_for_finder(app, |finder| finder.matched() == 2);
}

fn head_branch(ctx: &TestContext) -> String {
    run(&ctx.dir, &["git", "branch", "--show-current"])
        .trim()
        .to_owned()
}

#[test]
fn prs_lists_the_prs_and_the_filter_matches_titles_and_authors() {
    let mut ctx = setup_clone!();
    let (mut app, _github) = init_with_prs(&mut ctx);
    open(&mut ctx, &mut app);
    assert_eq!(
        ctx.finder().items(),
        ["#7 Add a feature (alice)", "#8 Fix a bug (bob)"]
    );

    ctx.update(&mut app, keys("bob"));
    let finder = ctx.wait_for_finder(&mut app, |finder| finder.matched() == 1);
    assert_eq!(finder.items(), ["#8 Fix a bug (bob)"]);

    ctx.update(&mut app, keys("<backspace><backspace><backspace>feature"));
    let finder = ctx.wait_for_finder(&mut app, |finder| finder.filter() == "feature");
    assert_eq!(finder.items(), ["#7 Add a feature (alice)"]);
}

#[test]
fn a_prs_preview_is_its_description() {
    let mut ctx = setup_clone!();
    let (mut app, _github) = init_with_prs(&mut ctx);
    open(&mut ctx, &mut app);

    ctx.update(&mut app, keys("<down>"));

    let finder = ctx.wait_for_finder(&mut app, |finder| {
        finder.preview_text().contains("The description of 8")
    });
    assert!(finder.preview_text().contains("═════"), "{finder:#?}");
}

#[test]
fn enter_checks_the_pr_out_and_opens_its_review() {
    let mut ctx = setup_clone!();
    let (mut app, github) = init_with_prs(&mut ctx);
    open(&mut ctx, &mut app);

    ctx.update(&mut app, keys("<enter>"));

    assert_eq!(head_branch(&ctx), "feature");
    assert!(github.asked_for.borrow().contains(&Some("7".to_owned())));
    let screen = ctx.redact_buffer();
    assert!(
        app.state.screens.last().unwrap().finder.is_none(),
        "{screen}"
    );
    assert!(screen.contains("lines.txt"), "{screen}");
    assert!(screen.contains("added.txt"), "{screen}");
    assert!(!screen.contains("main-only.txt"), "{screen}");
}

#[test]
fn reviewing_a_pr_over_uncommitted_changes_says_so_and_changes_nothing() {
    let mut ctx = setup_clone!();
    let (mut app, _github) = init_with_prs(&mut ctx);
    fs::write(ctx.dir.join("lines.txt"), "changed\n").unwrap();
    open(&mut ctx, &mut app);

    ctx.update(&mut app, keys("<enter>"));

    assert_eq!(head_branch(&ctx), "main");
    assert_eq!(
        fs::read_to_string(ctx.dir.join("lines.txt")).unwrap(),
        "changed\n"
    );
    let screen = ctx.redact_buffer();
    assert!(
        screen.contains("Cannot check out PR: working tree has uncommitted changes"),
        "{screen}"
    );
}

#[test]
fn ctrl_o_opens_the_pr_on_github() {
    let mut ctx = setup_clone!();
    let (mut app, _github) = init_with_prs(&mut ctx);
    open(&mut ctx, &mut app);

    ctx.update(&mut app, keys("<down><ctrl+o>"));

    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !gh_args(&ctx).iter().any(|args| args.contains("--web")) {
        assert!(std::time::Instant::now() < deadline, "{:?}", gh_args(&ctx));
        ctx.update(&mut app, vec![crossterm::event::Event::FocusGained]);
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let web: Vec<String> = gh_args(&ctx)
        .into_iter()
        .filter(|args| args.contains("--web"))
        .collect();
    assert_eq!(web, ["pr view --web 8"]);
}
