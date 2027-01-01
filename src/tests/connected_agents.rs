//! Agents connected to a review or workspace: those listening for messages, and those working on
//! one. Which of them a message goes to, and where the person sees them.

use super::*;
use super::{
    local_pr::{
        init_app, listen_args_in_background, listened, review_cli, review_cli_with_input,
        review_file, setup, still_listening, wait_for_listeners,
    },
    pr::screen_text,
};
use std::fs;

/// The threads' only thread's id.
fn thread_id(ctx: &TestContext) -> String {
    review_file(ctx)["threads"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

/// Draw the screen as at `after` from now.
fn draw_after(ctx: &mut TestContext, app: &mut crate::app::App, after: chrono::Duration) {
    let now = chrono::Local::now().fixed_offset() + after;
    app.screen().threads().unwrap().now.set(Some(now));
    app.screen_mut().redecorate();
    app.stage_redraw();
    app.update(&mut ctx.term, None).unwrap();
}

/// What a box on screen says from `text` to the end of the row.
fn row(ctx: &TestContext, text: &str) -> String {
    let screen = screen_text(ctx);
    let (_, after) = screen
        .split_once(text)
        .unwrap_or_else(|| panic!("no {text}:\n{screen}"));
    after.split('│').next().unwrap().to_owned()
}

#[test]
fn a_second_agent_cant_listen_under_a_name_in_use() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    let first = listen_args_in_background(&ctx.dir, &["--agent", "claude"]);
    wait_for_listeners(&ctx.dir, 1);

    let second = listen_args_in_background(&ctx.dir, &["--agent", "claude"]);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while !second.is_finished() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    let refused = second.is_finished();
    let mut app = init_app(&mut ctx);
    ctx.update(&mut app, keys("RRgg@@claude hi<enter>"));

    assert!(listened(first).contains("hi"));
    assert!(refused, "the second agent listens too");
    let error = second.join().unwrap().unwrap_err();
    assert!(error.contains("claude is already listening"), "{error}");
}

/// Listening to the workspace and to a review are different: one name can do both.
#[test]
fn a_name_can_listen_to_the_workspace_and_to_a_review() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    let workspace = listen_args_in_background(&ctx.dir, &["--workspace", "--agent", "claude"]);
    let review = listen_args_in_background(&ctx.dir, &["--base", "main", "--agent", "claude"]);
    wait_for_listeners(&ctx.dir, 2);

    let mut app = init_app(&mut ctx);
    ctx.update(&mut app, keys("RRgg@to the review<enter>"));
    assert!(listened(review).contains("to the review"));
    ctx.update(&mut app, keys("q.lines<enter>@to the workspace<enter>"));
    assert!(listened(workspace).contains("to the workspace"));
}

/// A message sent while the only agent works on another is for that agent, not for another that
/// listens before it does.
#[test]
fn a_message_goes_to_the_only_agent_connected_though_it_is_working() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    let mut app = init_app(&mut ctx);
    ctx.update(&mut app, keys("RRgg@first<enter>"));
    let printed = review_cli(&ctx.dir, &["listen", "--agent", "claude"]);
    assert!(printed.contains("--agent claude"), "{printed}");

    ctx.update(&mut app, keys("@second<enter>"));

    let codex = listen_args_in_background(&ctx.dir, &["--agent", "codex"]);
    wait_for_listeners(&ctx.dir, 1);
    assert!(still_listening(&codex), "codex took claude's message");
    let printed = review_cli(&ctx.dir, &["listen", "--agent", "claude"]);
    assert!(printed.contains("second"), "{printed}");
    ctx.update(&mut app, keys("@@codex bye<enter>"));
    listened(codex);
}

