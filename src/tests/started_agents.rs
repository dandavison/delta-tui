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
/// prompted. `$CAN` is its capabilities, if not to resume and list sessions. With `$OPEN`, its
/// sessions are open in another program, and with `$LIST`, it lists those in `.git/listed`.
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
        [ -n "$CAN" ] || CAN='"sessionCapabilities":{"resume":{},"list":{}}'
        answer "{\"protocolVersion\":${VERSION:-1},\"agentCapabilities\":{$CAN}}" ;;
    *'"method":"session/new"'*)
        if [ "$DO" = login ]; then fail 'Log in first'; else answer '{"sessionId":"new-1"}'; fi ;;
    *'"method":"session/resume"'*)
        if [ "$DO" = gone ]; then fail 'No such session'
        elif [ -n "$OPEN" ]; then answer '{"_meta":{"delta-tui/open":true}}'
        else answer '{}'; fi ;;
    *'"method":"session/list"'*)
        case $LIST in
        '') answer '{"sessions":[]}' ;;
        *) case $line in
            *'"cursor":"more"'*) answer '{"sessions":[{"sessionId":"last","cwd":"/elsewhere","title":"Later page","updatedAt":"2020-01-01T00:00:00Z"}]}' ;;
            *) answer "{\"sessions\":[$(cat .git/listed)],\"nextCursor\":\"more\"}" ;;
            esac ;;
        esac ;;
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

/// Have delta tui start the agent under each of `names`, with `vars` set, in a new session, or in
/// what `choose` says.
pub(super) fn with_agents(ctx: &mut TestContext, names: &[&str], vars: &str) {
    fs::write(ctx.dir.join(".git/agent.sh"), AGENT).unwrap();
    choose(ctx, "new");
    let general = &mut ctx.config().general;
    general.agents = names
        .iter()
        .map(|name| ((*name).to_owned(), format!("{vars} sh .git/agent.sh")))
        .collect();
    let pick = "echo run >> .git/session-command-log; cat .git/chosen";
    general.commands.insert("pick".to_owned(), pick.to_owned());
    general.choose_session = "pick".to_owned();
}

/// Have the person choose `chosen` when next asked for a session.
pub(super) fn choose(ctx: &TestContext, chosen: &str) {
    fs::write(ctx.dir.join(".git/chosen"), chosen).unwrap();
}

/// What the agent was sent, as JSON.
pub(super) fn sent(ctx: &TestContext) -> Vec<serde_json::Value> {
    fs::read_to_string(ctx.dir.join(".git/agent-log"))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

/// The methods the agent was sent.
pub(super) fn methods(ctx: &TestContext) -> Vec<String> {
    sent(ctx)
        .iter()
        .filter_map(|m| Some(m["method"].as_str()?.to_owned()))
        .collect()
}

/// The text of the prompts the agent was sent.
pub(super) fn prompts(ctx: &TestContext) -> Vec<String> {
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

/// `at`, a file of the repository with its line, as an agent is told it: from the root or home, as
/// its session may be of another directory.
fn place(ctx: &TestContext, at: &str) -> String {
    let dir = ctx.dir.canonicalize().unwrap();
    crate::threads::acp::from_home(&dir.join(at))
}

/// A session is told the same whether or not it is open in another program: what the person would
/// type there. What becomes of its reply is delta's business.
#[test]
fn a_session_is_told_the_same_open_or_not() {
    let told = |vars: &str, keys_typed: &str| {
        let mut ctx = setup_clone!();
        setup(&mut ctx);
        with_agents(&mut ctx, &["claude"], vars);
        choose(&ctx, "abc-123 claude");
        let mut app = init_app(&mut ctx);
        ctx.update(&mut app, keys(keys_typed));
        let dir = place(&ctx, "");
        prompts(&ctx)
            .iter()
            .map(|prompt| {
                // What differs between one repository and another, or from a minute to the next.
                let lines = prompt
                    .replace(&dir, "")
                    .replace("Thread id: ", "\nThread id: ");
                let lines = lines.lines().filter(|line| {
                    !line.starts_with("Thread id: ") && !line.starts_with("**CI** (")
                });
                lines.collect::<Vec<_>>().join("\n")
            })
            .collect::<Vec<_>>()
    };
    for typed in [
        "RR/new<enter>ihello@@/hello<enter>@and now?<enter>",
        "RR/new<enter>ihello<ctrl+s>gg@review it<enter>",
    ] {
        let closed = told("", typed);
        assert_eq!(closed, told("OPEN=1", typed));
        for prompt in closed {
            assert!(!prompt.contains("delta tui"), "{prompt}");
            assert!(!prompt.contains("Answer directly"), "{prompt}");
        }
    }
}

/// `@@` with no agent connected starts the configured one, in the session chosen. The agent's last
/// words are its reply.
#[test]
fn a_comment_with_a_message_starts_the_agent() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["claude"], "");
    let mut app = init_app(&mut ctx);

    ctx.update(&mut app, keys("RR/new<enter>iis this right?@@"));

    assert_eq!(
        methods(&ctx),
        ["initialize", "session/new", "session/prompt"]
    );
    let new = &sent(&ctx)[1]["params"];
    let dir = std::path::PathBuf::from(new["cwd"].as_str().unwrap());
    assert_eq!(dir.canonicalize().unwrap(), ctx.dir.canonicalize().unwrap());
    let prompt = &prompts(&ctx)[0];
    let place = place(&ctx, "lines.txt:2");
    assert_eq!(
        *prompt,
        format!("Comment on {place}\n\n> new\n\nis this right?\n")
    );
    let comments = comments(&ctx);
    assert_eq!(comments.len(), 2, "{comments:?}");
    assert_eq!(comments[1]["body"], "It is fine.");
    assert_eq!(comments[1]["agent"], "claude");
    assert_eq!(comments[1]["session"], "acp:new-1");
    let screen = screen_text(&ctx);
    assert!(screen.contains("It is fine."), "{screen}");
    assert!(!screen.contains("claude: working"), "{screen}");
}

