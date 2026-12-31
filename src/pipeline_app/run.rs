//! What a pipeline app's line runs, and how. A pipeline app runs only the app's own command, with
//! one word in place of its `{query}`, as the app's user chose that command, and live pipelines: a
//! command, or a source piped through filters, that delta tui has checked only read
//! ([`crate::command_models::check_pipeline`]); never any other. The word is the user's, not the
//! app's: in a command delta tui has a model of, it may be an option that runs commands, so that
//! command is checked too.

use super::line::{self, Parsed, Token};
use crate::command_models::{CheckedPipeline, CommandModel, CommandModels, Unchecked, Unpiped};

/// What an app's source contains where a word of the line goes.
pub(crate) const QUERY: &str = "{query}";

/// How a command is run.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Exec {
    /// A program and its arguments, run without a shell.
    Argv(Vec<String>),
    /// Programs and their arguments, each piped to the next, run without a shell.
    Pipeline(Vec<Vec<String>>),
    /// An app's source run by `sh -c`, with `args` as its positional parameters.
    Script { script: String, args: Vec<String> },
    /// Nothing: an app's command whose query is empty has nothing to search for, and lists
    /// nothing.
    Nothing,
}

/// A command a pipeline app's line runs.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Job {
    /// The command as the line has it: the list is the line's output while the line has it.
    pub(crate) text: String,
    pub(crate) exec: Exec,
    /// What delta tui knows of what it prints.
    pub(crate) model: Option<CommandModel>,
}

/// Why a pipeline app won't run a line.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Refusal {
    /// What is wrong with the line: a `|` with nothing on one side, or, as [`line::parse`] says,
    /// the filter not last.
    Line(String),
    /// The line is unfinished, as a shell would ask for more of it: a quote or substitution not
    /// closed, or a command ending with a `|` or a `\`. A pipeline app takes it as still being
    /// typed, and says why only on enter.
    Unfinished(String),
    /// Its command pipes to a command delta tui has no command model of.
    Pipeline,
    /// Its command starts with a program delta tui has no command model of; the programs that
    /// can be first, as a sentence lists them.
    Source(String),
    /// Its command starts with `program`, which reads what is piped to it.
    ReadsPipe(String),
    /// A command after a pipe, `program`, ignores what is piped to it: it never reads it, or it
    /// reads files here.
    IgnoresPipe { program: String, reads_files: bool },
    /// Its command uses the shell's syntax: the first token of it, as written (`*`, `$`, `>`).
    Shell(String),
    /// Its command fails the check.
    Unchecked(Unchecked),
}

impl Refusal {
    /// What a pipeline app says of a line it won't run, in the list and on enter alike: what is
    /// wrong, without the command, which the line shows; and, where the user's shell would
    /// run the line, to run it there.
    pub(crate) fn message(&self) -> String {
        let (why, in_shell) = match self {
            Refusal::Unchecked(why) => return why.message(),
            Refusal::Line(why) | Refusal::Unfinished(why) => (why.clone(), false),
            Refusal::Pipeline => (
                "piping to an arbitrary command is not supported".to_owned(),
                true,
            ),
            Refusal::Shell(token) => (format!("it uses the shell's {token}"), true),
            Refusal::Source(firsts) => (
                format!("the only recognized executables are {firsts}"),
                true,
            ),
            Refusal::ReadsPipe(program) => (
                format!("{program} reads what is piped to it, so it can't come first"),
                false,
            ),
            Refusal::IgnoresPipe {
                program,
                reads_files: false,
            } => (format!("{program} ignores what is piped to it"), false),
            Refusal::IgnoresPipe {
                program,
                reads_files: true,
            } => (
                format!("{program} reads files here, so it ignores what is piped to it"),
                false,
            ),
        };
        crate::command_models::wont_run(&why, in_shell)
    }
}