/// An agent that took a message long ago and has not been seen since is not connected, so that a
/// message waits for the first agent to listen.
#[test]
fn an_agent_not_seen_for_long_is_not_connected() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    let mut app = init_app(&mut ctx);
    ctx.update(&mut app, keys("RRgg@first<enter>"));
    review_cli(&ctx.dir, &["listen", "--agent", "claude"]);
    let long_ago = chrono::Local::now().fixed_offset() - chrono::Duration::hours(1);
    rusqlite::Connection::open(ctx.dir.join(".git/delta/delta.sqlite3"))
        .unwrap()
        .execute("UPDATE messages SET delivered_at = ?1", [long_ago])
        .unwrap();

    ctx.update(&mut app, keys("@second<enter>"));

    let codex = listen_args_in_background(&ctx.dir, &["--agent", "codex"]);
    assert!(listened(codex).contains("second"));
}

/// With several agents connected, a message that mentions none is refused, saying whom to mention.
#[test]
fn a_message_that_could_be_for_several_agents_is_refused() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    let claude = listen_args_in_background(&ctx.dir, &["--agent", "claude"]);
    let codex = listen_args_in_background(&ctx.dir, &["--agent", "codex"]);
    wait_for_listeners(&ctx.dir, 2);
    let mut app = init_app(&mut ctx);

    ctx.update(&mut app, keys("RRgg@look<enter>"));

    let screen = screen_text(&ctx);
    assert!(screen.contains("@claude or @codex"), "{screen}");
    assert!(still_listening(&claude) && still_listening(&codex));
    ctx.update(&mut app, keys("@@claude @codex bye<enter>"));
    let printed = listened(claude) + &listened(codex);
    assert!(!printed.contains("look"), "{printed}");
}

/// With several agents connected, a message about a thread goes to the one that last wrote in it.
#[test]
fn a_message_about_a_thread_goes_to_the_agent_in_it() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    let mut app = init_app(&mut ctx);
    ctx.update(&mut app, keys("RR/new<enter>ihello<ctrl+s>"));
    let thread = thread_id(&ctx);
    review_cli_with_input(&ctx.dir, &["reply", &thread, "--agent", "codex"], "hi").unwrap();
    let claude = listen_args_in_background(&ctx.dir, &["--agent", "claude"]);
    let codex = listen_args_in_background(&ctx.dir, &["--agent", "codex"]);
    wait_for_listeners(&ctx.dir, 2);

    ctx.update(&mut app, keys("gr/hello<enter>@and this?<enter>"));

    assert!(listened(codex).contains("and this?"));
    assert!(still_listening(&claude));
    ctx.update(&mut app, keys("@@claude bye<enter>"));
    listened(claude);
}

/// A comment saved with a message that could be for several agents is not saved: the box stays,
/// for the person to add a mention.
#[test]
fn a_comment_box_stays_when_its_message_could_be_for_several_agents() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    let claude = listen_args_in_background(&ctx.dir, &["--agent", "claude"]);
    let codex = listen_args_in_background(&ctx.dir, &["--agent", "codex"]);
    wait_for_listeners(&ctx.dir, 2);
    let mut app = init_app(&mut ctx);

    ctx.update(&mut app, keys("RR/new<enter>ilook @@"));

    let screen = screen_text(&ctx);
    assert!(screen.contains("@claude or @codex"), "{screen}");
    assert!(app.screen().threads().unwrap().editor.borrow().is_some());
    assert!(review_cli(&ctx.dir, &["show"]).find("look").is_none());
    ctx.update(&mut app, keys("@claude @codex@@"));
    assert!(app.screen().threads().unwrap().editor.borrow().is_none());
    listened(claude);
    listened(codex);
}

