//! issues, the app for searching a repository's GitHub issues and opening one as a
//! markdown file.

use super::finder_prs::{fake_gh, gh_args};
use super::*;
use crate::app::App;

/// The key the tests open issues with, which has no key of its own.
const KEY: char = 'W';

/// The app, with issues on [`KEY`], and `gh` in its commands the stand-in for it.
fn init_with_issues(ctx: &mut TestContext) -> App {
    let gh = fake_gh(ctx);
    let config = ctx.config();
    config.general.markdown_renderer = super::markdown::fake_markdown_renderer();
    let issues = config.general.apps.get_mut("issues").unwrap();
    for value in issues.values_mut() {
        *value = value.replace("gh ", &format!("{gh} "));
    }
    config
        .general
        .diff_renderer
        .feature_keys
        .insert("issues".to_owned(), KEY.into());
    ctx.init_app()
}

/// Open issues and search for `query`, updating until `matched` issues match.
fn search(ctx: &mut TestContext, app: &mut App, query: &str, matched: usize) {
    ctx.update(app, keys(&format!("{KEY}{query}")));
    ctx.wait_for_finder(app, |finder| finder.matched() == matched);
}

#[test]
fn issues_searches_the_repositorys_issues_as_the_query_changes() {
    let mut ctx = setup_clone!();
    let mut app = init_with_issues(&mut ctx);

    search(&mut ctx, &mut app, "s", 2);
    assert_eq!(
        ctx.finder().items(),
        [
            "#3 Crash on start (open, carol)",
            "#4 Slow search (closed, dave)"
        ]
    );

    ctx.update(&mut app, keys("low"));
    let finder = ctx.wait_for_finder(&mut app, |finder| finder.matched() == 1);
    assert_eq!(
        finder.items(),
        ["#4 Slow search (closed, dave)"],
        "{}",
        ctx.redact_buffer()
    );
    assert!(
        gh_args(&ctx)
            .iter()
            .any(|args| args.starts_with("issue list") && args.contains("--search slow")),
        "{:?}",
        gh_args(&ctx)
    );
}

#[test]
fn an_issues_preview_is_the_issue_and_its_comments() {
    let mut ctx = setup_clone!();
    let mut app = init_with_issues(&mut ctx);
    search(&mut ctx, &mut app, "crash", 1);

    let finder = ctx.wait_for_finder(&mut app, |finder| {
        finder.preview_text().contains("A comment on 3")
    });

    assert!(
        finder.preview_text().contains("What happened in 3"),
        "{finder:#?}"
    );
}

/// enter writes the issue and its comments to a markdown file, and opens it in the file view,
/// where it can be discussed with an agent.
#[test]
fn enter_opens_the_issue_as_a_markdown_file() {
    let mut ctx = setup_clone!();
    let mut app = init_with_issues(&mut ctx);
    search(&mut ctx, &mut app, "crash", 1);

    ctx.update(&mut app, keys("<enter>"));

    let file = ctx
        .dir
        .join(".git")
        .join("delta")
        .join("issues")
        .join("3.md");
    assert!(
        fs::read_to_string(&file)
            .unwrap_or_default()
            .contains("A comment on 3"),
        "{}",
        ctx.redact_buffer()
    );
    assert!(app.state.screens.last().unwrap().finder.is_none());
    let screen = ctx.redact_buffer();
    assert!(screen.contains("What happened in 3"), "{screen}");
}

#[test]
fn ctrl_o_opens_the_issue_on_github() {
    let mut ctx = setup_clone!();
    let mut app = init_with_issues(&mut ctx);
    search(&mut ctx, &mut app, "crash", 1);

    ctx.update(&mut app, keys("<ctrl+o>"));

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
    assert_eq!(web, ["issue view --web 3"]);
}
