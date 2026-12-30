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
    assert_eq!(ctx.prompt_line(), "Start claude from session (new): |");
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

/// A session given is copied, so that nothing is written to it: it may be open in a terminal.
#[test]
fn a_session_given_is_forked() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["claude"], "");
    let mut app = init_app(&mut ctx);

    ctx.update(&mut app, keys("RR/new<enter>ihello@@abc-123<enter>"));

    assert_eq!(
        methods(&ctx),
        ["initialize", "session/fork", "session/prompt"]
    );
    assert_eq!(sent(&ctx)[1]["params"]["sessionId"], "abc-123");
    assert_eq!(sent(&ctx)[2]["params"]["sessionId"], "fork-1");
    assert_eq!(comments(&ctx)[1]["session"], "acp:fork-1");
}

#[test]
fn an_agent_that_cant_fork_refuses_a_session() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["claude"], "CAN='\"loadSession\":true'");
    let mut app = init_app(&mut ctx);

    ctx.update(&mut app, keys("RR/new<enter>ihello@@abc-123<enter>"));

    let screen = screen_text(&ctx);
    assert!(screen.contains("can't copy a session"), "{screen}");
    assert_eq!(methods(&ctx), ["initialize"]);
    assert_eq!(comments(&ctx).len(), 1);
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
    assert!(screen.contains("claude is still working"), "{screen}");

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

/// A script listing sessions, as `session-app`'s pipeline: it logs its arguments, and lists two
/// sessions of each agent with no query, and one with a query.
const SESSIONS: &str = r#"
printf '%s|%s\n' "$1" "$2" >> .git/sessions-log
for agent in $1; do
    printf '{"display":"%s: first session","id":"one-%s","agent":"%s"}\n' "$agent" "$agent" "$agent"
    [ -n "$2" ] || printf '{"display":"%s: second session","id":"two-%s","agent":"%s"}\n' "$agent" "$agent" "$agent"
done
"#;

/// Have the pipeline app `sessions` list sessions to start from.
fn with_sessions_app(ctx: &mut TestContext) {
    fs::write(ctx.dir.join(".git/sessions.sh"), SESSIONS).unwrap();
    let general = &mut ctx.config().general;
    general.session_app = Some("sessions".to_owned());
    general.apps.insert(
        "sessions".to_owned(),
        [
            ("pipeline", "sh .git/sessions.sh {agents} {query}"),
            ("items", "json"),
            ("empty-query", "run"),
            ("enter", "choose {id} {agent}"),
            ("alt+n", "choose new {agent}"),
        ]
        .map(|(part, value)| (part.to_owned(), value.to_owned()))
        .into(),
    );
}

fn sessions_log(ctx: &TestContext) -> String {
    fs::read_to_string(ctx.dir.join(".git/sessions-log")).unwrap_or_default()
}

/// With `session-app`, the pipeline app it names is where the session is chosen: it lists the
/// agent's sessions before anything is typed, and enter starts the agent from a copy of one.
#[test]
fn a_session_is_chosen_in_the_session_app() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["claude"], "");
    with_sessions_app(&mut ctx);
    let mut app = init_app(&mut ctx);

    ctx.update(&mut app, keys("RR/new<enter>ihello@@"));
    ctx.wait_for(&mut app, |screen| screen.contains("second session"));
    assert_eq!(sessions_log(&ctx), "claude|\n");
    ctx.update(&mut app, keys("<down><enter>"));

    assert_eq!(sent(&ctx)[1]["method"], "session/fork");
    assert_eq!(sent(&ctx)[1]["params"]["sessionId"], "two-claude");
    assert_eq!(comments(&ctx)[1]["body"], "It is fine.");
    let screen = screen_text(&ctx);
    assert!(screen.contains("It is fine."), "{screen}");
}

/// What is typed in the session app is one word, however many are typed.
#[test]
fn the_session_app_searches_for_what_is_typed() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["claude"], "");
    with_sessions_app(&mut ctx);
    let mut app = init_app(&mut ctx);

    ctx.update(&mut app, keys("RR/new<enter>ihello@@"));
    ctx.wait_for(&mut app, |screen| screen.contains("second session"));
    ctx.update(&mut app, keys("two words"));
    ctx.wait_for(&mut app, |screen| !screen.contains("second session"));
    assert!(sessions_log(&ctx).ends_with("claude|two words\n"));
    ctx.update(&mut app, keys("<enter>"));

    assert_eq!(sent(&ctx)[1]["params"]["sessionId"], "one-claude");
}