/// A session given is continued itself. It has not seen the thread, so it is given what the
/// comment is on with the comment. Later messages in the thread continue it too.
#[test]
fn a_session_given_is_continued() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["claude"], "");
    choose(&ctx, "abc-123");
    let mut app = init_app(&mut ctx);

    ctx.update(&mut app, keys("RR/new<enter>ihello@@"));

    assert_eq!(
        methods(&ctx),
        ["initialize", "session/resume", "session/prompt"]
    );
    assert_eq!(sent(&ctx)[1]["params"]["sessionId"], "abc-123");
    assert_eq!(sent(&ctx)[2]["params"]["sessionId"], "abc-123");
    let prompt = &prompts(&ctx)[0];
    for told in ["hello", "lines.txt", "new"] {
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
fn an_agent_that_can_only_load_sessions_continues_one_given() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["copilot"], "CAN='\"loadSession\":true'");
    choose(&ctx, "abc-123");
    let mut app = init_app(&mut ctx);

    ctx.update(&mut app, keys("RR/new<enter>ihello@@"));

    assert_eq!(
        methods(&ctx),
        ["initialize", "session/load", "session/prompt"]
    );
    assert_eq!(sent(&ctx)[1]["params"]["sessionId"], "abc-123");
    let bodies: Vec<_> = comments(&ctx).iter().map(|c| c["body"].clone()).collect();
    assert_eq!(bodies, ["hello", "It is fine."]);
}

/// An agent that can't continue a session says so, rather than starting another.
#[test]
fn an_agent_that_cant_continue_a_session_says_so() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["claude"], "CAN='\"other\":true'");
    choose(&ctx, "abc-123 claude");
    let mut app = init_app(&mut ctx);

    ctx.update(&mut app, keys("RR/new<enter>ihello@@"));

    let screen = screen_text(&ctx);
    assert!(screen.contains("can't continue sessions"), "{screen}");
    assert!(!screen.contains("new thread"), "{screen}");
    assert_eq!(methods(&ctx), ["initialize"]);
    assert_eq!(comments(&ctx).len(), 1);
}

/// A session given that the agent doesn't have is not the thread's: another can be given.
#[test]
fn a_session_given_that_cant_be_continued_can_be_given_again() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["claude"], "DO=gone");
    choose(&ctx, "abc-123");
    let mut app = init_app(&mut ctx);

    ctx.update(&mut app, keys("RR/new<enter>ihello@@"));

    let screen = screen_text(&ctx);
    assert!(
        screen.contains("No such session. Choose another session"),
        "{screen}"
    );
    assert_eq!(comments(&ctx).len(), 1);

    ctx.update(&mut app, keys("/hello<enter>@again<enter>"));
    assert_eq!(times_asked(&ctx), 2);
}

/// A later message in the thread continues its session, without asking, though another agent
/// listens.
#[test]
fn a_later_message_continues_the_threads_session() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["agy", "claude"], "");
    let mut app = init_app(&mut ctx);
    ctx.update(&mut app, keys("RR/new<enter>i@claude hello@@"));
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
    ctx.update(&mut app, keys("RR/new<enter>ihello@@"));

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

    ctx.update(&mut app, keys("RR/new<enter>i@claude hello@@"));
    assert_eq!(prompts(&ctx).len(), 1);
    ctx.update(&mut app, keys("gg/added<enter>iover here@@"));

    assert!(listened(listen).contains("over here"));
    assert_eq!(prompts(&ctx).len(), 1);
}