/// `threads comment --message` writes no comment when its message could be for several agents.
#[test]
fn threads_comment_writes_nothing_when_its_message_could_be_for_several_agents() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    let claude = listen_args_in_background(&ctx.dir, &["--agent", "claude"]);
    let codex = listen_args_in_background(&ctx.dir, &["--agent", "codex"]);
    wait_for_listeners(&ctx.dir, 2);

    for target in [&["--workspace"][..], &["--base", "main"]] {
        let args = [&["comment", "--message"][..], target].concat();
        let error = review_cli_with_input(&ctx.dir, &args, "look")
            .unwrap_err()
            .to_string();
        assert!(error.contains("@claude or @codex"), "{error}");
        let shown = review_cli(&ctx.dir, &[&["show"][..], target].concat());
        assert!(!shown.contains("look"), "{shown}");
    }

    let args = ["comment", "--message", "--workspace"];
    review_cli_with_input(&ctx.dir, &args, "@claude @codex bye").unwrap();
    listened(claude);
    listened(codex);
}

/// The top of a thread says which agent has the message about it, and what the agent is doing.
#[test]
fn a_threads_top_shows_its_agent() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    let mut app = init_app(&mut ctx);
    ctx.update(&mut app, keys("RR/new<enter>ihello<ctrl+s>"));
    let thread = thread_id(&ctx);
    let top = |ctx: &TestContext| row(ctx, "CI [");
    assert!(!top(&ctx).contains("listening"), "{}", top(&ctx));

    ctx.update(&mut app, keys("/hello<enter>@look<enter>"));
    assert!(top(&ctx).contains("no agent connected"), "{}", top(&ctx));

    review_cli(&ctx.dir, &["listen", "--agent", "claude"]);
    ctx.update(&mut app, keys("gr"));
    assert!(top(&ctx).contains("claude: working"), "{}", top(&ctx));
    draw_after(&mut ctx, &mut app, chrono::Duration::minutes(12));
    assert!(
        top(&ctx).contains("claude: last seen 12 minutes ago"),
        "{}",
        top(&ctx)
    );

    review_cli_with_input(&ctx.dir, &["reply", &thread, "--agent", "claude"], "ok").unwrap();
    let listen = listen_args_in_background(&ctx.dir, &["--agent", "claude"]);
    wait_for_listeners(&ctx.dir, 1);
    app.screen().threads().unwrap().now.set(None);
    ctx.update(&mut app, keys("gr"));
    assert!(top(&ctx).contains("claude: listening"), "{}", top(&ctx));

    ctx.update(&mut app, keys("@bye<enter>"));
    listened(listen);
    ctx.update(&mut app, keys("@@codex you too<enter>gr"));
    let top = top(&ctx);
    assert!(top.contains("claude: working"), "{top}");
    assert!(top.contains("codex: waiting"), "{top}");
}

/// The box a new thread is written in shows the agents connected.
#[test]
fn a_new_threads_box_shows_the_agents_connected() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    let mut app = init_app(&mut ctx);
    ctx.update(&mut app, keys("RR/new<enter>i"));
    let top = row(&ctx, "New comment on line");
    assert!(!top.contains("listening"), "{top}");
    ctx.update(&mut app, keys("<esc>"));

    let listen = listen_args_in_background(&ctx.dir, &["--agent", "claude"]);
    wait_for_listeners(&ctx.dir, 1);
    ctx.update(&mut app, keys("gr/new<enter>i"));
    let top = row(&ctx, "New comment on line");
    assert!(top.contains("claude: listening"), "{top}");

    ctx.update(&mut app, keys("look@@"));
    listened(listen);
    ctx.update(&mut app, keys("gr/added<enter>i"));
    let top = row(&ctx, "New comment on");
    assert!(top.contains("claude: working"), "{top}");
}

