//! Agents delta tui starts itself, over the Agent Client Protocol (ACP), from `agent` in config: a
//! turn for each message, in a session of the thread's. The agent here is a shell script.

use super::*;
use super::{
    local_pr::{
        init_app, listen_args_in_background, listened, review_cli_with_input, review_file, setup,
        wait_for_listeners,
    },
    pr::screen_text,
};
use std::fs;

/// An ACP agent. It logs each line it is sent to `.git/agent-log`, and does what `$DO` says when
/// prompted. `$CAN` is its capabilities, if not to resume and fork sessions.
const AGENT: &str = r#"
say() { printf '%s\n' "$1"; }
update() { say "{\"jsonrpc\":\"2.0\",\"method\":\"session/update\",\"params\":{\"sessionId\":\"s\",\"update\":$1}}"; }
text() { update "{\"sessionUpdate\":\"agent_message_chunk\",\"content\":{\"type\":\"text\",\"text\":\"$1\"}}"; }
answer() { say "{\"jsonrpc\":\"2.0\",\"id\":$id,\"result\":$1}"; }
fail() { say "{\"jsonrpc\":\"2.0\",\"id\":$id,\"error\":{\"code\":-32000,\"message\":\"$1\"}}"; }
while IFS= read -r line; do
    printf '%s\n' "$line" >> .git/agent-log
    id=$(printf '%s\n' "$line" | sed 's/^{"id":\([0-9]*\),.*/\1/')
    case $line in
    *'"method":"initialize"'*)
        [ -n "$CAN" ] || CAN='"sessionCapabilities":{"resume":{},"fork":{}}'
        answer "{\"protocolVersion\":${VERSION:-1},\"agentCapabilities\":{$CAN}}" ;;
    *'"method":"session/new"'*)
        if [ "$DO" = login ]; then fail 'Log in first'; else answer '{"sessionId":"new-1"}'; fi ;;
    *'"method":"session/fork"'*) answer '{"sessionId":"fork-1"}' ;;
    *'"method":"session/resume"'*)
        if [ "$DO" = gone ]; then fail 'No such session'; else answer '{}'; fi ;;
    *'"method":"session/load"'*) text 'OLD HISTORY'; answer '{}' ;;
    *'"method":"session/prompt"'*)
        prompt=$id
        case $DO in
        crash) echo 'out of memory' >&2; exit 3 ;;
        ask)
            say '{"jsonrpc":"2.0","id":900,"method":"session/request_permission","params":{"sessionId":"s","toolCall":{"toolCallId":"t","title":"rm everything"},"options":[{"optionId":"yes","name":"Yes","kind":"allow_once"},{"optionId":"no","name":"No","kind":"reject_once"}]}}'
            continue ;;
        slow)
            text 'Thinking it over'
            while [ ! -f .git/release ]; do sleep 0.02; done ;;
        esac
        text 'I will look.'
        update '{"sessionUpdate":"tool_call","toolCallId":"t","title":"Read lines.txt"}'
        text 'It is '
        text 'fine.'
        answer '{"stopReason":"end_turn"}' ;;
    *'"id":900'*) id=$prompt; text 'Then I stop.'; answer '{"stopReason":"end_turn"}' ;;
    esac
done
if [ "$DO" = linger ]; then sleep 1; echo exited >> .git/exited; fi
"#;

/// Have delta tui start the agent under each of `names`, with `vars` set.
fn with_agents(ctx: &mut TestContext, names: &[&str], vars: &str) {
    fs::write(ctx.dir.join(".git/agent.sh"), AGENT).unwrap();
    ctx.config().general.agents = names
        .iter()
        .map(|name| ((*name).to_owned(), format!("{vars} sh .git/agent.sh")))
        .collect();
}

/// What the agent was sent, as JSON.
fn sent(ctx: &TestContext) -> Vec<serde_json::Value> {
    fs::read_to_string(ctx.dir.join(".git/agent-log"))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

/// The methods the agent was sent.
fn methods(ctx: &TestContext) -> Vec<String> {
    sent(ctx)
        .iter()
        .filter_map(|m| Some(m["method"].as_str()?.to_owned()))
        .collect()
}

/// The text of the prompts the agent was sent.
fn prompts(ctx: &TestContext) -> Vec<String> {
    sent(ctx)
        .iter()
        .filter(|m| m["method"] == "session/prompt")
        .map(|m| {
            m["params"]["prompt"][0]["text"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect()
}

fn comments(ctx: &TestContext) -> Vec<serde_json::Value> {
    review_file(ctx)["threads"][0]["comments"]
        .as_array()
        .unwrap()
        .clone()
}

/// `@@` with no agent connected starts the configured one: it asks which session to start from,
/// and with none given starts a new one. The agent's last words are its reply.
#[test]
fn a_comment_with_a_message_starts_the_agent() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["claude"], "");
    let mut app = init_app(&mut ctx);

    ctx.update(&mut app, keys("RR/new<enter>iis this right?@@"));
    assert_eq!(ctx.prompt_line(), "Send to claude session (new): |");
    ctx.update(&mut app, keys("@@<enter>"));

    assert_eq!(
        methods(&ctx),
        ["initialize", "session/new", "session/prompt"]
    );
    let new = &sent(&ctx)[1]["params"];
    let dir = std::path::PathBuf::from(new["cwd"].as_str().unwrap());
    assert_eq!(dir.canonicalize().unwrap(), ctx.dir.canonicalize().unwrap());
    let prompt = &prompts(&ctx)[0];
    assert!(prompt.contains("is this right?"), "{prompt}");
    assert!(prompt.contains("Answer directly"), "{prompt}");
    let comments = comments(&ctx);
    assert_eq!(comments.len(), 2, "{comments:?}");
    assert_eq!(comments[1]["body"], "It is fine.");
    assert_eq!(comments[1]["agent"], "claude");
    assert_eq!(comments[1]["session"], "acp:new-1");
    let screen = screen_text(&ctx);
    assert!(screen.contains("It is fine."), "{screen}");
    assert!(!screen.contains("claude: working"), "{screen}");
}

/// `esc` when asked for the session leaves the comment in its box, and starts nothing.
#[test]
fn esc_at_the_session_prompt_leaves_the_comment_in_its_box() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["claude"], "");
    let mut app = init_app(&mut ctx);

    ctx.update(&mut app, keys("RR/new<enter>ihello@@<esc>"));

    let threads = app.screen().threads().unwrap();
    let text = threads
        .editor
        .borrow()
        .as_ref()
        .map(|e| e.text.value().to_owned());
    assert_eq!(text.as_deref(), Some("hello"));
    assert!(sent(&ctx).is_empty());
}