/// The job `parsed`'s command is, if a pipeline app may run it, where `source` is the app's source
/// and `models` the command models written as data: none if the line has no command; or why
/// it may not. The app's own command runs with an empty query only if `runs_empty`.
pub(crate) fn live(
    parsed: &Parsed,
    source: &str,
    runs_empty: bool,
    models: &CommandModels,
) -> Result<Option<Job>, Refusal> {
    if parsed.command.is_empty() {
        return Ok(None);
    }
    if let Some(why) = &parsed.unfinished {
        return Err(Refusal::Unfinished(why.clone()));
    }
    if let Some(job) = app_job(parsed, source, runs_empty, models) {
        return job.map(Some);
    }
    let stages = stages(&parsed.tokens)?;
    let checked = crate::command_models::check_pipeline(&stages, models)
        .map_err(|why| refusal(why, models))?;
    Ok(Some(job_of(parsed.command.clone(), checked)))
}

/// The job running `checked`, which a line has as `text`.
fn job_of(text: String, checked: CheckedPipeline) -> Job {
    let mut stages = checked.stages;
    let exec = match stages.len() {
        1 => Exec::Argv(stages.remove(0)),
        _ => Exec::Pipeline(stages),
    };
    Job {
        text,
        exec,
        model: Some(checked.model),
    }
}

/// What a pipeline app says of a pipeline that won't run, as `why` says, where `models` are the
/// command models written as data.
fn refusal(why: Unpiped, models: &CommandModels) -> Refusal {
    match why {
        Unpiped::Unknown => Refusal::Source(crate::command_models::firsts(models)),
        Unpiped::ReadsPipe(program) => Refusal::ReadsPipe(program),
        Unpiped::NoModel => Refusal::Pipeline,
        Unpiped::IgnoresPipe {
            program,
            reads_files,
        } => Refusal::IgnoresPipe {
            program,
            reads_files,
        },
        Unpiped::Stage(why) => Refusal::Unchecked(why),
    }
}

/// The words of each command of a pipeline made of `tokens`, if each is only words that the
/// shell gives as they are; else why it won't run.
fn stages(tokens: &[Token]) -> Result<Vec<Vec<String>>, Refusal> {
    if let Some(refusal) = shell_syntax(tokens) {
        return Err(refusal);
    }
    tokens
        .split(|token| matches!(token, Token::Pipe(_)))
        .map(|stage| {
            let words: Vec<String> = stage
                .iter()
                .filter_map(|token| match token {
                    Token::Word(word) => Some(word.value.clone()),
                    _ => None,
                })
                .collect();
            match words.is_empty() {
                true => Err(Refusal::Line(line::PIPE_BETWEEN.to_owned())),
                false => Ok(words),
            }
        })
        .collect()
}

/// Why a command of `tokens` won't run, if any of them is not a word that the shell gives as it
/// is, or a pipe: the shell's syntax, as the first token of it is written.
fn shell_syntax<'a>(tokens: impl IntoIterator<Item = &'a Token>) -> Option<Refusal> {
    tokens
        .into_iter()
        .find_map(|token| match token {
            Token::Word(word) => word.expands.map(String::from),
            Token::Pipe(_) => None,
            Token::Operator { text, .. } if text.starts_with('#') => Some("#".to_owned()),
            Token::Operator { text, .. } if text == "\n" => Some("newline".to_owned()),
            Token::Operator { text, .. } => Some(text.clone()),
        })
        .map(Refusal::Shell)
}

/// Whether `token`, of `source`, is its `{query}`.
fn is_query(token: &Token, source: &[char]) -> bool {
    matches!(token, Token::Word(word) if source[word.span.clone()].iter().copied().eq(QUERY.chars()))
}