/// delta tui allows nothing the agent asks permission for, and says so in the reply.
#[test]
fn permission_the_agent_asks_for_is_refused() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["claude"], "DO=ask");
    let mut app = init_app(&mut ctx);

    ctx.update(&mut app, keys("RR/new<enter>ihello@@"));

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
        ("DO=login", "Couldn't ask claude: Log in first"),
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

        ctx.update(&mut app, keys("RR/new<enter>ihello@@"));

        let screen = screen_text(&ctx);
        assert!(screen.contains("Couldn't ask claude"), "{vars}: {screen}");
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
    ctx.update(&mut app, keys("RR/new<enter>ihello@@"));

    ctx.update(&mut app, keys("/hello<enter>@again<enter>"));

    let screen = screen_text(&ctx);
    assert!(screen.contains("No such session"), "{screen}");
    assert!(screen.contains("new thread"), "{screen}");
}

/// A message about the whole review says which it is of. What the agent says last is its answer.
#[test]
fn a_message_about_the_review_starts_the_agent() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["claude"], "");
    let mut app = init_app(&mut ctx);
    ctx.update(&mut app, keys("RR/new<enter>ihello<ctrl+s>"));

    ctx.update(&mut app, keys("gg@review it<enter>"));

    let prompt = &prompts(&ctx)[0];
    let dir = place(&ctx, "");
    let about = format!(
        "review it\n\nAbout the review of feature into main in {}\n",
        dir.trim_end_matches('/')
    );
    assert!(prompt.starts_with(&about), "{prompt}");
    assert!(prompt.contains("hello"), "{prompt}");
    assert_eq!(
        review_file(&ctx)["messages"][0]["answer"]["body"],
        "It is fine."
    );
}

/// An agent is told which commit a line of a review is in if that is not what is checked out where
/// the review is.
#[test]
fn an_agent_is_told_the_commit_of_a_review_that_is_not_checked_out() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["claude"], "");
    let mut app = init_app(&mut ctx);
    ctx.update(&mut app, keys("RR/new<enter>"));
    let head = run(&ctx.dir, &["git", "rev-parse", "--short=7", "HEAD"]);
    run(&ctx.dir, &["git", "checkout", "-q", "--detach", "HEAD~1"]);

    ctx.update(&mut app, keys("ihello@@"));

    let prompt = &prompts(&ctx)[0];
    let told = format!("lines.txt:2 in commit {}\n", head.trim());
    assert!(prompt.contains(&told), "{prompt}");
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

/// What the agent says shows as it works. Another message in the thread, sent meanwhile, is answered
/// once the first has been, in the same session, with no session asked for.
#[test]
fn an_agent_shows_its_progress_and_takes_a_threads_messages_in_order() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["claude"], "DO=slow");
    let mut app = async_app(&mut ctx);

    ctx.update(&mut app, keys("/new<enter>ihello@@"));
    wait_until(&mut ctx, &mut app, |ctx, _| {
        screen_text(ctx).contains("Thinking it over")
    });
    assert!(screen_text(&ctx).contains("claude: working"));
    ctx.update(&mut app, keys("/hello<enter>@more<enter>"));
    std::thread::sleep(std::time::Duration::from_millis(300));
    ctx.update(&mut app, vec![crossterm::event::Event::FocusGained]);
    assert_eq!(prompts(&ctx).len(), 1, "two processes use one session");
    assert_eq!(app.state.running_messages.len(), 2);

    fs::write(ctx.dir.join(".git/release"), "").unwrap();
    wait_until(&mut ctx, &mut app, |_, app| {
        app.state.running_messages.is_empty()
    });
    assert!(!screen_text(&ctx).contains("Thinking it over"));
    assert!(prompts(&ctx)[1].contains("more"));
    assert_eq!(times_asked(&ctx), 1);
    let sent = sent(&ctx);
    let resumed: Vec<_> = sent
        .iter()
        .filter(|m| m["method"] == "session/resume")
        .map(|m| &m["params"]["sessionId"])
        .collect();
    assert_eq!(resumed, ["new-1"]);
    assert_eq!(comments(&ctx).len(), 3);
}

/// A thread pulses from when an agent is started for a message about it, and so does the review for
/// one about it, with no refresh.
#[test]
fn a_message_that_starts_an_agent_pulses_at_once() {
    for message in ["/new<enter>ihello@@", "gg@/walkthrough<enter>"] {
        let mut ctx = setup_clone!();
        setup(&mut ctx);
        with_agents(&mut ctx, &["claude"], "DO=slow");
        let mut app = async_app(&mut ctx);

        ctx.update(&mut app, keys(message));

        assert!(app.screen().threads().unwrap().pulsing.get(), "{message}");
        fs::write(ctx.dir.join(".git/release"), "").unwrap();
    }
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
    ctx.update(&mut app, keys("/new<enter>ihello@@"));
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
    assert!(methods(&ctx).contains(&"session/resume".to_owned()));
}