/// A session given is continued itself. It has not seen the thread, so it is given what the
/// comment is on with the comment. Later messages in the thread continue it too.
#[test]
fn a_session_given_is_continued() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["claude"], "");
    let mut app = init_app(&mut ctx);

    ctx.update(&mut app, keys("RR/new<enter>ihello@@abc-123<enter>"));

    assert_eq!(
        methods(&ctx),
        ["initialize", "session/resume", "session/prompt"]
    );
    assert_eq!(sent(&ctx)[1]["params"]["sessionId"], "abc-123");
    assert_eq!(sent(&ctx)[2]["params"]["sessionId"], "abc-123");
    let prompt = &prompts(&ctx)[0];
    for told in ["hello", "lines.txt", "new", "Answer directly"] {
        assert!(prompt.contains(told), "{told}: {prompt}");
    }
    assert_eq!(comments(&ctx)[1]["session"], "acp:abc-123");

    ctx.update(&mut app, keys("/hello<enter>@and now?<enter>"));

    assert_eq!(methods(&ctx)[4], "session/resume");
    assert_eq!(sent(&ctx)[4]["params"]["sessionId"], "abc-123");
    assert_eq!(comments(&ctx)[2]["session"], "acp:abc-123");
}

/// An agent that can only load sessions continues the one given: its history is not in the reply.
#[test]
fn an_agent_that_cant_fork_continues_a_session_given() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["copilot"], "CAN='\"loadSession\":true'");
    let mut app = init_app(&mut ctx);

    ctx.update(&mut app, keys("RR/new<enter>ihello@@abc-123<enter>"));

    assert_eq!(
        methods(&ctx),
        ["initialize", "session/load", "session/prompt"]
    );
    assert_eq!(sent(&ctx)[1]["params"]["sessionId"], "abc-123");
    let bodies: Vec<_> = comments(&ctx).iter().map(|c| c["body"].clone()).collect();
    assert_eq!(bodies, ["hello", "It is fine."]);
}

/// A session chosen as `copy` is left as it is: the thread has a copy of it.
#[test]
fn a_session_chosen_to_copy_is_forked() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["agy", "claude"], "");
    with_session_command(&mut ctx, "abc-123 claude copy", 0);
    let mut app = init_app(&mut ctx);

    ctx.update(&mut app, keys("RR/new<enter>ihello@@"));

    assert_eq!(
        methods(&ctx),
        ["initialize", "session/fork", "session/prompt"]
    );
    assert_eq!(sent(&ctx)[1]["params"]["sessionId"], "abc-123");
    assert_eq!(sent(&ctx)[2]["params"]["sessionId"], "fork-1");
    assert_eq!(comments(&ctx)[1]["session"], "acp:fork-1");

    ctx.update(&mut app, keys("/hello<enter>@and now?<enter>"));

    assert_eq!(methods(&ctx)[4], "session/resume");
    assert_eq!(sent(&ctx)[4]["params"]["sessionId"], "fork-1");
}

/// What an agent can't do with a session is refused, rather than done another way.
#[test]
fn an_agent_that_cant_copy_or_continue_a_session_says_so() {
    for (can, chosen, why) in [
        ("loadSession", "abc-123 claude copy", "can't copy a session"),
        ("other", "abc-123 claude", "can't continue a session"),
    ] {
        let mut ctx = setup_clone!();
        setup(&mut ctx);
        with_agents(&mut ctx, &["claude"], &format!("CAN='\"{can}\":true'"));
        with_session_command(&mut ctx, chosen, 0);
        let mut app = init_app(&mut ctx);

        ctx.update(&mut app, keys("RR/new<enter>ihello@@"));

        let screen = screen_text(&ctx);
        assert!(screen.contains(why), "{screen}");
        assert!(!screen.contains("new thread"), "{screen}");
        assert_eq!(methods(&ctx), ["initialize"]);
        assert_eq!(comments(&ctx).len(), 1);
    }
}

/// A session given that the agent doesn't have is not the thread's: another can be given.
#[test]
fn a_session_given_that_cant_be_continued_can_be_given_again() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["claude"], "DO=gone");
    let mut app = init_app(&mut ctx);

    ctx.update(&mut app, keys("RR/new<enter>ihello@@abc-123<enter>"));

    let screen = screen_text(&ctx);
    assert!(screen.contains("No such session"), "{screen}");
    assert!(screen.contains("abc-123"), "{screen}");
    assert!(!screen.contains("new thread"), "{screen}");
    assert_eq!(comments(&ctx).len(), 1);

    ctx.update(&mut app, keys("/hello<enter>@again<enter>"));
    assert_eq!(ctx.prompt_line(), "Send to claude session (new): |");
}

/// A later message in the thread continues its session, without asking, though another agent
/// listens.
#[test]
fn a_later_message_continues_the_threads_session() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["agy", "claude"], "");
    let mut app = init_app(&mut ctx);
    ctx.update(&mut app, keys("RR/new<enter>i@claude hello@@<enter>"));
    let codex = listen_args_in_background(&ctx.dir, &["--agent", "codex"]);
    wait_for_listeners(&ctx.dir, 1);

    ctx.update(&mut app, keys("/hello<enter>@and now?<enter>"));

    assert_eq!(
        methods(&ctx)[3..],
        ["initialize", "session/resume", "session/prompt"]
    );
    assert_eq!(sent(&ctx)[4]["params"]["sessionId"], "new-1");
    assert!(prompts(&ctx)[1].contains("and now?"));
    ctx.update(&mut app, keys("@@codex bye<enter>"));
    listened(codex);
}

