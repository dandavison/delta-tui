//! Stored threads and messages, anchoring, import, quoting, and markdown rendering for
//! line-anchored threads, used by both workspace threads and reviews. They are stored in a
//! database (see [`super::db`]); messages to agents are in [`super::messages`].

use super::{Reaction, Side, Subject, Thread};
use crate::{Res, error::Error};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};

/// How many lines before and after a comment's line an anchor records.
pub(crate) const CONTEXT: usize = 3;

/// How many lines before and after a comment's line to quote in markdown (`threads show` and
/// agent messages).
pub(crate) const QUOTE_CONTEXT: usize = 5;

/// Status message when a comment or reply is saved as local-only.
pub(crate) const ADDED_LOCAL: &str = "Comment added, local-only";

/// Why a thread's first comment can't be deleted while it has replies.
pub(crate) const HAS_REPLIES: &str =
    "Couldn't delete the comment: it starts a thread with replies. Delete the replies first";

/// Comments on a line (or whole file): the first and its replies.
#[derive(Serialize, Deserialize)]
pub(crate) struct StoredThread {
    pub id: String,
    pub anchor: Anchor,
    /// What the thread is on: its anchor's line, or its whole file.
    pub subject: Subject,
    pub resolved: bool,
    /// The GitHub id of the thread's first comment, once it is on GitHub (PRs only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub github: Option<String>,
    pub comments: Vec<StoredComment>,
}

/// One stored comment inside a [`StoredThread`].
#[derive(Serialize, Deserialize)]
pub(crate) struct StoredComment {
    pub id: String,
    /// The id of the PR review the comment is in: none for a local-only comment (always none for
    /// workspace threads).
    pub review: Option<String>,
    pub author: String,
    /// The name of the agent that wrote the comment as the reviewer, if one did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// Where that agent runs, as it said.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    pub body: String,
    pub created_at: chrono::DateTime<chrono::FixedOffset>,
    /// The comment's id on GitHub, once it has been posted there (PRs only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub github: Option<String>,
    /// The comment's page on GitHub, for a copy of a comment there (PRs only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// For a draft comment, when an attempt to post it began that may not have finished (PRs only).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub posting_since: Option<chrono::DateTime<chrono::FixedOffset>>,
    /// For a copy of a comment on GitHub, the reactions to it there (PRs only).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reactions: Vec<Reaction>,
    /// For an agent's local-only comment, whether it is the progress `threads progress` writes,
    /// which the agent's reply replaces.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unfinished: bool,
}

/// Metadata for a `Subject::Commit` thread so it can re-anchor after a rebase, reword, or amend.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct CommitAnchor {
    /// Full 40-char commit OID.
    pub oid: String,
    /// Stable git patch-id of the commit's diff (empty for empty or merge commits).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub patch_id: String,
    /// First line (summary) of the commit message.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub subject: String,
}

/// Where a thread is anchored: a line of a file, with its text and surrounding lines so it can be
/// found again after edits or new commits.
#[derive(Serialize, Deserialize)]
pub(crate) struct Anchor {
    pub path: String,
    pub side: Side,
    pub line: u32,
    /// For a thread on several lines, the first: `line` is the last.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_line: Option<u32>,
    /// Commit oid for a PR or commit thread, or empty for a workspace file thread.
    pub commit: String,
    /// The line, or empty if the file was shorter than `line`.
    pub text: Vec<String>,
    /// Up to [`CONTEXT`] lines before the line, and after it.
    pub before: Vec<String>,
    pub after: Vec<String>,
    /// For a `Subject::Commit` thread, its OID, patch-id, and subject for re-anchoring across
    /// history rewrites.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_anchor: Option<CommitAnchor>,
}

impl Anchor {
    /// The first line of a thread on several lines whose last line is now `line`: it keeps as
    /// many lines as it was started on.
    pub fn start_line_at(&self, line: u32) -> Option<u32> {
        line.checked_sub(self.line.checked_sub(self.start_line?)?)
    }
}

