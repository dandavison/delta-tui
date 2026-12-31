//! Sending a message to a session that is open in another program, and following its answer.

use super::{
    agent::{Doing, Entry, Open, WayIn},
    input::draft,
    terminal::{Pane, run},
};
use serde_json::{Value, json};
use std::{
    fs::File,
    process::Command,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

/// How often the session is looked at.
const EVERY: Duration = Duration::from_millis(200);

/// How long a session has to show what is pasted or a key pressed, and, doing nothing, to have a
/// message in its transcript.
const SHOWS_WITHIN: Duration = Duration::from_secs(3);
const TAKES_WITHIN: Duration = Duration::from_secs(20);

/// How long a session does nothing, with no end to its turn in its transcript, before it has ended.
const RESTS: Duration = Duration::from_secs(3);

/// Why a turn ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Reason {
    EndTurn,
    Cancelled,
}

impl Reason {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::EndTurn => "end_turn",
            Self::Cancelled => "cancelled",
        }
    }
}

/// Send `text` to the session `open`, giving `on_update` each of the agent's updates as ACP has them,
/// until the turn that answers it ends, or it is `cancelled`, which leaves the agent at it, as the
/// person may be using the session. Nothing is sent, and why is said, if the session is asking the
/// person something, if they have typed something and not sent it, or if that can't be told.
///
/// A session that is working takes a message when it can: at its next step, to answer in the turn
/// it is in, or once that has ended.
pub(super) fn send(
    open: &Open,
    text: &str,
    cancelled: &AtomicBool,
    on_update: &mut dyn FnMut(Value),
) -> Result<Reason, String> {
    let mut transcript = open.transcript();
    match &open.way_in {
        WayIn::Typed(pane) => {
            let _one_at_a_time = lock(&open.id)?;
            type_in(open, pane, text)?;
        }
        WayIn::Command(words, option) => {
            let message = format!("{option}={text}");
            run(Command::new(&words[0]).args(&words[1..]).arg(message), "")?;
        }
    }
    let mut answer = Answer::new(text);
    let mut notes = 0;
    let mut noted = None;
    let mut resting_since = None;
    while !cancelled.load(Ordering::SeqCst) {
        for entry in transcript.more() {
            if let Some(reason) = answer.take(entry, on_update) {
                return Ok(reason);
            }
        }
        let doing = open
            .doing()
            .ok_or("it was closed before it answered. The message may be in it")?;
        let title = match &doing {
            Doing::Waiting(what) => Some(format!("Waiting for you in its terminal: {what}")),
            Doing::Working if !answer.asked => {
                Some("Sent. The agent takes it when it can".to_owned())
            }
            _ => None,
        };
        if title != noted {
            if let Some(title) = &title {
                notes += 1;
                on_update(json!({
                    "sessionUpdate": "tool_call", "toolCallId": format!("delta-{notes}"),
                    "title": title,
                }));
            }
            noted = title;
        }
        if doing != Doing::Nothing {
            resting_since = None;
        } else {
            let resting = resting_since.get_or_insert_with(Instant::now).elapsed();
            if answer.asked && resting > RESTS {
                return Ok(Reason::EndTurn);
            }
            if resting > TAKES_WITHIN {
                return Err("it did not take the message. Look at its terminal".to_owned());
            }
        }
        std::thread::sleep(EVERY);
    }
    Ok(Reason::Cancelled)
}

/// Paste `text` into the input box of `open`, which is in `pane`, and press enter.
fn type_in(open: &Open, pane: &Pane, text: &str) -> Result<(), String> {
    match open.doing() {
        None => return Err("it was closed".to_owned()),
        Some(Doing::Waiting(what)) => {
            return Err(format!(
                "it is waiting for you in its terminal ({what}). Answer it there first"
            ));
        }
        Some(_) => {}
    }
    let typed = || Ok::<_, String>(draft(&pane.screen()?));
    match typed()? {
        Some(typed) if typed.is_empty() => {}
        Some(typed) => {
            let start: String = typed.chars().take(60).collect();
            return Err(format!(
                "you have typed something there and not sent it: '{start}'. Send or clear it first"
            ));
        }
        None => {
            return Err(
                "its input box isn't on its screen. Go to it, and close what is over it".to_owned(),
            );
        }
    }
    pane.paste(text)?;
    let until = |holds: &dyn Fn(&str) -> bool| {
        let start = Instant::now();
        while start.elapsed() < SHOWS_WITHIN {
            if typed()?.is_some_and(|typed| holds(&typed)) {
                return Ok::<_, String>(true);
            }
            std::thread::sleep(EVERY / 2);
        }
        Ok(false)
    };
    // Enter is pressed only on what is seen to be there: a question that came up meanwhile would
    // take it as an answer.
    if !until(&|typed| !typed.is_empty())? {
        return Err("it did not show what was pasted into it. Look at its terminal".to_owned());
    }
    pane.press_enter()?;
    if !until(&str::is_empty)? {
        return Err(
            "the message is in its input box, but was not sent. Send it in its terminal".to_owned(),
        );
    }
    Ok(())
}