/// An agent that can load a session but not resume it, as Copilot, sends its history, which is
/// not part of the reply.
#[test]
fn a_loaded_sessions_history_is_not_in_the_reply() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["copilot"], "CAN='\"loadSession\":true'");
    let mut app = init_app(&mut ctx);
    ctx.update(&mut app, keys("RR/new<enter>ihello@@<enter>"));

    ctx.update(&mut app, keys("/hello<enter>@and now?<enter>"));

    assert_eq!(methods(&ctx)[4], "session/load");
    let bodies: Vec<_> = comments(&ctx).iter().map(|c| c["body"].clone()).collect();
    assert_eq!(bodies, ["hello", "It is fine.", "It is fine."]);
}

/// An agent listening, as in a terminal, is preferred to starting one, unless one is mentioned.
#[test]
fn a_listening_agent_is_preferred_to_starting_one() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["claude"], "");
    let listen = listen_args_in_background(&ctx.dir, &["--agent", "codex"]);
    wait_for_listeners(&ctx.dir, 1);
    let mut app = init_app(&mut ctx);

    ctx.update(&mut app, keys("RR/new<enter>i@claude hello@@<enter>"));
    assert_eq!(prompts(&ctx).len(), 1);
    ctx.update(&mut app, keys("gg/added<enter>iover here@@"));

    assert!(listened(listen).contains("over here"));
    assert_eq!(prompts(&ctx).len(), 1);
}

/// With several agents to start, and none in the thread, one has to be mentioned.
#[test]
fn a_message_that_could_start_several_agents_is_refused() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["claude", "agy"], "");
    let mut app = init_app(&mut ctx);

    ctx.update(&mut app, keys("RR/new<enter>ihello@@"));

    let screen = screen_text(&ctx);
    assert!(screen.contains("@agy or @claude"), "{screen}");
    assert!(app.screen().threads().unwrap().editor.borrow().is_some());
}

/// delta tui allows nothing the agent asks permission for, and says so in the reply.
#[test]
fn permission_the_agent_asks_for_is_refused() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["claude"], "DO=ask");
    let mut app = init_app(&mut ctx);

    ctx.update(&mut app, keys("RR/new<enter>ihello@@<enter>"));

    let answer = sent(&ctx).into_iter().find(|m| m["id"] == 900).unwrap();
    assert_eq!(answer["result"]["outcome"]["optionId"], "no", "{answer}");
    let reply = comments(&ctx)[1]["body"].as_str().unwrap().to_owned();
    assert!(reply.starts_with("Then I stop."), "{reply}");
    assert!(
        reply.contains("Permission refused: rm everything"),
        "{reply}"
    );
}

/// An agent that can't be run, or fails, says why, and the comment is kept.
#[test]
fn an_agent_that_fails_says_why() {
    for (vars, why) in [
        ("DO=login", "Couldn't run claude: Log in first"),
        ("DO=crash", "out of memory"),
        ("VERSION=9", "version 9"),
        ("no-such-command;", "claude"),
    ] {
        let mut ctx = setup_clone!();
        setup(&mut ctx);
        with_agents(&mut ctx, &["claude"], vars);
        if vars.contains("no-such") {
            ctx.config()
                .general
                .agents
                .insert("claude".to_owned(), "no-such-command".to_owned());
        }
        let mut app = init_app(&mut ctx);

        ctx.update(&mut app, keys("RR/new<enter>ihello@@<enter>"));

        let screen = screen_text(&ctx);
        assert!(screen.contains("Couldn't run claude"), "{vars}: {screen}");
        assert!(screen.contains(why), "{vars}: {screen}");
        assert!(!screen.contains("claude: working"), "{vars}: {screen}");
        assert_eq!(comments(&ctx).len(), 1, "{vars}");
    }
}

#[test]
fn a_session_that_has_gone_says_what_to_do() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["claude"], "DO=gone");
    let mut app = init_app(&mut ctx);
    ctx.update(&mut app, keys("RR/new<enter>ihello@@<enter>"));

    ctx.update(&mut app, keys("/hello<enter>@again<enter>"));

    let screen = screen_text(&ctx);
    assert!(screen.contains("No such session"), "{screen}");
    assert!(screen.contains("new thread"), "{screen}");
}

/// A message about the whole review gives the agent the commands to reply in its threads, with
/// its session, so that a message in one of those threads continues it. What it says last is its
/// answer.
#[test]
fn a_message_about_the_review_starts_the_agent() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["claude"], "");
    let mut app = init_app(&mut ctx);
    ctx.update(&mut app, keys("RR/new<enter>ihello<ctrl+s>"));
    let thread = review_file(&ctx)["threads"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    ctx.update(&mut app, keys("gg@review it<enter><enter>"));

    let prompt = &prompts(&ctx)[0];
    assert!(
        prompt.contains("--agent claude --agent-session acp:new-1"),
        "{prompt}"
    );
    assert_eq!(
        review_file(&ctx)["messages"][0]["answer"]["body"],
        "It is fine."
    );

    review_cli_with_input(
        &ctx.dir,
        &[
            "reply",
            &thread,
            "--agent",
            "claude",
            "--agent-session",
            "acp:new-1",
        ],
        "look here",
    )
    .unwrap();
    ctx.update(&mut app, keys("gr/look here<enter>@why?<enter>"));
    assert_eq!(methods(&ctx)[4], "session/resume");
}

/// Draw until `done`, or fail after 5 seconds.
fn wait_until(
    ctx: &mut TestContext,
    app: &mut crate::app::App,
    done: impl Fn(&TestContext, &crate::app::App) -> bool,
) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        ctx.update(app, vec![crossterm::event::Event::FocusGained]);
        if done(ctx, app) {
            return;
        }
        assert!(std::time::Instant::now() < deadline, "{}", screen_text(ctx));
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
}

/// An app that doesn't wait for the agents it starts, on the review's screen.
fn async_app(ctx: &mut TestContext) -> crate::app::App {
    let mut app = ctx.init_app_streaming_with_args(Default::default());
    wait_until(ctx, &mut app, |_, app| !app.screen().is_drawing());
    ctx.update(&mut app, keys("RR"));
    wait_until(ctx, &mut app, |_, app| !app.screen().is_drawing());
    app
}