/// Quitting stops the agents delta tui started, keeping what they had said and their sessions.
#[test]
fn quitting_stops_the_agents_started() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["claude"], "DO=slow");
    let mut app = async_app(&mut ctx);
    ctx.update(&mut app, keys("/new<enter>ihello@@"));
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
    general.choose_session = "pick".to_owned();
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
        ("abc-123 claude live", 0, "is not a session"),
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

/// A message to a session that an agent delta tui started is working in, from another thread, waits
/// for it, and can be cancelled as it waits.
#[test]
fn a_message_to_a_session_at_work_in_another_thread_waits_for_it() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["agy", "claude"], "DO=slow");
    choose(&ctx, "at-work-1 claude");
    let mut app = async_app(&mut ctx);
    ctx.update(&mut app, keys("/new<enter>ihello@@"));
    wait_until(&mut ctx, &mut app, |ctx, _| {
        screen_text(ctx).contains("Thinking it over")
    });

    ctx.update(&mut app, keys("gg/added<enter>iover here@@"));
    wait_until(&mut ctx, &mut app, |ctx, _| {
        screen_text(ctx).contains("Waiting for its answer to another message")
    });
    assert_eq!(prompts(&ctx).len(), 1);

    fs::write(ctx.dir.join(".git/release"), "").unwrap();
    wait_until(&mut ctx, &mut app, |_, app| {
        app.state.running_messages.is_empty()
    });
    assert!(prompts(&ctx)[1].contains("over here"));
}

/// Messages waiting for a session are answered in the order they were sent.
#[test]
fn messages_waiting_for_a_session_are_answered_in_order() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["claude"], "DO=slow");
    choose(&ctx, "in-order-1 claude");
    let mut app = async_app(&mut ctx);
    ctx.update(&mut app, keys("/new<enter>ihello@@"));
    wait_until(&mut ctx, &mut app, |ctx, _| prompts(ctx).len() == 1);
    let words = ["alpha", "bravo", "charlie", "delta", "echo", "foxtrot"];
    for word in words {
        ctx.update(&mut app, keys(&format!("@{word}<enter>")));
    }
    wait_until(&mut ctx, &mut app, |ctx, _| {
        // The agent is started to list its sessions too.
        let started = methods(ctx).iter().filter(|m| *m == "initialize").count();
        started > words.len()
    });

    fs::write(ctx.dir.join(".git/release"), "").unwrap();
    wait_until(&mut ctx, &mut app, |_, app| {
        app.state.running_messages.is_empty()
    });
    let asked: Vec<&str> = prompts(&ctx)[1..]
        .iter()
        .map(|prompt| {
            let said = prompt.lines().last().unwrap();
            *words.iter().find(|word| **word == said).expect(said)
        })
        .collect();
    assert_eq!(asked, words);
}

/// A session open in another program takes a message whenever it can, so one doesn't wait for the
/// answer to another.
#[test]
fn messages_to_an_open_session_dont_wait_for_each_other() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["claude"], "DO=slow OPEN=1");
    choose(&ctx, "open-1 claude");
    let mut app = async_app(&mut ctx);
    ctx.update(&mut app, keys("/new<enter>ihello@@"));
    ctx.update(&mut app, keys("gg/added<enter>iover here@@"));

    wait_until(&mut ctx, &mut app, |ctx, _| prompts(ctx).len() == 2);

    fs::write(ctx.dir.join(".git/release"), "").unwrap();
    wait_until(&mut ctx, &mut app, |_, app| {
        app.state.running_messages.is_empty()
    });
}

/// Have the session `one` of `agent`'s chosen, which is open in another program.
fn with_open_session(ctx: &mut TestContext, agents: &[&str], agent: &str) {
    with_agents(ctx, agents, "OPEN=1");
    choose(ctx, &format!("one {agent}"));
}

fn read(ctx: &TestContext, file: &str) -> String {
    fs::read_to_string(ctx.dir.join(".git").join(file)).unwrap_or_default()
}

/// A session open elsewhere is sent the comment, with what it is on, as a person would write it: nothing in
/// it is an instruction on how to answer. Its answer is the reply, and later messages in the
/// thread go to it too, with only what is new.
#[test]
fn a_message_goes_to_an_open_session() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_open_session(&mut ctx, &["agy", "claude"], "agy");
    let mut app = init_app(&mut ctx);

    ctx.update(&mut app, keys("RR/new<enter>iis this right?@@"));

    assert_eq!(sent(&ctx)[1]["params"]["sessionId"], "one");
    assert_eq!(
        prompts(&ctx),
        [format!(
            "Comment on {}\n\n> new\n\nis this right?\n",
            place(&ctx, "lines.txt:2")
        )]
    );
    assert_eq!(comments(&ctx)[1]["body"], "It is fine.");
    assert_eq!(comments(&ctx)[1]["agent"], "agy");

    ctx.update(&mut app, keys("/right<enter>@and now?<enter>"));

    assert_eq!(sent(&ctx)[4]["params"]["sessionId"], "one");
    assert_eq!(
        prompts(&ctx)[1],
        format!(
            "Comment on {}\n\n> new\n\nand now?\n",
            place(&ctx, "lines.txt:2")
        )
    );
    assert_eq!(comments(&ctx).len(), 3);
}