/// The status screen and the review's summary show an agent while it works, as while it listens,
/// and the status screen where it runs, once it has said.
#[test]
fn the_status_screen_and_summary_show_an_agent_while_it_works() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    let mut app = init_app(&mut ctx);
    ctx.update(&mut app, keys("RR/new<enter>ihello<ctrl+s>"));
    let thread = thread_id(&ctx);
    ctx.update(&mut app, keys("/hello<enter>@look<enter>"));
    review_cli(&ctx.dir, &["listen", "--agent", "claude"]);

    ctx.update(&mut app, keys("gg"));
    ctx.update(&mut app, keys("gr"));
    let screen = screen_text(&ctx);
    assert!(screen.contains("· working: claude"), "{screen}");

    review_cli_with_input(
        &ctx.dir,
        &[
            "progress",
            &thread,
            "--agent",
            "claude",
            "--agent-session",
            "%7",
        ],
        "Reading.",
    )
    .unwrap();
    ctx.update(&mut app, keys("qgr"));
    let screen = screen_text(&ctx);
    assert!(screen.contains("Connected agents"), "{screen}");
    assert!(screen.contains("claude · working · session %7"), "{screen}");

    review_cli_with_input(&ctx.dir, &["reply", &thread, "--agent", "claude"], "ok").unwrap();
    ctx.update(&mut app, keys("gr"));
    let screen = screen_text(&ctx);
    assert!(!screen.contains("Connected agents"), "{screen}");
}

/// A message about the whole review is not about a thread started after an agent took it, which
/// the agent was not given.
#[test]
fn a_thread_started_after_an_agent_took_a_message_doesnt_show_the_agent() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    let mut app = init_app(&mut ctx);
    ctx.update(&mut app, keys("RR/new<enter>ihello<ctrl+s>gg@look<enter>"));
    review_cli(&ctx.dir, &["listen", "--agent", "claude"]);
    ctx.update(&mut app, keys("gr"));
    let top = row(&ctx, "CI [");
    assert!(top.contains("claude: working"), "{top}");

    ctx.update(&mut app, keys("gg/@@ -0,0<enter>jilater<ctrl+s>"));

    let screen = screen_text(&ctx);
    assert!(screen.contains("later"), "{screen}");
    assert_eq!(screen.matches("claude: working").count(), 1, "{screen}");
}

/// An agent whose `listen` is killed, which leaves its record, stops showing as listening without
/// a key pressed.
#[test]
fn a_killed_listener_stops_showing() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    let mut app = init_app(&mut ctx);
    ctx.update(&mut app, keys("RR/new<enter>ihello<ctrl+s>"));
    let thread = thread_id(&ctx);
    review_cli_with_input(&ctx.dir, &["reply", &thread, "--agent", "claude"], "ok").unwrap();
    let dir = ctx.dir.join(".git/delta/review/listeners");
    fs::create_dir_all(&dir).unwrap();
    let lock = fs::File::create(dir.join("1-a.json.lock")).unwrap();
    lock.try_lock().unwrap();
    fs::write(
        dir.join("1-a.json"),
        r#"{"pid":1,"head":"feature","agent":"claude","started_at":"2026-01-01T00:00:00Z"}"#,
    )
    .unwrap();
    ctx.update(&mut app, keys("gr"));
    let top = row(&ctx, "CI [");
    assert!(top.contains("claude: listening"), "{top}");

    drop(lock);
    // A process another test is starting can hold the lock for a moment, as it is forked.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while row(&ctx, "CI [").contains("listening") {
        assert!(
            std::time::Instant::now() < deadline,
            "{}",
            screen_text(&ctx)
        );
        app.update(&mut ctx.term, None).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// Have the person choose `chosen`, `<session> <agent>`, when asked for a session.
fn choose(ctx: &mut TestContext, chosen: &str) {
    fs::write(ctx.dir.join(".git/chosen"), chosen).unwrap();
    let general = &mut ctx.config().general;
    let pick = "echo run >> .git/asked; cat .git/chosen";
    general.commands.insert("pick".to_owned(), pick.to_owned());
    general.choose_session = "pick".to_owned();
}

fn times_asked(ctx: &TestContext) -> usize {
    fs::read_to_string(ctx.dir.join(".git/asked"))
        .unwrap_or_default()
        .lines()
        .count()
}