/// A message from the user to an agent.
#[derive(Serialize, Deserialize)]
pub(crate) struct StoredMessage {
    pub id: String,
    pub body: String,
    /// The thread the message is about, if it is about one rather than the whole target.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<String>,
    /// The agent the message is for: the one it was sent to, or, once `listen` has printed it, the
    /// one it was printed to. None if the first agent to listen takes it, or one that gave no name
    /// has taken it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<String>,
    /// For a PR message, the commits the PR's diff was of when sent (empty for workspace messages).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub commit: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub merge_base: String,
    pub created_at: chrono::DateTime<chrono::FixedOffset>,
    /// When `listen` printed it to an agent (or an agent was started for it); none until
    /// then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delivered_at: Option<chrono::DateTime<chrono::FixedOffset>>,
    /// When the agent replied in the message's thread, answered the message, or said it had
    /// finished with `threads progress --done`, or when the agent started for it exited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done_at: Option<chrono::DateTime<chrono::FixedOffset>>,
    /// Short label for the task (e.g. `"walkthrough"`), when sent from a named prompt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Latest progress line posted by an agent working on this message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress: Option<String>,
    /// An agent's answer to a message about the whole target, which has no thread to reply in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<StoredAnswer>,
}

/// An agent's answer to a message about the whole target.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct StoredAnswer {
    pub body: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    pub at: chrono::DateTime<chrono::FixedOffset>,
}

/// JSON input for `delta tui threads import`.
#[derive(Deserialize)]
pub struct ImportPayload {
    pub threads: Vec<ImportThread>,
}

/// One thread in [`ImportPayload`].
#[derive(Deserialize)]
pub struct ImportThread {
    pub id: Option<String>,
    pub path: Option<String>,
    pub line: Option<u32>,
    pub quote: Option<String>,
    pub context: Option<String>,
    #[serde(default)]
    pub resolved: bool,
    pub comments: Vec<ImportComment>,
}

/// One comment in [`ImportThread`].
#[derive(Deserialize)]
pub struct ImportComment {
    pub id: Option<String>,
    pub author: String,
    pub body: String,
    pub created_at: Option<chrono::DateTime<chrono::FixedOffset>>,
}

/// Lines around a thread's line, for markdown display.
pub(crate) struct Quote {
    pub before: Vec<String>,
    pub text: Vec<String>,
    pub after: Vec<String>,
}

/// A thread as [`threads_markdown`] prints it.
pub(crate) struct MarkdownThread<'a> {
    pub thread: &'a Thread,
    pub old_side: bool,
    /// The line it was started on, if known, for a thread whose line has gone.
    pub recorded_line: Option<u32>,
    pub quote: Quote,
}

/// An id for a new thread, comment, message, or review.
pub(crate) fn new_id() -> String {
    use sha2::{Digest, Sha256};
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    let seed = format!(
        "{nanos} {} {}",
        std::process::id(),
        COUNT.fetch_add(1, Ordering::Relaxed)
    );
    Sha256::digest(seed.as_bytes())[..6]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Build an [`Anchor`] at 1-based `line` in `lines`.
pub(crate) fn build_anchor(
    lines: &[String],
    path: &str,
    side: Side,
    line: u32,
    commit: String,
) -> Anchor {
    let i = line.saturating_sub(1) as usize;
    let text = lines.get(i).cloned().into_iter().collect();
    let end = i.min(lines.len());
    let before = lines[i.saturating_sub(CONTEXT).min(end)..end].to_vec();
    let after = lines
        .get(i + 1..)
        .unwrap_or_default()
        .iter()
        .take(CONTEXT)
        .cloned()
        .collect();
    Anchor {
        path: path.to_owned(),
        side,
        line,
        start_line: None,
        commit,
        text,
        before,
        after,
        commit_anchor: None,
    }
}

/// The 1-based line number that `anchor`'s line is in `lines`: of the lines matching its text,
/// the one with the most matching surrounding lines, and of those the nearest to `anchor.line`.
/// Where an anchor was found in a file's lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Located {
    /// 1-based line number.
    pub line: u32,
    /// Whether the line's text still matches `anchor.text` exactly (required for forge posting).
    pub exact: bool,
}