/// A reply written in the thread, then sent, is what the open session is told.
#[test]
fn a_reply_in_the_thread_is_sent_to_its_open_session() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_open_session(&mut ctx, &["claude"], "claude");
    let mut app = init_app(&mut ctx);
    ctx.update(&mut app, keys("RR/new<enter>iis this right?@@"));

    ctx.update(&mut app, keys("/right<enter>iare you sure?@@"));

    let sent = &prompts(&ctx)[1];
    assert!(sent.ends_with("\n\nare you sure?\n"), "{sent}");
    assert!(!sent.contains("is this right?"), "{sent}");
}

/// A message about the whole review has its answer in the bottom bar.
#[test]
fn an_open_session_answers_a_message_about_the_review() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_open_session(&mut ctx, &["claude"], "claude");
    let mut app = init_app(&mut ctx);
    ctx.update(&mut app, keys("RR/new<enter>ihello<ctrl+s>"));

    ctx.update(&mut app, keys("gg@look at it<enter>"));

    let sent = &prompts(&ctx)[0];
    assert!(
        sent.contains("look at it") && sent.contains("hello"),
        "{sent}"
    );
    assert!(!sent.contains("threads reply"), "{sent}");
    let file = review_file(&ctx);
    assert_eq!(file["messages"][0]["answer"]["body"], "It is fine.");
}

/// A session open elsewhere is told the line a comment is on now, which its file's edits may have moved.
#[test]
fn an_open_session_is_told_the_line_as_it_is_now() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_open_session(&mut ctx, &["claude"], "claude");
    let mut app = init_app(&mut ctx);
    ctx.update(&mut app, keys(".lines<enter>/new<enter>ihello<ctrl+s>"));
    fs::write(ctx.dir.join("lines.txt"), "one\ntwo\nkeep\nnew\nkeep\n").unwrap();

    ctx.update(&mut app, keys("gr/hello<enter>@look<enter>"));

    let sent = &prompts(&ctx)[0];
    assert!(sent.contains("/lines.txt:4\n"), "{sent}");
}

/// A comment on a removed line says so, as its number is not one of the file's now.
#[test]
fn an_open_session_is_told_that_a_line_was_removed() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_open_session(&mut ctx, &["claude"], "claude");
    let mut app = init_app(&mut ctx);

    ctx.update(&mut app, keys("RR/old<enter>iwhy?@@"));

    let sent = &prompts(&ctx)[0];
    assert!(sent.contains("/lines.txt:2 (removed)\n\n> old\n"), "{sent}");
}

/// A session recorded as `live:`, as it was once if it was open elsewhere, is continued as any is.
#[test]
fn a_thread_whose_session_was_open_elsewhere_goes_on_in_it() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["claude"], "");
    let mut app = init_app(&mut ctx);
    ctx.update(&mut app, keys("RR/new<enter>ihello<ctrl+s>"));
    let thread = review_file(&ctx)["threads"][0]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let session = ["--agent", "claude", "--agent-session", "live:abc-123"];
    review_cli_with_input(
        &ctx.dir,
        &[&["reply", &thread][..], &session].concat(),
        "Hi",
    )
    .unwrap();

    ctx.update(&mut app, keys("gr/hello<enter>@and now?<enter>"));

    assert_eq!(sent(&ctx)[1]["method"], "session/resume");
    assert_eq!(sent(&ctx)[1]["params"]["sessionId"], "abc-123");
    assert_eq!(times_asked(&ctx), 0);
}

/// Quitting while an agent is answering asks first, as its answer would not be in the thread.
#[test]
fn quitting_while_an_agent_answers_asks_first() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["claude"], "DO=slow");
    let mut app = async_app(&mut ctx);
    ctx.update(&mut app, keys("/new<enter>ihello@@"));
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
        ("New claude session", "new", "claude"),
        ("New agy session", "new", "agy"),
        ("fixing the parser", "abc-123", "claude"),
        ("naming things", "one", "agy"),
    ]
    .map(|(display, session, agent)| {
        serde_json::json!({"display": display, "session": session, "agent": agent}).to_string()
    })
    .join("\n");
    fs::write(ctx.dir.join(".git/sessions"), rows).unwrap();
    let general = &mut ctx.config().general;
    general.apps.insert(
        "sessions".to_owned(),
        [
            ("pipeline", "cat .git/sessions"),
            ("items", "json"),
            ("enter", "choose {session} {agent}"),
            ("alt+c", "choose {session} {agent} copy"),
        ]
        .map(|(part, value)| (part.to_owned(), value.to_owned()))
        .into(),
    );
    general.choose_session = "sessions".to_owned();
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
    ctx.config().general.choose_session = "nonesuch".to_owned();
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
    general.choose_session = "projects | sessions-in".to_owned();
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
    ctx.config().general.choose_session = "sessions-in".to_owned();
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
    general.choose_session = "projects | session-of".to_owned();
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
    general.choose_session = "projects | other | sessions-in | same".to_owned();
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