/// What the agent says shows as it works, and another message to its session is refused, as a
/// session can't be used by two at once.
#[test]
fn an_agent_shows_its_progress_and_takes_one_message_at_a_time() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["claude"], "DO=slow");
    let mut app = async_app(&mut ctx);

    ctx.update(&mut app, keys("/new<enter>ihello@@<enter>"));
    wait_until(&mut ctx, &mut app, |ctx, _| {
        screen_text(ctx).contains("Thinking it over")
    });
    assert!(screen_text(&ctx).contains("claude: working"));
    ctx.update(&mut app, keys("/hello<enter>@more<enter>"));
    let screen = screen_text(&ctx);
    assert!(
        screen.contains("claude is still working. Wait for"),
        "{screen}"
    );

    fs::write(ctx.dir.join(".git/release"), "").unwrap();
    wait_until(&mut ctx, &mut app, |ctx, app| {
        screen_text(ctx).contains("It is fine.") && app.state.running_messages.is_empty()
    });
    assert!(!screen_text(&ctx).contains("Thinking it over"));
    assert_eq!(prompts(&ctx).len(), 1);
}

/// `ctrl+c` stops the agent. What it had said stays, with its session, for the next message to
/// continue.
// Unix only, as cancelling does nothing on Windows.
#[cfg(unix)]
#[test]
fn a_cancelled_agent_can_be_continued() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["claude"], "DO=slow");
    let mut app = async_app(&mut ctx);
    ctx.update(&mut app, keys("/new<enter>ihello@@<enter>"));
    wait_until(&mut ctx, &mut app, |ctx, _| {
        screen_text(ctx).contains("Thinking it over")
    });

    ctx.update(&mut app, keys("/hello<enter><ctrl+c>"));
    wait_until(&mut ctx, &mut app, |ctx, app| {
        screen_text(ctx).contains("Agent cancelled") && app.state.running_messages.is_empty()
    });

    assert!(!screen_text(&ctx).contains("claude: working"));
    fs::write(ctx.dir.join(".git/release"), "").unwrap();
    ctx.update(&mut app, keys("@go on<enter>"));
    wait_until(&mut ctx, &mut app, |ctx, _| {
        screen_text(ctx).contains("It is fine.")
    });
    assert_eq!(methods(&ctx)[4], "session/resume");
}

/// A message sent once an agent has answered, but before it has exited, waits for that, as its
/// session is not free until then.
#[test]
fn a_message_sent_as_an_agent_exits_is_sent_once_it_has() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["claude"], "DO=linger");
    let mut app = async_app(&mut ctx);
    ctx.update(&mut app, keys("/new<enter>ihello@@<enter>"));
    wait_until(&mut ctx, &mut app, |ctx, _| {
        screen_text(ctx).contains("It is fine.")
    });
    assert!(!ctx.dir.join(".git/exited").exists());

    ctx.update(&mut app, keys("/hello<enter>@and now?<enter>"));

    let screen = screen_text(&ctx);
    assert!(!screen.contains("still working"), "{screen}");
    assert!(ctx.dir.join(".git/exited").exists());
    wait_until(&mut ctx, &mut app, |ctx, _| comments(ctx).len() == 3);
}

/// Quitting stops the agents delta tui started, keeping what they had said and their sessions.
#[test]
fn quitting_stops_the_agents_started() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["claude"], "DO=slow");
    let mut app = async_app(&mut ctx);
    ctx.update(&mut app, keys("/new<enter>ihello@@<enter>"));
    wait_until(&mut ctx, &mut app, |ctx, _| {
        screen_text(ctx).contains("Thinking it over")
    });

    app.stop_agents().unwrap();

    let file = review_file(&ctx);
    assert!(file["messages"][0]["done_at"].is_string(), "{file}");
    assert_eq!(comments(&ctx)[1]["session"], "acp:new-1");
    // On Windows, it ends when its stdin closes.
    fs::write(ctx.dir.join(".git/release"), "").unwrap();
}

/// Have sessions chosen in the command `pick`, which prints `prints`, then exits with `status`.
fn with_session_command(ctx: &mut TestContext, prints: &str, status: i32) {
    let general = &mut ctx.config().general;
    general.commands.insert(
        "pick".to_owned(),
        format!("echo run >> .git/session-command-log; printf '{prints}'; exit {status}"),
    );
    general.choose_session = Some("pick".to_owned());
}

/// How many times the command that chooses a session has run.
fn times_asked(ctx: &TestContext) -> usize {
    read(ctx, "session-command-log").lines().count()
}

/// The text of the comment box, if it is open.
fn box_text(app: &crate::app::App) -> Option<String> {
    let threads = app.screen().threads().unwrap();
    let editor = threads.editor.borrow();
    editor.as_ref().map(|editor| editor.text.value().to_owned())
}

/// The command sessions are chosen in prints a session's id and its agent's name: that agent continues
/// it, though there are others, with none mentioned. Later messages in the thread don't ask again.
#[test]
fn session_command_says_which_session_and_agent_to_start() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["agy", "claude"], "");
    with_session_command(&mut ctx, "abc-123 claude\\n", 0);
    let mut app = init_app(&mut ctx);

    ctx.update(&mut app, keys("RR/new<enter>ihello@@"));

    assert_eq!(sent(&ctx)[1]["method"], "session/resume");
    assert_eq!(sent(&ctx)[1]["params"]["sessionId"], "abc-123");
    assert_eq!(comments(&ctx)[1]["agent"], "claude");
    let screen = screen_text(&ctx);
    assert!(screen.contains("It is fine."), "{screen}");

    ctx.update(&mut app, keys("/hello<enter>@and now?<enter>"));
    assert_eq!(methods(&ctx)[4], "session/resume");
    assert_eq!(comments(&ctx)[2]["agent"], "claude");
    assert_eq!(times_asked(&ctx), 1);
}

#[test]
fn session_command_can_ask_for_a_new_session() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["agy", "claude"], "");
    with_session_command(&mut ctx, "new agy\\n", 0);
    let mut app = init_app(&mut ctx);

    ctx.update(&mut app, keys("RR/new<enter>ihello@@"));

    assert_eq!(methods(&ctx)[1], "session/new");
    assert_eq!(comments(&ctx)[1]["agent"], "agy");
}