/// An agent that took a message and stopped listening keeps no later message: with none listening,
/// it waits for the first to listen.
#[test]
fn a_message_isnt_kept_for_an_agent_that_took_another_and_stopped_listening() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    let mut app = init_app(&mut ctx);
    ctx.update(&mut app, keys("RRgg@first<enter>"));
    review_cli(&ctx.dir, &["listen", "--agent", "claude"]);

    ctx.update(&mut app, keys("@second<enter>"));

    let codex = listen_args_in_background(&ctx.dir, &["--agent", "codex"]);
    assert!(listened(codex).contains("second"));
}

/// With several agents listening, the person chooses the session a message goes to. A name with
/// `@` in the message is its text, and chooses nothing.
#[test]
fn with_several_agents_listening_the_session_is_chosen() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    let claude = listen_args_in_background(&ctx.dir, &["--agent", "claude"]);
    let codex = listen_args_in_background(&ctx.dir, &["--agent", "codex"]);
    wait_for_listeners(&ctx.dir, 2);
    choose(&mut ctx, "codex-session codex");
    let mut app = init_app(&mut ctx);

    ctx.update(&mut app, keys("RRgg@@claude look<enter>"));

    assert!(listened(codex).contains("@claude look"));
    assert!(still_listening(&claude));
    assert_eq!(times_asked(&ctx), 1);
    choose(&mut ctx, "claude-session claude");
    ctx.update(&mut app, keys("@bye<enter>"));
    listened(claude);
}

/// A thread's later messages go to its session: here, the agent that listened and answered in it,
/// though another is listening too.
#[test]
fn a_threads_messages_go_to_its_session() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    let mut app = init_app(&mut ctx);
    ctx.update(&mut app, keys("RR/new<enter>ihello<ctrl+s>"));
    let thread = thread_id(&ctx);
    let args = [
        "reply",
        &thread,
        "--agent",
        "codex",
        "--agent-session",
        "codex-session",
    ];
    review_cli_with_input(&ctx.dir, &args, "hi").unwrap();
    let claude = listen_args_in_background(&ctx.dir, &["--agent", "claude"]);
    wait_for_listeners(&ctx.dir, 1);

    ctx.update(&mut app, keys("gr/hello<enter>@and this?<enter>"));

    assert!(still_listening(&claude), "claude took codex's message");
    let codex = listen_args_in_background(&ctx.dir, &["--agent", "codex"]);
    assert!(listened(codex).contains("and this?"));
    choose(&mut ctx, "claude-session claude");
    ctx.update(&mut app, keys("gg@bye<enter>"));
    listened(claude);
}

/// An agent listens as a session, so that a message can be sent to it by choosing it: one that
/// can't say which session it is, and delta can't find, is refused.
#[test]
fn an_agent_that_listens_says_which_session_it_is() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    let github = super::pr::FakeGitHub::new("", "");
    let args = ["listen", "--agent", "claude"];
    let error =
        super::local_pr::review_cli_as_given(&ctx.dir, &args, "", std::sync::Arc::new(github))
            .unwrap_err()
            .to_string();
    assert!(error.contains("--agent-session"), "{error}");
}

/// The sessions listed to choose from include those of the agents listening, first.
#[test]
fn the_sessions_listed_include_those_listening() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    let codex = listen_args_in_background(&ctx.dir, &["--agent", "codex"]);
    wait_for_listeners(&ctx.dir, 1);

    let mut out = vec![];
    crate::threads::sessions::print(&Default::default(), &ctx.dir, &mut out).unwrap();

    let first: serde_json::Value =
        serde_json::from_str(String::from_utf8(out).unwrap().lines().next().unwrap()).unwrap();
    assert_eq!(first["session"], "codex-session");
    assert_eq!(first["agent"], "codex");
    assert_eq!(first["listening"], true);
    let mut app = init_app(&mut ctx);
    ctx.update(&mut app, keys("RRgg@bye<enter>"));
    listened(codex);
}