/// The job of the app's command `source` if `parsed`'s command is it, with one word in place of
/// its `{query}`: one that lists nothing if that word is empty or missing, as then there is
/// nothing to search for, unless it `runs_empty`; or why it may not run, if the command the word is in has a model and
/// fails the check with it. None if `parsed`'s command is something else.
fn app_job(
    parsed: &Parsed,
    source: &str,
    runs_empty: bool,
    models: &CommandModels,
) -> Option<Result<Job, Refusal>> {
    let template = line::lex(source).ok()?;
    let source_chars: Vec<char> = source.chars().collect();
    let command = &parsed.tokens;
    let same =
        |a: &[Token], b: &[Token]| a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.same_as(b));
    let query = match template
        .iter()
        .position(|token| is_query(token, &source_chars))
    {
        None if same(&template, command) => None,
        None => return None,
        Some(at) => {
            let (before, after) = (&template[..at], &template[at + 1..]);
            let given = match command.len() {
                // The word is missing.
                n if n + 1 == template.len() => None,
                n if n == template.len() => match &command[at] {
                    Token::Word(word) if word.expands.is_none() => Some(word.value.clone()),
                    _ => return None,
                },
                _ => return None,
            };
            let rest = at + usize::from(given.is_some());
            if !same(before, &command[..at]) || !same(after, &command[rest..]) {
                return None;
            }
            match given {
                Some(query) if !query.is_empty() => Some((at, query)),
                _ if runs_empty => Some((at, String::new())),
                _ => {
                    return Some(Ok(Job {
                        text: parsed.command.clone(),
                        exec: Exec::Nothing,
                        model: None,
                    }));
                }
            }
        }
    };
    let query_word = query.as_ref().map(|(_, query)| query.clone());
    let filled = |token: &Token| match token {
        _ if is_query(token, &source_chars) => query_word.clone(),
        Token::Word(word) if word.expands.is_none() => Some(word.value.clone()),
        _ => None,
    };
    // A source that is a pipeline of words alone: with a query, each of its commands delta tui
    // has a model of is checked with the query in place; and it runs without a shell if the
    // whole pipeline passes the check.
    let stages: Option<Vec<Vec<String>>> = template
        .split(|token| matches!(token, Token::Pipe(_)))
        .map(|stage| {
            stage
                .iter()
                .map(filled)
                .collect::<Option<Vec<String>>>()
                .filter(|words| !words.is_empty())
        })
        .collect();
    if let Some(stages) = stages.filter(|stages| stages.len() > 1) {
        if query.is_some()
            && let Some(why) = stages
                .iter()
                .find_map(|stage| crate::command_models::check_alone(stage, models).err())
        {
            return Some(Err(Refusal::Unchecked(why)));
        }
        if let Ok(checked) = crate::command_models::check_pipeline(&stages, models) {
            return Some(Ok(job_of(parsed.command.clone(), checked)));
        }
        return Some(Ok(Job {
            text: parsed.command.clone(),
            exec: Exec::Script {
                script: source.replacen(QUERY, "\"$1\"", 1),
                args: query_word.into_iter().collect(),
            },
            model: None,
        }));
    }
    let checked = match &query {
        Some((at, query)) => match checked_query(&template, &source_chars, *at, query, models) {
            Ok(checked) => checked,
            Err(why) => return Some(Err(why)),
        },
        None => None,
    };
    // A source that is only words runs without a shell; any other is the user's script, given
    // the query as its first parameter, so that the shell never reads what is typed.
    let words: Option<Vec<String>> = template.iter().map(filled).collect();
    let (exec, model) = match (words, checked) {
        // What is checked is what runs: rg's config is given in the argv the check made.
        (Some(_), Some((argv, model))) => (Exec::Argv(argv), Some(model)),
        (Some(argv), None) => {
            let argv = crate::command_models::numbered(&argv);
            let model = crate::command_models::model(&argv).and_then(Result::ok);
            (Exec::Argv(argv), model)
        }
        (None, _) => (
            Exec::Script {
                script: source.replacen(QUERY, "\"$1\"", 1),
                args: query_word.into_iter().collect(),
            },
            None,
        ),
    };
    Some(Ok(Job {
        text: parsed.command.clone(),
        exec,
        model,
    }))
}