/// The agent's name isn't needed if only one can be started.
#[test]
fn session_command_need_not_name_the_only_agent() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["claude"], "");
    with_session_command(&mut ctx, "abc-123", 0);
    let mut app = init_app(&mut ctx);

    ctx.update(&mut app, keys("RR/new<enter>ihello@@"));

    assert_eq!(sent(&ctx)[1]["params"]["sessionId"], "abc-123");
}

/// A command that prints nothing, or that the person leaves as fzf is left, with status 130, sends
/// nothing, says nothing is wrong, and leaves the comment in its box.
#[test]
fn choosing_no_session_leaves_the_comment_in_its_box() {
    for status in [0, 130] {
        let mut ctx = setup_clone!();
        setup(&mut ctx);
        with_agents(&mut ctx, &["agy", "claude"], "");
        with_session_command(&mut ctx, "", status);
        let mut app = init_app(&mut ctx);

        ctx.update(&mut app, keys("RR/new<enter>ihello@@"));

        assert_eq!(times_asked(&ctx), 1);
        assert_eq!(box_text(&app).as_deref(), Some("hello"), "{status}");
        assert!(sent(&ctx).is_empty());
        let screen = screen_text(&ctx);
        assert!(!screen.contains("Couldn't"), "{status}: {screen}");
    }
}

/// What is wrong with the command, or with what it prints, is said, and the comment stays in its
/// box.
#[test]
fn a_session_command_that_goes_wrong_says_so() {
    for (prints, status, why) in [
        ("", 3, "pick failed"),
        ("abc-123", 0, "agent's name after the session's id"),
        ("abc-123 codex", 0, "codex isn't one of"),
        ("a b c d", 0, "is not a session"),
        ("abc-123 claude other", 0, "is not a session"),
        ("new claude copy", 0, "is not a session"),
    ] {
        let mut ctx = setup_clone!();
        setup(&mut ctx);
        with_agents(&mut ctx, &["agy", "claude"], "");
        with_session_command(&mut ctx, prints, status);
        let mut app = init_app(&mut ctx);

        ctx.update(&mut app, keys("RR/new<enter>ihello@@"));

        let screen = screen_text(&ctx);
        assert!(screen.contains(why), "{prints:?} {status}: {screen}");
        assert_eq!(box_text(&app).as_deref(), Some("hello"));
        assert!(sent(&ctx).is_empty());
    }
}

/// An agent that is mentioned is the one the message is for: another's session is refused.
#[test]
fn a_session_of_another_agent_than_the_one_mentioned_is_refused() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["agy", "claude"], "");
    with_session_command(&mut ctx, "abc-123 agy", 0);
    let mut app = init_app(&mut ctx);

    ctx.update(&mut app, keys("RR/new<enter>i@claude hello@@"));

    let screen = screen_text(&ctx);
    assert!(screen.contains("the message is for claude"), "{screen}");
    assert!(sent(&ctx).is_empty());
}

/// While an agent delta tui started works in one thread, a comment on another still asks for a
/// session.
#[test]
fn a_started_agent_at_work_doesnt_take_another_threads_message() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["agy", "claude"], "DO=slow");
    with_session_command(&mut ctx, "new claude", 0);
    let mut app = async_app(&mut ctx);
    ctx.update(&mut app, keys("/new<enter>ihello@@"));
    wait_until(&mut ctx, &mut app, |ctx, _| {
        screen_text(ctx).contains("Thinking it over")
    });

    ctx.update(&mut app, keys("gg/added<enter>iover here@@"));

    assert_eq!(times_asked(&ctx), 2);
    fs::write(ctx.dir.join(".git/release"), "").unwrap();
}

/// A session that an agent delta tui started is working in is refused when it is chosen for another
/// thread, however it is to be sent to, and the comment stays in its box.
#[test]
fn a_session_at_work_in_another_thread_is_refused() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["agy", "claude"], "DO=slow");
    let choose = |ctx: &TestContext, chosen: &str| {
        fs::write(ctx.dir.join(".git/chosen"), chosen).unwrap();
    };
    with_session_command(&mut ctx, "", 0);
    let general = &mut ctx.config().general;
    let pick = "echo run >> .git/session-command-log; cat .git/chosen";
    general.commands.insert("pick".to_owned(), pick.to_owned());
    general.live_session_command = Some("cat".to_owned());
    choose(&ctx, "abc-123 claude");
    let mut app = async_app(&mut ctx);
    ctx.update(&mut app, keys("/new<enter>ihello@@"));
    wait_until(&mut ctx, &mut app, |ctx, _| {
        screen_text(ctx).contains("Thinking it over")
    });

    ctx.update(&mut app, keys("gg/added<enter>iover here@@"));
    let screen = screen_text(&ctx);
    assert!(screen.contains("claude is still working"), "{screen}");
    assert_eq!(box_text(&app).as_deref(), Some("over here"));

    choose(&ctx, "abc-123 claude live");
    ctx.update(&mut app, keys(" now@@"));
    assert_eq!(times_asked(&ctx), 3);
    assert_eq!(box_text(&app).as_deref(), Some("over here now"));
    assert_eq!(app.state.running_messages.len(), 1);

    fs::write(ctx.dir.join(".git/release"), "").unwrap();
    wait_until(&mut ctx, &mut app, |_, app| {
        app.state.running_messages.is_empty()
    });
    assert_eq!(prompts(&ctx).len(), 1);
}

/// One session can't be chosen for two of the agents a message mentions: both would write to it.
#[test]
fn one_session_chosen_for_two_agents_is_refused() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["agy", "claude"], "");
    with_session_command(&mut ctx, "", 0);
    ctx.config().general.commands.insert(
        "pick".to_owned(),
        "if [ -f .git/asked ]; then echo abc-123 claude; else echo abc-123 agy; fi; \
         echo >> .git/asked"
            .to_owned(),
    );
    let mut app = init_app(&mut ctx);

    ctx.update(&mut app, keys("RR/new<enter>i@agy @claude hello@@"));

    let screen = screen_text(&ctx);
    assert!(screen.contains("the same session"), "{screen}");
    assert_eq!(box_text(&app).as_deref(), Some("@agy @claude hello"));
    assert!(sent(&ctx).is_empty());
}