/// Whether `a` and `b` share meaningful text (prefix match or word overlap), used to distinguish
/// an edited line from an unrelated neighbor when matching at file boundaries or with one-sided
/// context.
fn text_overlap(a: &str, b: &str) -> bool {
    let a = a.trim();
    let b = b.trim();
    if a.is_empty() || b.is_empty() {
        return false;
    }
    if b.starts_with(a) || a.starts_with(b) {
        return true;
    }
    let words_a: Vec<&str> = a.split_whitespace().collect();
    let words_b: Vec<&str> = b.split_whitespace().collect();
    let (shorter, longer) = if words_a.len() <= words_b.len() {
        (&words_a, &words_b)
    } else {
        (&words_b, &words_a)
    };
    let shared: Vec<&str> = shorter
        .iter()
        .copied()
        .filter(|w| longer.contains(w))
        .collect();
    let enough_words = shared.len() >= 2 || shared.iter().any(|w| w.len() >= 4);
    enough_words && shared.len() * 2 >= shorter.len()
}

pub(crate) fn locate(anchor: &Anchor, lines: &[String]) -> Option<Located> {
    let [text] = anchor.text.as_slice() else {
        return None;
    };
    let context_matches = |i: usize| -> (usize, usize) {
        let before = anchor
            .before
            .iter()
            .rev()
            .enumerate()
            .filter(|(k, line)| i.checked_sub(k + 1).and_then(|j| lines.get(j)) == Some(line))
            .count();
        let after = anchor
            .after
            .iter()
            .enumerate()
            .filter(|(k, line)| lines.get(i + k + 1) == Some(line))
            .count();
        (before, after)
    };
    if let Some(line) = (0..lines.len())
        .filter(|&i| lines[i] == *text)
        .max_by_key(|&i| {
            let (before, after) = context_matches(i);
            let distance = (i + 1).abs_diff(anchor.line as usize);
            (before + after, std::cmp::Reverse(distance))
        })
    {
        return u32::try_from(line + 1)
            .ok()
            .map(|line| Located { line, exact: true });
    }
    // Exact line text no longer exists (e.g. the line was edited in place). Try to keep the thread
    // in place by matching surrounding context: both sides bracketing a line, or one side + strong
    // text overlap.
    let line = (0..lines.len())
        .filter(|&i| {
            let (before, after) = context_matches(i);
            let bracketed = before > 0 && after > 0;
            let boundary_with_overlap = match (anchor.before.is_empty(), anchor.after.is_empty()) {
                (true, true) => lines.len() == 1 && text_overlap(text, &lines[i]),
                (true, false) => i == 0 && after > 0 && text_overlap(text, &lines[i]),
                (false, true) => {
                    i + 1 == lines.len() && before > 0 && text_overlap(text, &lines[i])
                }
                (false, false) => (before > 0 || after > 0) && text_overlap(text, &lines[i]),
            };
            bracketed || boundary_with_overlap
        })
        .max_by_key(|&i| {
            let (before, after) = context_matches(i);
            let overlap = usize::from(text_overlap(text, &lines[i]));
            let distance = (i + 1).abs_diff(anchor.line as usize);
            (before + after, overlap, std::cmp::Reverse(distance))
        })?;
    u32::try_from(line + 1)
        .ok()
        .map(|line| Located { line, exact: false })
}