/// What `delta tui sessions` prints, in the project's root, as JSON.
fn listed_sessions(ctx: &mut TestContext) -> Vec<serde_json::Value> {
    let agents = ctx.config().general.agents.clone();
    let mut out = vec![];
    crate::threads::sessions::print(&agents, &ctx.dir, &mut out).unwrap();
    String::from_utf8(out)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

/// `delta tui sessions` lists a new session of each agent, then the agents' own, as they list them:
/// those of the project first, then the latest, with those that are open marked.
#[test]
fn the_agents_sessions_are_listed() {
    let mut ctx = setup_clone!();
    with_agents(&mut ctx, &["agy", "claude"], "");
    let agents = &mut ctx.config().general.agents;
    let lists = agents["claude"].replace(" sh", "LIST=1 sh");
    agents.insert("claude".to_owned(), lists);
    let session = |id: &str, title: &str, cwd: &std::path::Path, day: &str, open: bool| {
        let mut session = serde_json::json!({"sessionId": id, "title": title, "cwd": cwd,
            "updatedAt": format!("{day}T00:00:00.000Z")});
        if open {
            session["_meta"] = serde_json::json!({"delta-tui/open": true});
        }
        session.to_string()
    };
    let elsewhere = std::path::Path::new("/somewhere/else");
    let here = ctx.dir.canonicalize().unwrap();
    let sessions = [
        session("a", "Other work", elsewhere, "2021-05-02", true),
        session("b", "Old work here", &here, "2020-05-01", false),
        session("c", "Work\nhere", &here.join("src"), "2021-05-01", false),
    ];
    fs::write(ctx.dir.join(".git/listed"), sessions.join(",")).unwrap();

    let rows = listed_sessions(&mut ctx);

    let ids: Vec<(&str, &str)> = rows
        .iter()
        .map(|row| {
            let field = |name: &str| row[name].as_str().unwrap();
            (field("agent"), field("session"))
        })
        .collect();
    assert_eq!(
        ids,
        [
            ("agy", "new"),
            ("claude", "new"),
            ("claude", "c"),
            ("claude", "b"),
            ("claude", "a"),
            ("claude", "last"),
        ]
    );
    let display = |i: usize| rows[i]["display"].as_str().unwrap();
    assert_eq!(display(1), "New claude session");
    assert!(display(2).starts_with("Work here "), "{}", display(2));
    assert!(display(4).contains("else"), "{}", display(4));
    assert!(display(4).contains("open"), "{}", display(4));
    assert!(!display(3).contains("open"), "{}", display(3));
}

/// An agent whose sessions can't be listed says why in a row of its own, with the others' listed.
#[test]
fn an_agent_whose_sessions_cant_be_listed_says_why() {
    let mut ctx = setup_clone!();
    with_agents(&mut ctx, &["agy", "claude"], "");
    let agents = &mut ctx.config().general.agents;
    agents.insert(
        "agy".to_owned(),
        "echo 'no agy here' >&2; exit 1".to_owned(),
    );

    let rows = listed_sessions(&mut ctx);

    assert_eq!(rows.len(), 3, "{rows:?}");
    let said = rows[2]["display"].as_str().unwrap();
    assert!(
        said.contains("agy") && said.contains("no agy here"),
        "{said}"
    );
}

/// With no `choose-session`, sessions are chosen in the built-in pipeline app that lists them.
#[test]
fn sessions_are_chosen_in_the_built_in_pipeline_app_by_default() {
    let config = crate::config::configured("", "");
    assert_eq!(config.general.choose_session, "sessions");
    let app = &config.general.apps["sessions"];
    assert_eq!(app["pipeline"], "delta tui sessions");
    assert_eq!(app["enter"], "choose {session} {agent}");
    assert_eq!(config.binding_errors, Vec::<String>::new());
}

/// Settings that are no longer read say what to set in their place.
#[test]
fn settings_no_longer_read_say_what_to_set() {
    for setting in ["send-message-command", "live-session-command"] {
        let config = crate::config::configured("", &format!("[delta]\n    {setting} = x\n"));
        let wrong = config.binding_errors.join("\n");
        assert!(
            wrong.contains(setting) && wrong.contains("agent ="),
            "{wrong}"
        );
    }
}

/// Have the agents list the sessions `one`, which is open elsewhere, and `two`, which is not.
fn with_listed_sessions(ctx: &TestContext) {
    fs::write(
        ctx.dir.join(".git/listed"),
        r#"{"sessionId":"one","cwd":"/work/parser","title":"Fix the parser","_meta":{"delta-tui/open":true}},{"sessionId":"two","cwd":"/work/lexer","title":"Fix the lexer"}"#,
    )
    .unwrap();
}

/// The first reply from a session says what it is called and where it was started, and later ones
/// say nothing until another session replies.
#[test]
fn a_reply_says_which_session_it_is_from_when_that_changes() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["agy", "claude"], "LIST=1");
    with_listed_sessions(&ctx);
    choose(&ctx, "one claude");
    let mut app = async_app(&mut ctx);
    ctx.update(&mut app, keys("/new<enter>ihello@@"));
    let replies = |ctx: &mut TestContext, app: &mut crate::app::App, count: usize| {
        wait_until(ctx, app, |ctx, app| {
            app.state.running_messages.is_empty()
                && comments(ctx)
                    .iter()
                    .filter(|c| c["agent"].is_string())
                    .count()
                    == count
        });
    };
    let shows = |screen: &str, title: &str| screen.matches(title).count();
    replies(&mut ctx, &mut app, 1);
    let from = "claude [now] ('Fix the parser' started in /work/parser, local-only)";
    wait_until(&mut ctx, &mut app, |ctx, _| screen_text(ctx).contains(from));

    ctx.update(&mut app, keys("/hello<enter>@again<enter>"));
    replies(&mut ctx, &mut app, 2);
    assert_eq!(shows(&screen_text(&ctx), "Fix the parser"), 1);

    choose(&ctx, "two agy");
    ctx.update(&mut app, keys("/hello<enter>@@agy you?<enter>"));
    replies(&mut ctx, &mut app, 3);
    // The third is below what the screen shows.
    ctx.update(&mut app, keys("G"));
    wait_until(&mut ctx, &mut app, |ctx, _| {
        screen_text(ctx).contains("'Fix the lexer' started in /work/lexer")
    });
}