/// A session chosen as open elsewhere is never continued or copied instead.
#[test]
fn a_live_session_with_no_command_to_send_to_it_is_refused() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["claude"], "");
    with_session_command(&mut ctx, "one claude live", 0);
    let mut app = init_app(&mut ctx);

    ctx.update(&mut app, keys("RR/new<enter>ihello@@"));

    let screen = screen_text(&ctx);
    assert!(screen.contains("Close it there"), "{screen}");
    assert!(screen.contains("live-session-command"), "{screen}");
    assert_eq!(box_text(&app).as_deref(), Some("hello"));
    assert!(sent(&ctx).is_empty());
}

/// A stand-in for the command that sends to an open session: it logs its arguments and what it is
/// sent, and answers.
const LIVE: &str = r#"
printf '%s\n' "$1" >> .git/live-args
cat >> .git/live-sent
if [ -f .git/live-fails ]; then echo "$1 isn't open" >&2; exit 1; fi
printf '%s\n' '{"type":"progress","body":"Looking."}' '{"type":"reply","body":"It is live."}'
"#;

/// Have the command sessions are chosen in print the open session of `agent`'s, and set the command that sends to it.
fn with_live_session(ctx: &mut TestContext, agent: &str) {
    with_session_command(ctx, &format!("one {agent} live"), 0);
    fs::write(ctx.dir.join(".git/live.sh"), LIVE).unwrap();
    ctx.config().general.live_session_command =
        Some("sh .git/live.sh {agent}:{session}".to_owned());
}

fn read(ctx: &TestContext, file: &str) -> String {
    fs::read_to_string(ctx.dir.join(".git").join(file)).unwrap_or_default()
}

/// A live session is sent the comment, with what it is on, as a person would write it: nothing in
/// it is an instruction on how to answer. Its answer is the reply, and later messages in the
/// thread go to it too, with only what is new.
#[test]
fn a_message_goes_to_a_live_session() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["agy", "claude"], "");
    with_live_session(&mut ctx, "agy");
    let mut app = init_app(&mut ctx);

    ctx.update(&mut app, keys("RR/new<enter>iis this right?@@"));

    assert_eq!(read(&ctx, "live-args"), "agy:one\n");
    assert_eq!(
        read(&ctx, "live-sent"),
        "Comment on lines.txt:2\n\n> new\n\nis this right?\n"
    );
    assert_eq!(comments(&ctx)[1]["body"], "It is live.");
    assert_eq!(comments(&ctx)[1]["agent"], "agy");
    assert!(sent(&ctx).is_empty(), "an agent was started");

    fs::remove_file(ctx.dir.join(".git/live-sent")).unwrap();
    ctx.update(&mut app, keys("/right<enter>@and now?<enter>"));

    assert_eq!(read(&ctx, "live-args"), "agy:one\nagy:one\n");
    let sent = read(&ctx, "live-sent");
    assert_eq!(sent, "Comment on lines.txt:2\n\n> new\n\nand now?\n");
    assert_eq!(comments(&ctx).len(), 3);
}

/// A reply written in the thread, then sent, is what the live session is told.
#[test]
fn a_reply_in_the_thread_is_sent_to_its_live_session() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["claude"], "");
    with_live_session(&mut ctx, "claude");
    let mut app = init_app(&mut ctx);
    ctx.update(&mut app, keys("RR/new<enter>iis this right?@@"));
    fs::remove_file(ctx.dir.join(".git/live-sent")).unwrap();

    ctx.update(&mut app, keys("/right<enter>iare you sure?@@"));

    let sent = read(&ctx, "live-sent");
    assert!(sent.ends_with("\n\nare you sure?\n"), "{sent}");
    assert!(!sent.contains("is this right?"), "{sent}");
}

#[test]
fn a_live_session_that_cant_be_reached_says_why() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["claude"], "");
    with_live_session(&mut ctx, "claude");
    fs::write(ctx.dir.join(".git/live-fails"), "").unwrap();
    let mut app = init_app(&mut ctx);

    ctx.update(&mut app, keys("RR/new<enter>ihello@@"));

    let screen = screen_text(&ctx);
    assert!(screen.contains("claude:one isn't open"), "{screen}");
    assert!(!screen.contains("claude: working"), "{screen}");
    assert_eq!(comments(&ctx).len(), 1);
}

/// A message about the whole review has its answer in the bottom bar.
#[test]
fn a_live_session_answers_a_message_about_the_review() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["claude"], "");
    with_live_session(&mut ctx, "claude");
    let mut app = init_app(&mut ctx);
    ctx.update(&mut app, keys("RR/new<enter>ihello<ctrl+s>"));

    ctx.update(&mut app, keys("gg@look at it<enter>"));

    let sent = read(&ctx, "live-sent");
    assert!(
        sent.contains("look at it") && sent.contains("hello"),
        "{sent}"
    );
    assert!(!sent.contains("threads reply"), "{sent}");
    let file = review_file(&ctx);
    assert_eq!(file["messages"][0]["answer"]["body"], "It is live.");
}

/// A live session is told the line a comment is on now, which its file's edits may have moved.
#[test]
fn a_live_session_is_told_the_line_as_it_is_now() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["claude"], "");
    with_live_session(&mut ctx, "claude");
    let mut app = init_app(&mut ctx);
    ctx.update(&mut app, keys(".lines<enter>/new<enter>ihello<ctrl+s>"));
    fs::write(ctx.dir.join("lines.txt"), "one\ntwo\nkeep\nnew\nkeep\n").unwrap();

    ctx.update(&mut app, keys("gr/hello<enter>@look<enter>"));

    let sent = read(&ctx, "live-sent");
    assert!(sent.starts_with("Comment on lines.txt:4\n"), "{sent}");
}