/// Wait for any other delta that is typing in the session `id`, and keep others from it until this
/// is dropped.
fn lock(id: &str) -> Result<File, String> {
    let name: String = id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .collect();
    let path = std::env::temp_dir().join(format!("delta-typing-{name}.lock"));
    let failed = |e: std::io::Error| format!("couldn't lock {}: {e}", path.display());
    let file = File::create(&path).map_err(failed)?;
    file.lock().map_err(failed)?;
    Ok(file)
}

/// The answer to a message, followed in a transcript.
struct Answer {
    /// The message, its whitespace apart, as an agent may change it.
    message: String,
    /// Whether the transcript has the message yet.
    asked: bool,
}

impl Answer {
    fn new(message: &str) -> Self {
        Self {
            message: words(message),
            asked: false,
        }
    }

    /// Take the next `entry`, giving `on_update` what it is if it is of the answer, and return why
    /// the turn ended if it is its end.
    fn take(&mut self, entry: Entry, on_update: &mut dyn FnMut(Value)) -> Option<Reason> {
        if !self.asked {
            self.asked =
                matches!(&entry, Entry::Asked(text) if words(text).contains(&self.message));
            return None;
        }
        match entry {
            Entry::Said { id, text } => on_update(json!({
                "sessionUpdate": "agent_message_chunk", "messageId": id,
                "content": {"type": "text", "text": text},
            })),
            Entry::Tool { id, title } => on_update(json!({
                "sessionUpdate": "tool_call", "toolCallId": id, "title": title,
            })),
            Entry::Ended => return Some(Reason::EndTurn),
            Entry::Stopped => return Some(Reason::Cancelled),
            // What the person says next is taken in the same turn.
            Entry::Asked(_) => {}
        }
        None
    }
}

fn words(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn said(text: &str) -> Entry {
        Entry::Said {
            id: text.to_owned(),
            text: text.to_owned(),
        }
    }

    fn asked(text: &str) -> Entry {
        Entry::Asked(text.to_owned())
    }

    /// The texts of the answer to `Is it right?`, and why it ended.
    fn answer(entries: Vec<Entry>) -> (Vec<String>, Option<Reason>) {
        let mut answer = Answer::new("Is it\nright?");
        let mut texts = vec![];
        let ended = entries.into_iter().find_map(|entry| {
            answer.take(entry, &mut |update| {
                texts.extend(update["content"]["text"].as_str().map(str::to_owned));
            })
        });
        (texts, ended)
    }

    #[test]
    fn the_answer_is_what_is_said_from_the_message_to_the_end_of_its_turn() {
        let entries = vec![
            said("Before."),
            Entry::Ended,
            asked("Is it right?\n"),
            said("Yes."),
            asked("thanks"),
            said("Any time."),
            Entry::Ended,
        ];
        let texts = vec!["Yes.".to_owned(), "Any time.".to_owned()];
        assert_eq!(answer(entries), (texts, Some(Reason::EndTurn)));
    }

    #[test]
    fn a_turn_the_person_stops_is_cancelled() {
        let entries = vec![asked("Is it right?"), said("Hm"), Entry::Stopped];
        assert_eq!(
            answer(entries),
            (vec!["Hm".to_owned()], Some(Reason::Cancelled))
        );
    }

    #[test]
    fn nothing_ends_before_the_message_is_there() {
        assert_eq!(answer(vec![Entry::Stopped, Entry::Ended]), (vec![], None));
    }
}