/// The box a reply is written in says which session it will go to, and the directory it works in:
/// its own where it is open, and otherwise the one delta tui is in, where it is started.
#[test]
fn the_reply_box_says_where_the_message_will_go() {
    for (session, to) in [
        (
            "one",
            "Reply (editing, to open session in /work/parser: 'Fix the parser')",
        ),
        ("two", "Reply (editing, to session in "),
    ] {
        let mut ctx = setup_clone!();
        setup(&mut ctx);
        with_agents(&mut ctx, &["claude"], "LIST=1");
        with_listed_sessions(&ctx);
        choose(&ctx, &format!("{session} claude"));
        let mut app = async_app(&mut ctx);
        ctx.update(&mut app, keys("/new<enter>ihello@@"));
        wait_until(&mut ctx, &mut app, |ctx, app| {
            app.state.running_messages.is_empty() && comments(ctx).len() == 2
        });

        ctx.update(&mut app, keys("/hello<enter>i"));

        wait_until(&mut ctx, &mut app, |ctx, _| screen_text(ctx).contains(to));
        let screen = screen_text(&ctx);
        if session == "two" {
            // The end of the test repository's directory, and not the session's own.
            let box_text = screen.split("Reply (editing").nth(1).unwrap();
            assert!(box_text.contains("/local"), "{screen}");
            assert!(!box_text.contains("/work/lexer"), "{screen}");
        }
    }
}

/// With no session in the thread, the box says nothing of where a message will go: it is asked.
#[test]
fn the_reply_box_of_a_thread_with_no_session_doesnt_say_where_it_goes() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["agy", "claude"], "");
    let mut app = init_app(&mut ctx);
    ctx.update(&mut app, keys("RR/new<enter>ihello<ctrl+s>/hello<enter>i"));
    let screen = screen_text(&ctx);
    assert!(screen.contains("Reply (editing)"), "{screen}");
}

/// Agents are not asked again and again for the name of a session none of them has.
#[test]
fn a_session_no_agent_has_is_asked_for_once() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["agy", "claude"], "");
    choose(&ctx, "abc-123 claude");
    let mut app = async_app(&mut ctx);
    ctx.update(&mut app, keys("/new<enter>ihello@@"));
    let lists = |ctx: &TestContext| methods(ctx).iter().filter(|m| *m == "session/list").count();
    wait_until(&mut ctx, &mut app, |ctx, app| {
        app.state.running_messages.is_empty() && lists(ctx) >= 2
    });

    for _ in 0..30 {
        ctx.update(&mut app, vec![crossterm::event::Event::FocusGained]);
        std::thread::sleep(std::time::Duration::from_millis(20));
    }

    // Of each agent as the turn began, if it was shown then, and once it ended.
    assert!(lists(&ctx) <= 4, "{:?}", methods(&ctx));
}