/// A comment on a removed line says so, as its number is not one of the file's now.
#[test]
fn a_live_session_is_told_that_a_line_was_removed() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["claude"], "");
    with_live_session(&mut ctx, "claude");
    let mut app = init_app(&mut ctx);

    ctx.update(&mut app, keys("RR/old<enter>iwhy?@@"));

    let sent = read(&ctx, "live-sent");
    assert!(
        sent.starts_with("Comment on lines.txt:2 (removed)\n\n> old\n"),
        "{sent}"
    );
}

/// Quitting while an agent is answering asks first, as its answer would not be in the thread.
#[test]
fn quitting_while_an_agent_answers_asks_first() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["claude"], "DO=slow");
    let mut app = async_app(&mut ctx);
    ctx.update(&mut app, keys("/new<enter>ihello@@<enter>"));
    wait_until(&mut ctx, &mut app, |ctx, _| {
        screen_text(ctx).contains("Thinking it over")
    });

    ctx.update(&mut app, keys("qq"));
    assert!(
        ctx.prompt_line().contains("claude is still answering"),
        "{}",
        ctx.redact_buffer()
    );
    ctx.update(&mut app, keys("qn"));
    assert!(!app.state.quit);
    ctx.update(&mut app, keys("qy"));
    assert!(app.state.quit);
    fs::write(ctx.dir.join(".git/release"), "").unwrap();
}

/// The box is as it was before `@@` when no session is chosen, or the message can't be sent.
#[test]
fn the_box_shows_no_mention_key_when_nothing_is_sent() {
    for (printed, status) in [("", 130), ("one nobody", 0)] {
        let mut ctx = setup_clone!();
        setup(&mut ctx);
        with_agents(&mut ctx, &["claude"], "");
        with_session_command(&mut ctx, printed, status);
        let mut app = init_app(&mut ctx);

        ctx.update(&mut app, keys("RR/new<enter>ihello@@"));

        let screen = screen_text(&ctx);
        assert!(screen.contains("hello"), "{screen}");
        assert!(!screen.contains("hello@"), "{screen}");
    }
}

/// Have sessions chosen in the pipeline app `sessions`, which lists a session of claude's, one of
/// agy's that is open, and a new one of each.
fn with_session_app(ctx: &mut TestContext) {
    let rows = [
        ("New claude session", "new", "claude", ""),
        ("New agy session", "new", "agy", ""),
        ("fixing the parser", "abc-123", "claude", ""),
        ("naming things", "one", "agy", "live"),
    ]
    .map(|(display, session, agent, live)| {
        serde_json::json!({"display": display, "session": session, "agent": agent, "live": live})
            .to_string()
    })
    .join("\n");
    fs::write(ctx.dir.join(".git/sessions"), rows).unwrap();
    let general = &mut ctx.config().general;
    general.apps.insert(
        "sessions".to_owned(),
        [
            ("pipeline", "cat .git/sessions"),
            ("items", "json"),
            ("enter", "choose {session} {agent} {live}"),
            ("alt+c", "choose {session} {agent} copy"),
        ]
        .map(|(part, value)| (part.to_owned(), value.to_owned()))
        .into(),
    );
    general.choose_session = Some("sessions".to_owned());
}

/// `choose-session` can be a pipeline app: it opens over the comment, and the agent continues
/// what is chosen in it, with the screen it opened over back in view.
#[test]
fn a_session_is_chosen_in_a_pipeline_app() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["agy", "claude"], "");
    with_session_app(&mut ctx);
    let mut app = init_app(&mut ctx);

    ctx.update(&mut app, keys("RR/new<enter>ihello@@parser<enter>"));

    assert!(
        ctx.frames()
            .iter()
            .any(|f| f.contains("| delta filter parser")),
        "the pipeline app was not drawn"
    );
    assert_eq!(sent(&ctx)[1]["method"], "session/resume");
    assert_eq!(sent(&ctx)[1]["params"]["sessionId"], "abc-123");
    assert_eq!(comments(&ctx)[1]["agent"], "claude");
    assert_eq!(app.state.chosen, None);
    let screen = screen_text(&ctx);
    assert!(screen.contains("It is fine."), "{screen}");
}

/// A row can be a new session, chosen as any other is.
#[test]
fn a_new_session_is_a_row_of_the_pipeline_app() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["agy", "claude"], "");
    with_session_app(&mut ctx);
    let mut app = init_app(&mut ctx);

    ctx.update(&mut app, keys("RR/new<enter>ihello@@newagy<enter>"));

    assert_eq!(methods(&ctx)[1], "session/new");
    assert_eq!(comments(&ctx)[1]["agent"], "agy");
}

/// Leaving the pipeline app sends nothing, and the comment is still in its box, to go on with.
#[test]
fn leaving_the_pipeline_app_leaves_the_comment_in_its_box() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["agy", "claude"], "");
    with_session_app(&mut ctx);
    let mut app = init_app(&mut ctx);

    ctx.update(&mut app, keys("RR/new<enter>ihello@@pars<esc> there"));

    assert_eq!(box_text(&app).as_deref(), Some("hello there"));
    assert!(sent(&ctx).is_empty());
    assert!(!app.state.quit);
}

/// What is wrong with what is chosen is said over the comment, still in its box.
#[test]
fn a_session_chosen_of_another_agent_than_the_one_mentioned_is_refused() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["agy", "claude"], "");
    with_session_app(&mut ctx);
    let mut app = init_app(&mut ctx);

    ctx.update(&mut app, keys("RR/new<enter>i@agy hello@@parser<enter>"));

    let screen = screen_text(&ctx);
    assert!(screen.contains("the message is for agy"), "{screen}");
    assert_eq!(box_text(&app).as_deref(), Some("@agy hello"));
    assert!(sent(&ctx).is_empty());
}

/// `choose-session` is one of the person's pipeline apps or commands.
#[test]
fn choose_session_that_is_neither_an_app_nor_a_command_says_so() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["claude"], "");
    ctx.config().general.choose_session = Some("nonesuch".to_owned());
    let mut app = init_app(&mut ctx);

    ctx.update(&mut app, keys("RR/new<enter>ihello@@"));

    let screen = screen_text(&ctx);
    assert!(screen.contains("nonesuch"), "{screen}");
    assert_eq!(box_text(&app).as_deref(), Some("hello"));
}