/// A key that chooses `new` starts a new session, and closing the app sends nothing, leaving the
/// comment in its box.
#[test]
fn the_session_app_can_choose_a_new_session_or_none() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["claude"], "");
    with_sessions_app(&mut ctx);
    let mut app = init_app(&mut ctx);

    ctx.update(&mut app, keys("RR/new<enter>ihello@@<esc>"));
    let text = {
        let threads = app.screen().threads().unwrap();
        let editor = threads.editor.borrow();
        editor.as_ref().map(|e| e.text.value().to_owned())
    };
    assert_eq!(text.as_deref(), Some("hello"));
    assert!(sent(&ctx).is_empty());

    ctx.update(&mut app, keys("@@<alt+n>"));
    assert_eq!(methods(&ctx)[1], "session/new");
}

/// `@` chooses a session for its message in the app too.
#[test]
fn a_message_chooses_its_session_in_the_session_app() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["agy", "claude"], "");
    with_sessions_app(&mut ctx);
    let mut app = init_app(&mut ctx);
    ctx.update(&mut app, keys("RR/new<enter>ihello<ctrl+s>"));

    ctx.update(&mut app, keys("/hello<enter>@@agy look<enter><enter>"));

    assert_eq!(sent(&ctx)[1]["params"]["sessionId"], "one-agy");
    assert!(prompts(&ctx)[0].contains("@agy look"));
}

/// The session app opened with nothing to choose for says so.
#[test]
fn the_session_app_opened_alone_says_what_it_is_for() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_sessions_app(&mut ctx);
    ctx.config().general.diff_renderer.feature_keys.insert(
        "sessions".to_owned(),
        crate::feature_key::FeatureKey {
            modifiers: crossterm::event::KeyModifiers::CONTROL,
            code: crossterm::event::KeyCode::Char('g'),
        },
    );
    let mut app = init_app(&mut ctx);

    ctx.update(&mut app, keys("<ctrl+g>"));

    let screen = screen_text(&ctx);
    assert!(screen.contains("when it starts an agent"), "{screen}");
}

/// With several agents to start, and none mentioned, the session app lists the sessions of all of
/// them, and the one chosen says which to start. The thread is then that agent's.
#[test]
fn the_session_chosen_says_which_agent_to_start() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["agy", "claude"], "");
    with_sessions_app(&mut ctx);
    let mut app = init_app(&mut ctx);

    ctx.update(&mut app, keys("RR/new<enter>ihello@@"));
    ctx.wait_for(&mut app, |screen| screen.contains("claude: second session"));
    assert_eq!(sessions_log(&ctx), "agy claude|\n");
    ctx.update(&mut app, keys("<down><down><enter>"));

    assert_eq!(sent(&ctx)[1]["params"]["sessionId"], "one-claude");
    assert_eq!(comments(&ctx)[1]["agent"], "claude");
    ctx.update(&mut app, keys("/hello<enter>@and now?<enter>"));
    assert_eq!(comments(&ctx)[2]["agent"], "claude");
    assert_eq!(methods(&ctx)[4], "session/resume");
}

/// A new session is of the agent of the row under the cursor.
#[test]
fn a_new_session_is_the_selected_rows_agents() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["agy", "claude"], "");
    with_sessions_app(&mut ctx);
    let mut app = init_app(&mut ctx);

    ctx.update(&mut app, keys("RR/new<enter>ihello@@"));
    ctx.wait_for(&mut app, |screen| screen.contains("claude: second session"));
    ctx.update(&mut app, keys("<down><down><alt+n>"));

    assert_eq!(methods(&ctx)[1], "session/new");
    assert_eq!(comments(&ctx)[1]["agent"], "claude");
}

/// While an agent delta tui started works in one thread, a comment on another still chooses from
/// the sessions of all of them.
#[test]
fn a_started_agent_at_work_doesnt_take_another_threads_message() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["agy", "claude"], "DO=slow");
    with_sessions_app(&mut ctx);
    let mut app = async_app(&mut ctx);
    ctx.update(&mut app, keys("/new<enter>ihello@@<enter>"));
    wait_until(&mut ctx, &mut app, |ctx, _| {
        screen_text(ctx).contains("Thinking it over")
    });

    ctx.update(&mut app, keys("gg/added<enter>iover here@@"));

    wait_until(&mut ctx, &mut app, |ctx, _| {
        sessions_log(ctx) == "agy claude|\nagy claude|\n"
    });
    fs::write(ctx.dir.join(".git/release"), "").unwrap();
}