/// With an agent's name typed, enter starts a new session of its, rather than sending the message to
/// a session that has the name in its title.
#[test]
fn typing_an_agents_name_selects_a_new_session_of_its() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["agy", "claude"], "LIST=1");
    fs::write(
        ctx.dir.join(".git/listed"),
        r#"{"sessionId":"one","cwd":"/work","title":"Claude-personal busy","updatedAt":"2026-01-01T00:00:00Z"}"#,
    )
    .unwrap();
    let rows: Vec<String> = listed_sessions(&mut ctx)
        .iter()
        .map(|row| row.to_string())
        .collect();
    fs::write(ctx.dir.join(".git/rows"), rows.join("\n")).unwrap();
    fs::remove_file(ctx.dir.join(".git/agent-log")).unwrap();
    let general = &mut ctx.config().general;
    general.choose_session = "sessions".to_owned();
    general
        .apps
        .get_mut("sessions")
        .unwrap()
        .insert("pipeline".to_owned(), "cat .git/rows".to_owned());
    let mut app = init_app(&mut ctx);

    ctx.update(&mut app, keys("RR/new<enter>ihello@@claude<enter>"));

    assert_eq!(
        methods(&ctx),
        ["initialize", "session/new", "session/prompt"]
    );
}

/// What `delta tui send` prints for a message to `session`, or a new one, and whether it is answered.
fn sent_by_command(ctx: &mut TestContext, session: Option<&str>) -> (Vec<serde_json::Value>, bool) {
    let agents = ctx.config().general.agents.clone();
    let mut out = vec![];
    let answered = crate::threads::send::run(
        &agents,
        "claude",
        session.map(str::to_owned),
        &ctx.dir,
        "is it right?".to_owned(),
        &mut out,
    )
    .unwrap();
    let lines = String::from_utf8(out).unwrap();
    let printed = lines
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).unwrap())
        // Tests that run at once have sessions with the same ids.
        .filter(|event| event["type"] != "waiting")
        .collect();
    (printed, answered)
}

/// Other programs send messages to sessions as delta tui does, and are told what comes of it.
#[test]
fn another_program_can_send_a_message_to_a_session() {
    let mut ctx = setup_clone!();
    with_agents(&mut ctx, &["claude"], "");
    for (session, id) in [(None, "new-1"), (Some("abc"), "abc")] {
        let (printed, answered) = sent_by_command(&mut ctx, session);
        assert!(answered);
        assert_eq!(
            printed[0],
            serde_json::json!({"type": "session", "session": id})
        );
        assert_eq!(printed[1]["type"], "progress");
        assert_eq!(
            printed.last(),
            Some(&serde_json::json!({"type": "reply", "body": "It is fine."}))
        );
    }
    assert_eq!(prompts(&ctx), ["is it right?", "is it right?"]);
}

#[test]
fn another_program_is_told_why_a_message_wasnt_answered() {
    let mut ctx = setup_clone!();
    with_agents(&mut ctx, &["claude"], "DO=gone");
    let (printed, answered) = sent_by_command(&mut ctx, Some("abc"));
    assert!(!answered);
    assert_eq!(
        printed,
        [serde_json::json!({"type": "failed",
            "body": "Couldn't ask claude: No such session. Choose another session"})]
    );
}

/// A session's name arriving doesn't draw the diff again: a key pressed while it did would act on
/// the rows drawn so far.
#[test]
fn the_diff_is_not_drawn_again_when_a_sessions_name_arrives() {
    let mut ctx = setup_clone!();
    setup(&mut ctx);
    with_agents(&mut ctx, &["claude"], "LIST=1");
    with_listed_sessions(&ctx);
    choose(&ctx, "one claude");
    let mut app = async_app(&mut ctx);
    ctx.update(&mut app, keys("/new<enter>ihello@@"));

    // Shown as the agent answers, or after, but not before its reply is there.
    wait_until(&mut ctx, &mut app, |_, app| {
        app.state.running_messages.is_empty()
    });
    crate::threads::session_names::ask_again(None);
    let listed = fs::read_to_string(ctx.dir.join(".git/listed")).unwrap();
    let renamed = listed.replace("Fix the parser", "Renamed");
    fs::write(ctx.dir.join(".git/listed"), renamed).unwrap();
    ctx.update(&mut app, keys("/old<enter>"));
    app.screen_mut().redecorate();
    let row = |app: &crate::app::App| {
        let row = app.screen().get_selected_item().rendered.clone();
        row.expect("a line of the diff is drawn")
    };
    let was = row(&app);
    wait_until(&mut ctx, &mut app, |ctx, _| {
        screen_text(ctx).contains("'Renamed'")
    });

    assert!(std::rc::Rc::ptr_eq(&was, &row(&app)));
}