/// The check of the command of `template`, an app's source, that its `{query}`, the token at
/// `at`, is in, with `query` in its place, if delta tui has a model of that command's program;
/// or why it may not run: it fails the check, or uses the shell's syntax, which delta tui
/// doesn't check.
fn checked_query(
    template: &[Token],
    source: &[char],
    at: usize,
    query: &str,
    models: &CommandModels,
) -> Result<Option<(Vec<String>, CommandModel)>, Refusal> {
    let ends = |token: &Token| !matches!(token, Token::Word(_));
    let start = template[..at].iter().rposition(ends).map_or(0, |i| i + 1);
    let end = template[at..]
        .iter()
        .position(ends)
        .map_or(template.len(), |i| at + i);
    let command = &template[start..end];
    let words: Option<Vec<String>> = command
        .iter()
        .map(|token| match token {
            _ if is_query(token, source) => Some(query.to_owned()),
            Token::Word(word) if word.expands.is_none() => Some(word.value.clone()),
            _ => None,
        })
        .collect();
    let Some(argv) = words else {
        let modelled = matches!(
            command.first(),
            Some(Token::Word(word))
                if word.expands.is_none() && crate::command_models::program(&word.value).is_some()
        );
        return match modelled {
            true => Err(
                shell_syntax(command.iter().filter(|token| !is_query(token, source)))
                    .expect("a word that expands"),
            ),
            false => Ok(None),
        };
    };
    crate::command_models::check_alone(&argv, models).map_err(Refusal::Unchecked)
}