/// Have sessions chosen in the pipeline app `projects`, and then in `sessions-in`, which lists those
/// of the project chosen.
fn with_composed_apps(ctx: &mut TestContext) {
    let row = |fields: serde_json::Value| fields.to_string();
    for (project, session) in [("small", "aaa"), ("big one", "bbb")] {
        fs::write(
            ctx.dir.join(format!(".git/in-{project}")),
            row(serde_json::json!({"display": format!("work on {project}"), "session": session})),
        )
        .unwrap();
    }
    let projects = ["small", "big one", "gone"]
        .map(|name| row(serde_json::json!({"display": name, "project": name})))
        .join("\n");
    fs::write(ctx.dir.join(".git/projects"), projects).unwrap();
    let general = &mut ctx.config().general;
    for (name, parts) in [
        (
            "projects",
            [
                ("pipeline", "cat .git/projects"),
                ("items", "json"),
                ("enter", "choose {project}"),
            ],
        ),
        (
            "sessions-in",
            [
                ("pipeline", "cat .git/in-{chosen}"),
                ("items", "json"),
                ("enter", "choose {session} claude"),
            ],
        ),
    ] {
        general.apps.insert(
            name.to_owned(),
            parts
                .map(|(part, value)| (part.to_owned(), value.to_owned()))
                .into(),
        );
    }
    general.choose_session = Some("projects | sessions-in".to_owned());
}

/// Pipeline apps compose: what is chosen in one is what the next lists for, and what is chosen in
/// the last is the choice.
#[test]
fn a_session_is_chosen_in_one_pipeline_app_after_another() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["claude"], "");
    with_composed_apps(&mut ctx);
    let mut app = init_app(&mut ctx);

    ctx.update(&mut app, keys("RR/new<enter>ihello@@big<enter><enter>"));

    assert_eq!(sent(&ctx)[1]["method"], "session/resume");
    assert_eq!(sent(&ctx)[1]["params"]["sessionId"], "bbb");
    let screen = screen_text(&ctx);
    assert!(screen.contains("It is fine."), "{screen}");
    assert_eq!(app.state.chosen, None);
}

/// esc goes back to the app before, as it was, and from the first, to the comment.
#[test]
fn esc_goes_back_through_composed_pipeline_apps() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["claude"], "");
    with_composed_apps(&mut ctx);
    let mut app = init_app(&mut ctx);

    ctx.update(
        &mut app,
        keys("RR/new<enter>ihello@@big<enter><esc><backspace><backspace><backspace>small<enter><enter>"),
    );
    assert_eq!(sent(&ctx)[1]["params"]["sessionId"], "aaa");

    ctx.update(
        &mut app,
        keys("gg/added<enter>imore@@big<enter><esc><esc> yet"),
    );
    assert_eq!(box_text(&app).as_deref(), Some("more yet"));
}

/// An app that lists for what is chosen in another says so when it is opened by itself.
#[test]
fn an_app_that_needs_what_is_chosen_in_another_says_so_by_itself() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["claude"], "");
    with_composed_apps(&mut ctx);
    ctx.config().general.choose_session = Some("sessions-in".to_owned());
    let mut app = init_app(&mut ctx);

    ctx.update(&mut app, keys("RR/new<enter>ihello@@"));

    let screen = screen_text(&ctx);
    assert!(screen.contains("chosen in another"), "{screen}");
    assert_eq!(box_text(&app).as_deref(), Some("hello"));
}

/// A command after a pipeline app is given what is chosen in it, and what it prints is the choice,
/// so that only the one app is seen.
#[test]
fn a_command_turns_what_is_chosen_in_a_pipeline_app_into_the_session() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["claude"], "");
    with_composed_apps(&mut ctx);
    let general = &mut ctx.config().general;
    general.commands.insert(
        "session-of".to_owned(),
        "echo {chosen} >> .git/given && test {chosen} != gone && echo xyz claude".to_owned(),
    );
    general.choose_session = Some("projects | session-of".to_owned());
    let mut app = init_app(&mut ctx);

    ctx.update(&mut app, keys("RR/new<enter>ihello@@big<enter>"));

    assert_eq!(read(&ctx, "given"), "big one\n");
    assert_eq!(sent(&ctx)[1]["params"]["sessionId"], "xyz");

    // One that fails says so over the app, still open to choose another in.
    ctx.update(&mut app, keys("gg/added<enter>imore@@gone<enter>"));
    assert_eq!(read(&ctx, "given"), "big one\ngone\n");
    assert!(
        ctx.frames().iter().any(|f| f.contains("session-of")),
        "nothing was said"
    );
    assert_eq!(box_text(&app).as_deref(), Some("more"));
}

/// An app can come after a command, listing for what the command prints.
#[test]
fn pipeline_apps_and_commands_compose_in_any_number() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["claude"], "");
    with_composed_apps(&mut ctx);
    let general = &mut ctx.config().general;
    for (name, command) in [
        ("other", "test {chosen} = small && echo big one"),
        ("same", "printf '%s\\n' {chosen}"),
    ] {
        general.commands.insert(name.to_owned(), command.to_owned());
    }
    general.choose_session = Some("projects | other | sessions-in | same".to_owned());
    let mut app = init_app(&mut ctx);

    ctx.update(&mut app, keys("RR/new<enter>ihello@@small<enter><enter>"));

    assert_eq!(sent(&ctx)[1]["params"]["sessionId"], "bbb");
}

/// The first of several is a pipeline app, and what is wrong is said on startup.
#[test]
fn choose_session_says_what_it_cannot_compose() {
    let config = |value: &str| {
        crate::config::configured_with(
            "",
            &format!(
                "[delta \"app.a\"]\n    pipeline = ls\n[delta]\n    command = pick echo x\n    choose-session = {value}\n"
            ),
            None,
        )
        .unwrap()
        .binding_errors
        .join("\n")
    };
    assert_eq!(config("a | a"), "");
    assert_eq!(config("pick"), "");
    assert_eq!(config("a | pick"), "");
    for (value, wrong) in [("pick | a", "'pick'"), ("a | b", "'b'"), ("a |", "''")] {
        let said = config(value);
        assert!(said.contains(wrong), "{value}: {said}");
    }
}