/// Normalize text for matching plain-text quotes against markdown lines: strip common inline
/// markdown delimiters and collapse whitespace.
fn normalize_for_match(s: &str) -> String {
    let stripped: String = s
        .chars()
        .filter(|&c| !matches!(c, '*' | '_' | '`' | '~'))
        .collect();
    stripped.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Find the 1-based line number in `lines` matching `quote` (preferring a line that also matches
/// `context`), or falling back to `context`.
pub(crate) fn find_line_for_quote(
    lines: &[String],
    quote: Option<&str>,
    context: Option<&str>,
) -> Option<u32> {
    let quote = quote.map(str::trim).filter(|s| !s.is_empty());
    let context = context.map(str::trim).filter(|s| !s.is_empty());
    let normalized_lines: Vec<String> = lines.iter().map(|l| normalize_for_match(l)).collect();
    let find_matches = |needle: &str| -> Vec<usize> {
        let exact: Vec<usize> = lines
            .iter()
            .enumerate()
            .filter_map(|(i, l)| l.contains(needle).then_some(i))
            .collect();
        if !exact.is_empty() {
            return exact;
        }
        let norm = normalize_for_match(needle);
        if norm.is_empty() {
            return vec![];
        }
        normalized_lines
            .iter()
            .enumerate()
            .filter_map(|(i, l)| l.contains(&norm).then_some(i))
            .collect()
    };

    if let Some(q) = quote {
        let hits = find_matches(q);
        if hits.len() == 1 {
            return Some(hits[0] as u32 + 1);
        }
        if !hits.is_empty() {
            if let Some(ctx) = context {
                let norm_ctx = normalize_for_match(ctx);
                if let Some(&hit) = hits.iter().find(|&&i| {
                    lines[i].contains(ctx)
                        || (!norm_ctx.is_empty() && normalized_lines[i].contains(&norm_ctx))
                }) {
                    return Some(hit as u32 + 1);
                }
            }
            return Some(hits[0] as u32 + 1);
        }
    }
    if let Some(ctx) = context
        && let Some(&hit) = find_matches(ctx).first()
    {
        return Some(hit as u32 + 1);
    }
    None
}

/// Put `comment` after `thread`'s comments, in place of its agent's unfinished comment there, if
/// it has one, keeping that comment's id: it goes after the comments written since. Returns the
/// id it has in the thread.
pub(crate) fn replace_unfinished(thread: &mut StoredThread, mut comment: StoredComment) -> String {
    let unfinished = thread
        .comments
        .iter()
        .position(|c| c.unfinished && comment.agent.is_some() && c.agent == comment.agent);
    if let Some(i) = unfinished {
        comment.id = thread.comments.remove(i).id;
    }
    let id = comment.id.clone();
    thread.comments.push(comment);
    id
}

/// Prepare imported threads from `payload`, anchoring each against `read_lines(path)`, then merge
/// them idempotently into `target` (updating resolved state and appending any new comment ids).
pub(crate) fn prepare_import(
    payload: ImportPayload,
    default_path: Option<&str>,
    commit: &str,
    mut read_lines: impl FnMut(&str) -> Res<Vec<String>>,
) -> Res<Vec<StoredThread>> {
    let now = chrono::Local::now().fixed_offset();
    let mut cached: HashMap<String, Vec<String>> = HashMap::new();
    let mut prepared = Vec::with_capacity(payload.threads.len());
    for thread in payload.threads {
        if thread.comments.is_empty() {
            continue;
        }
        let path = thread
            .path
            .or_else(|| default_path.map(str::to_owned))
            .ok_or_else(|| {
                Error::Threads("Imported thread has no `path` and no `--path` was given".to_owned())
            })?;
        if !cached.contains_key(&path) {
            cached.insert(path.clone(), read_lines(&path)?);
        }
        let lines = &cached[&path];
        let matched_line = thread
            .line
            .filter(|&l| l >= 1 && l as usize <= lines.len())
            .or_else(|| {
                find_line_for_quote(lines, thread.quote.as_deref(), thread.context.as_deref())
            });
        let (subject, anchor) = match matched_line {
            Some(line) => (
                Subject::Line,
                build_anchor(lines, &path, Side::New, line, commit.to_owned()),
            ),
            None => (
                Subject::File,
                Anchor {
                    path,
                    side: Side::New,
                    line: 1,
                    start_line: None,
                    commit: commit.to_owned(),
                    text: thread.quote.into_iter().collect(),
                    before: vec![],
                    after: vec![],
                    commit_anchor: None,
                },
            ),
        };
        let comments = thread
            .comments
            .into_iter()
            .map(|c| StoredComment {
                id: c.id.unwrap_or_else(new_id),
                review: None,
                author: c.author,
                agent: None,
                session: None,
                body: c.body,
                created_at: c.created_at.unwrap_or(now),
                github: None,
                url: None,
                posting_since: None,
                reactions: vec![],
                unfinished: false,
            })
            .collect();
        prepared.push(StoredThread {
            id: thread.id.unwrap_or_else(new_id),
            anchor,
            subject,
            resolved: thread.resolved,
            github: None,
            comments,
        });
    }
    Ok(prepared)
}

/// Merge `prepared` threads (from [`prepare_import`]) into `existing` idempotently by id. A thread
/// imported for another file than before moves to it, as anchored there, keeping its comments.
pub(crate) fn merge_imported(existing: &mut Vec<StoredThread>, prepared: Vec<StoredThread>) {
    for thread in prepared {
        if let Some(slot) = existing.iter_mut().find(|t| t.id == thread.id) {
            if slot.anchor.path != thread.anchor.path {
                slot.anchor = thread.anchor;
                slot.subject = thread.subject;
            }
            slot.resolved = thread.resolved;
            let known: HashSet<String> = slot.comments.iter().map(|c| c.id.clone()).collect();
            for comment in thread.comments {
                if !known.contains(&comment.id) {
                    slot.comments.push(comment);
                }
            }
        } else {
            existing.push(thread);
        }
    }
}

/// Extract a [`Quote`] for `thread` from `lines` (falling back to `anchor` when `thread.line` is
/// outdated or out of bounds).
pub(crate) fn quote_from_lines(thread: &Thread, anchor: &Anchor, lines: &[String]) -> Quote {
    let Some((_, line)) = thread.line else {
        return Quote {
            before: anchor.before.clone(),
            text: anchor.text.clone(),
            after: anchor.after.clone(),
        };
    };
    let (start, end) = (thread.start_line.unwrap_or(line) as usize, line as usize);
    if start == 0 || start > end || end > lines.len() {
        return Quote {
            before: anchor.before.clone(),
            text: anchor.text.clone(),
            after: anchor.after.clone(),
        };
    }
    Quote {
        before: lines[(start - 1).saturating_sub(QUOTE_CONTEXT)..start - 1].to_vec(),
        text: lines[start - 1..end].to_vec(),
        after: lines[end..(end + QUOTE_CONTEXT).min(lines.len())].to_vec(),
    }
}

/// `threads`, or only the thread `only`, as [`threads_markdown`] prints them, each with the anchor
/// `stored` records for it and the lines `quote` gives.
pub(crate) fn markdown_of(
    stored: &[StoredThread],
    threads: &[Thread],
    only: Option<&str>,
    mut quote: impl FnMut(&Thread, &Anchor) -> Res<Quote>,
) -> Res<String> {
    let entries = threads
        .iter()
        .filter(|thread| only.is_none_or(|id| thread.id == id))
        .map(|thread| {
            let anchor = &stored
                .iter()
                .find(|t| t.id == thread.id)
                .ok_or_else(|| {
                    Error::Threads(format!(
                        "Thread {} changed while threads were printed: print them again",
                        thread.id
                    ))
                })?
                .anchor;
            Ok(MarkdownThread {
                thread,
                old_side: anchor.side == Side::Old,
                recorded_line: Some(anchor.line),
                quote: quote(thread, anchor)?,
            })
        })
        .collect::<Res<Vec<_>>>()?;
    Ok(threads_markdown(entries))
}

/// Format `threads` as markdown: by file and line, each under a heading with its id, quoted
/// context lines (with the target line marked `>`), and its comments.
pub(crate) fn threads_markdown(mut threads: Vec<MarkdownThread>) -> String {
    threads.sort_by_key(|entry| {
        let line = entry.thread.line.map(|(side, n)| (n, side == Side::Old));
        (entry.thread.path.clone(), line)
    });
    let mut out = String::new();
    for MarkdownThread {
        thread,
        old_side,
        recorded_line,
        quote,
    } in &threads
    {
        let old = if *old_side { " (old side)" } else { "" };
        let place = match (thread.line, recorded_line) {
            _ if thread.subject == Subject::Review => "Review".to_owned(),
            _ if thread.subject == Subject::Walkthrough => "Walkthrough".to_owned(),
            (Some((_, n)), _) if thread.subject == Subject::PrBody => {
                let changed = if thread.anchor_changed {
                    " (anchor changed)"
                } else {
                    ""
                };
                format!("PR description:{n}{changed}")
            }
            (None, Some(n)) if thread.subject == Subject::PrBody && *n > 0 => {
                format!("PR description (outdated: was line {n})")
            }
            _ if thread.subject == Subject::PrBody => "PR description".to_owned(),
            _ if thread.subject == Subject::Commit => {
                let short = &thread.path[..thread.path.len().min(7)];
                let changed = if thread.anchor_changed {
                    " (commit changed)"
                } else {
                    ""
                };
                match thread.commit_subject.as_deref().filter(|s| !s.is_empty()) {
                    Some(subject) => format!("Commit {short}: {subject}{changed}"),
                    None => format!("Commit {short}{changed}"),
                }
            }
            _ if thread.subject == Subject::File => format!("{} (file)", thread.path),
            (Some((_, n)), _) => {
                let changed = if thread.anchor_changed {
                    " (anchor changed)"
                } else {
                    ""
                };
                match thread.start_line {
                    Some(start) => format!("{}:{start}-{n}{old}{changed}", thread.path),
                    None => format!("{}:{n}{old}{changed}", thread.path),
                }
            }
            (None, Some(n)) => format!("{} (outdated: was line {n}{old})", thread.path),
            (None, None) => format!("{} (outdated)", thread.path),
        };
        let commit = match &thread.commit {
            Some(oid) if thread.subject != Subject::Commit => {
                format!(" in commit {}", &oid[..oid.len().min(7)])
            }
            _ => String::new(),
        };
        let resolved = match (thread.resolved, thread.deleted_on_github) {
            (_, true) => ", deleted on GitHub",
            (true, false) => ", resolved",
            (false, false) => "",
        };
        out += &format!(
            "\n## {place}{commit}\n\nThread id: {}{resolved}\n",
            thread.id
        );
        if !quote.text.is_empty() {
            out += "\n````\n";
            for line in &quote.before {
                out += &format!("  {line}\n");
            }
            for line in &quote.text {
                out += &format!("> {line}\n");
            }
            for line in &quote.after {
                out += &format!("  {line}\n");
            }
            out += "````\n";
        }
        for comment in &thread.comments {
            let bucket = if comment.draft {
                "draft, "
            } else if comment.local_only {
                "local-only, "
            } else if comment.pending {
                "pending, "
            } else if comment.submitted {
                "submitted, "
            } else {
                ""
            };
            let unfinished = if comment.unfinished {
                "unfinished, "
            } else {
                ""
            };
            let time = comment.created_at.format("%Y-%m-%d %H:%M");
            out += &format!(
                "\n**{}** ({bucket}{unfinished}{time}, id {})\n\n{}\n",
                comment.agent.as_ref().unwrap_or(&comment.author),
                comment.id,
                comment.body.trim_end()
            );
        }
    }
    out
}