/// What is wrong with `source` as an app's source, if anything: a comment, which the line's
/// filter would be part of; a `{query}` that is not a word of its own, or more than one.
pub(crate) fn source_error(source: &str) -> Option<String> {
    let comment = line::lex(source).is_ok_and(|tokens| {
        tokens
            .iter()
            .any(|token| matches!(token, Token::Operator { text, .. } if text.starts_with('#')))
    });
    if comment {
        return Some("its source can't end in a comment: remove it".to_owned());
    }
    let count = source.matches(QUERY).count();
    if count == 0 {
        return None;
    }
    let source_chars: Vec<char> = source.chars().collect();
    let words = line::lex(source).map_or(0, |tokens| {
        tokens
            .iter()
            .filter(|token| is_query(token, &source_chars))
            .count()
    });
    (count > 1 || words != 1).then(|| {
        "{query} must be in its source once, as a word of its own: put spaces around it".to_owned()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn live_job(line: &str, source: &str) -> Result<Option<Job>, Refusal> {
        live(&line::parse(line).unwrap(), source, false, &shipped())
    }

    /// The command models delta tui ships.
    fn shipped() -> CommandModels {
        let general: crate::config::GeneralConfig = figment::Figment::from(
            <figment::providers::Toml as figment::providers::Format>::string(
                crate::config::DEFAULT_CONFIG,
            ),
        )
        .extract_inner("general")
        .unwrap();
        CommandModels::of(&general.command_models).0
    }

    #[test]
    fn an_apps_command_with_one_word_for_its_query_runs_live_without_a_shell() {
        let job = live_job(
            "printf '%s\\n' 'a b' | delta filter x",
            "printf '%s\\n' {query}",
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            job.exec,
            Exec::Argv(vec!["printf".into(), "%s\\n".into(), "a b".into()])
        );
    }

    #[test]
    fn an_apps_script_is_given_its_query_as_a_parameter() {
        let job = live_job("ls zz-$x* | head | delta filter x", "ls zz-$x* | head")
            .unwrap()
            .unwrap();
        assert_eq!(
            job.exec,
            Exec::Script {
                script: "ls zz-$x* | head".into(),
                args: vec![]
            }
        );
        let job = live_job(
            "gh issue list --search 'a b' | head",
            "gh issue list --search {query} | head",
        )
        .unwrap()
        .unwrap();
        assert_eq!(
            job.exec,
            Exec::Script {
                script: "gh issue list --search \"$1\" | head".into(),
                args: vec!["a b".into()]
            }
        );
    }

    /// The word in place of `{query}` is the user's, not the app's: where it is an option of a
    /// program delta tui has a model of, it must pass the check as any other line does.
    #[test]
    fn an_apps_command_with_a_query_that_runs_commands_never_runs_live() {
        for (line, source) in [
            ("rg --pre=sh", "rg {query}"),
            ("rg --pre=sh zz-a.txt", "rg {query} zz-a.txt"),
            ("rg --pre=sh | head", "rg {query} | head"),
            (
                "git grep -n --open-files-in-pager=sh",
                "git grep -n {query}",
            ),
        ] {
            assert!(live_job(line, source).is_err(), "{line}");
        }
    }

    #[test]
    fn an_apps_command_of_a_modelled_program_with_a_query_that_only_reads_runs_live() {
        let job = live_job("git grep -n zz", "git grep -n {query}")
            .unwrap()
            .unwrap();
        assert_eq!(
            job.exec,
            Exec::Argv(vec!["git".into(), "grep".into(), "-n".into(), "zz".into()])
        );
        assert!(job.model.is_some());
        // A pipeline of programs delta tui has models of runs without a shell, read by its
        // models.
        let job = live_job("git grep -n zz | head", "git grep -n {query} | head")
            .unwrap()
            .unwrap();
        assert_eq!(
            job.exec,
            Exec::Pipeline(vec![
                ["git", "grep", "-n", "zz"].map(String::from).to_vec(),
                vec!["head".to_owned()],
            ])
        );
        assert_eq!(
            job.model.map(|model| model.output),
            Some(crate::command_models::Output::Matches)
        );
    }

    /// A git grep without `-n` runs with it, whether it is the app's source or any other line
    /// passing the check; the job's text is the line as typed.
    #[test]
    fn a_git_grep_without_line_numbers_runs_with_them() {
        let numbered = Exec::Argv(["git", "grep", "-n", "zz"].map(String::from).to_vec());
        for source in ["git grep {query}", "git grep zz", "rg {query}"] {
            let job = live_job("git grep zz", source).unwrap().unwrap();
            assert_eq!(job.exec, numbered, "{source}");
            assert_eq!(job.text, "git grep zz", "{source}");
            assert_eq!(job.model.unwrap().pattern, Some(3), "{source}");
        }
    }

    #[test]
    fn an_apps_command_with_its_query_empty_lists_nothing() {
        for line in ["gh issue list --search ''", "gh issue list --search"] {
            let job = live_job(line, "gh issue list --search {query}")
                .unwrap()
                .unwrap();
            assert_eq!(job.exec, Exec::Nothing, "{line}");
        }
    }

    #[test]
    fn a_line_without_a_command_has_nothing_to_run() {
        assert_eq!(live_job("", "x"), Ok(None));
        assert_eq!(live_job("delta filter ab", "x"), Ok(None));
    }

    #[test]
    fn any_other_command_runs_live_only_if_it_passes_the_check() {
        assert!(live_job("printf x a b", "printf x {query}").is_err());
        assert!(live_job("ls | xargs rm", "x").is_err());
        assert!(live_job("ls | head", "x").unwrap().is_some());
        assert!(live_job("ls src", "x").unwrap().is_some());
    }

    /// A line using the shell's syntax won't run, and what is said of it is the first token of
    /// that syntax, as written, in whichever stage of a pipeline it is.
    #[test]
    fn a_line_using_the_shells_syntax_says_the_first_token_of_it() {
        for (line, token) in [
            ("ls ~/x", "~"),
            ("ls `pwd`", "`"),
            ("ls \"$x\" *.rs", "$"),
            ("ls && ls", "&&"),
            ("ls 2>&1", ">&"),
            ("ls # all", "#"),
            ("ls *.rs | head", "*"),
        ] {
            assert_eq!(
                live_job(line, "x"),
                Err(Refusal::Shell(token.to_owned())),
                "{line}"
            );
        }
        assert_eq!(
            live_job("ls | head > x", "x"),
            Err(Refusal::Shell(">".to_owned()))
        );
        assert_eq!(
            live_job("rg foo *.rs", "rg {query} *.rs").map(|_| ()),
            Err(Refusal::Shell("*".to_owned()))
        );
    }

    #[test]
    fn a_sources_query_is_a_word_of_its_own_once() {
        assert_eq!(source_error("rg -e {query}"), None);
        assert_eq!(source_error("rg"), None);
        assert!(source_error("rg --regexp={query}").is_some());
        assert!(source_error("rg '{query}'").is_some());
        assert!(source_error("rg {query} {query}").is_some());
        assert!(source_error("ls # all").is_some());
        assert_eq!(source_error("ls '#'"), None);
    }
}