/// A stand-in for the command that sends to an open session: it logs its arguments and what it is
/// sent, and answers.
const LIVE: &str = r#"
printf '%s\n' "$1" >> .git/live-args
cat >> .git/live-sent
if [ -f .git/live-fails ]; then echo "$1 isn't open" >&2; exit 1; fi
printf '%s\n' '{"type":"progress","body":"Looking."}' '{"type":"reply","body":"It is live."}'
"#;

/// Have enter in the session app choose the live session, and alt+c a copy of it.
fn with_live_sessions(ctx: &mut TestContext) {
    with_sessions_app(ctx);
    fs::write(ctx.dir.join(".git/live.sh"), LIVE).unwrap();
    let general = &mut ctx.config().general;
    general.live_session_command = Some("sh .git/live.sh {agent}:{session}".to_owned());
    let app = general.apps.get_mut("sessions").unwrap();
    app.insert("enter".to_owned(), "choose {id} {agent} live".to_owned());
    app.insert("alt+c".to_owned(), "choose {id} {agent}".to_owned());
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
    with_live_sessions(&mut ctx);
    let mut app = init_app(&mut ctx);

    ctx.update(&mut app, keys("RR/new<enter>iis this right?@@<enter>"));

    assert_eq!(read(&ctx, "live-args"), "agy:one-agy\n");
    assert_eq!(
        read(&ctx, "live-sent"),
        "Comment on lines.txt:2\n\n> new\n\nis this right?\n"
    );
    assert_eq!(comments(&ctx)[1]["body"], "It is live.");
    assert_eq!(comments(&ctx)[1]["agent"], "agy");
    assert!(sent(&ctx).is_empty(), "an agent was started");

    fs::remove_file(ctx.dir.join(".git/live-sent")).unwrap();
    ctx.update(&mut app, keys("/right<enter>@and now?<enter>"));

    assert_eq!(read(&ctx, "live-args"), "agy:one-agy\nagy:one-agy\n");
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
    with_live_sessions(&mut ctx);
    let mut app = init_app(&mut ctx);
    ctx.update(&mut app, keys("RR/new<enter>iis this right?@@<enter>"));
    fs::remove_file(ctx.dir.join(".git/live-sent")).unwrap();

    ctx.update(&mut app, keys("/right<enter>iare you sure?@@"));

    let sent = read(&ctx, "live-sent");
    assert!(sent.ends_with("\n\nare you sure?\n"), "{sent}");
    assert!(!sent.contains("is this right?"), "{sent}");
}

/// Another key chooses a copy of the same session.
#[test]
fn a_copy_of_a_live_session_can_be_chosen() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["claude"], "");
    with_live_sessions(&mut ctx);
    let mut app = init_app(&mut ctx);

    ctx.update(&mut app, keys("RR/new<enter>ihello@@<alt+c>"));

    assert_eq!(methods(&ctx)[1], "session/fork");
    assert_eq!(read(&ctx, "live-args"), "");
}

#[test]
fn a_live_session_that_cant_be_reached_says_why() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["claude"], "");
    with_live_sessions(&mut ctx);
    fs::write(ctx.dir.join(".git/live-fails"), "").unwrap();
    let mut app = init_app(&mut ctx);

    ctx.update(&mut app, keys("RR/new<enter>ihello@@<enter>"));

    let screen = screen_text(&ctx);
    assert!(screen.contains("claude:one-claude isn't open"), "{screen}");
    assert!(!screen.contains("claude: working"), "{screen}");
    assert_eq!(comments(&ctx).len(), 1);
}

/// A message about the whole review has its answer in the bottom bar.
#[test]
fn a_live_session_answers_a_message_about_the_review() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["claude"], "");
    with_live_sessions(&mut ctx);
    let mut app = init_app(&mut ctx);
    ctx.update(&mut app, keys("RR/new<enter>ihello<ctrl+s>"));

    ctx.update(&mut app, keys("gg@look at it<enter><enter>"));

    let sent = read(&ctx, "live-sent");
    assert!(
        sent.contains("look at it") && sent.contains("hello"),
        "{sent}"
    );
    assert!(!sent.contains("threads reply"), "{sent}");
    let file = review_file(&ctx);
    assert_eq!(file["messages"][0]["answer"]["body"], "It is live.");
}
