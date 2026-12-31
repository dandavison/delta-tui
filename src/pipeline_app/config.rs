//! An app, a configured live pipeline, as config defines it: a section `[delta "app.<name>"]` in git
//! config, or a table of parts under `general.apps` in delta tui's default config, where the
//! built-in apps are. The parts are described there.

use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

use crossterm::event::{KeyCode, KeyModifiers};

use super::run::QUERY;

/// A key, as bindings write one: a key with modifiers.
pub(crate) type KeyCombo = Vec<(KeyModifiers, KeyCode)>;

/// delta tui's own operations that an app's key can do.
const OPS: [&str; 1] = ["replace"];

/// The parts of an app that are not keys.
pub(crate) const PARTS: [&str; 6] = [
    "pipeline",
    "items",
    "query",
    "empty-query",
    "debounce",
    "preview",
];

/// The placeholder for what was chosen in the app before this one, where one is chosen in after
/// another.
pub(crate) const CHOSEN: &str = "chosen";

#[derive(Clone, Debug)]
pub(crate) struct PipelineAppConfig {
    pub(crate) name: String,
    /// What was chosen in the app before this one, if there was one.
    pub(crate) chosen: Option<String>,
    pub(crate) pipeline: String,
    pub(crate) items: Items,
    /// The word the pipeline app's line starts with in place of the pipeline's `{query}`, selected,
    /// so that what is typed first replaces it.
    pub(crate) query: String,
    /// Whether the pipeline runs while its `{query}` is empty.
    pub(crate) runs_empty: bool,
    pub(crate) debounce: Duration,
    pub(crate) preview: Option<Preview>,
    /// What each key does with the selected item.
    pub(crate) keys: Vec<(KeyCombo, Action)>,
}

/// How the source's output lines are read.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Items {
    /// Each line is a row, read by what the command prints: a path, a search result, or text
    /// (see [`super::list::Kind`]).
    Rows,
    /// Each line is a JSON object with `display`, and maybe `match`, `id` and other fields.
    Json,
}

#[derive(Clone, Debug)]
pub(crate) enum Preview {
    /// The file view of the file at `path`, at `line` if given.
    File { path: String, line: Option<String> },
    /// What a command prints, rendered as markdown.
    Markdown(String),
    /// What a command prints, shown as it is.
    Rows(String),
}

#[derive(Clone, Debug)]
pub(crate) struct Action {
    /// The key, as config writes it.
    pub(crate) key: String,
    pub(crate) target: Target,
    pub(crate) argument: Argument,
}

/// Each target, as an app's key writes it.
const TARGETS: [(&str, Target); 7] = [
    ("open", Target::Open),
    ("edit", Target::Edit),
    ("alt-edit", Target::AltEdit),
    ("run", Target::Run),
    ("review", Target::Review),
    ("choose", Target::Choose),
    ("op", Target::Op),
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Target {
    /// The file view, at a path and maybe a line.
    Open,
    /// The editor, at a path and maybe a line.
    Edit,
    /// The alt editor, at a path and maybe a line.
    AltEdit,
    /// A shell command.
    Run,
    /// A GitHub PR's review, by its number or URL, checking it out first.
    Review,
    /// Quitting with a value, for delta tui to print, in an app opened alone.
    Choose,
    /// One of delta tui's own operations: `replace`, which replaces every match of an rg
    /// command.
    Op,
}

#[derive(Clone, Debug)]
pub(crate) enum Argument {
    /// Filled in with the item's fields.
    Template(String),
    /// What a shell command, filled in with the item's fields, prints.
    Command(String),
}

impl Target {
    /// The target as an app's key writes it.
    pub(crate) fn name(self) -> &'static str {
        TARGETS
            .iter()
            .find(|(_, target)| *target == self)
            .map(|(name, _)| *name)
            .expect("every target is in TARGETS")
    }
}

impl PipelineAppConfig {
    /// The app `name`, from its `parts`, or what is wrong with them, in the user's terms.
    pub(crate) fn parse(name: &str, parts: &BTreeMap<String, String>) -> Result<Self, String> {
        let part = |part: &str| parts.get(part).map(|value| value.trim());
        let pipeline = part("pipeline")
            .ok_or_else(|| format!("app {name} has no pipeline: add `pipeline = <command>` to it"))?
            .to_owned();
        let items = one_of(
            name,
            parts,
            "items",
            &[("rows", Items::Rows), ("json", Items::Json)],
        )?;
        if let Some(error) = super::run::source_error(&pipeline) {
            return Err(format!("app {name}: {error}"));
        }
        crate::template::placeholders_outside_quotes(&pipeline, |field| field == CHOSEN)
            .map_err(|field| quoted(name, "pipeline", &field))?;
        let query = part("query").unwrap_or_default().to_owned();
        if !query.is_empty() && !pipeline.contains(QUERY) {
            return Err(format!(
                "app {name}: query is '{query}', but its source has no {{query}} to fill in: add one, or remove the query"
            ));
        }
        let runs_empty = one_of(
            name,
            parts,
            "empty-query",
            &[("nothing", false), ("run", true)],
        )?;
        let debounce = match part("debounce") {
            None => Duration::ZERO,
            Some(value) => parse_duration(value).ok_or_else(|| {
                format!("app {name}: debounce is '{value}', which is not a time such as 300ms")
            })?,
        };
        let preview = part("preview")
            .map(|value| parse_preview(value).ok_or_else(|| {
                format!(
                    "app {name}: preview is '{value}', which is not file <path>, markdown <command> or rows <command>"
                )
            }))
            .transpose()?;
        if let Some(Preview::Markdown(command) | Preview::Rows(command)) = &preview {
            crate::template::placeholders_outside_quotes(command, |_| true)
                .map_err(|field| quoted(name, "preview", &field))?;
        }

        let mut keys = vec![];
        for (key, value) in parts
            .iter()
            .filter(|(part, _)| !PARTS.contains(&part.as_str()))
        {
            let combo = match crate::key_parser::parse_config_keys(key) {
                Ok(("", combo)) if combo.len() == 1 => combo,
                _ => {
                    return Err(format!(
                        "app {name}: '{key}' is not a part of an app or a key"
                    ));
                }
            };
            if combo[0] == (KeyModifiers::NONE, KeyCode::Left)
                || combo[0] == (KeyModifiers::NONE, KeyCode::Right)
            {
                return Err(format!(
                    "app {name}: {key} moves the text cursor in a pipeline app: put what it does on another key, such as enter"
                ));
            }
            let action = parse_action(key, value.trim()).ok_or_else(|| {
                format!(
                    "app {name}: {key} is '{value}', which is not open, edit, alt-edit, review, run or choose and what to open, edit, review, run or choose, or op replace"
                )
            })?;
            let (Argument::Template(command) | Argument::Command(command)) = &action.argument;
            crate::template::placeholders_outside_quotes(command, |_| true)
                .map_err(|field| quoted(name, key, &field))?;
            keys.push((combo, action));
        }
        Ok(Self {
            name: name.to_owned(),
            chosen: None,
            pipeline,
            items,
            query,
            runs_empty,
            debounce,
            preview,
            keys,
        })
    }

    /// The app, listing for what was `chosen` in the app before it, or what is wrong: that it
    /// needs that, and there was none.
    pub(crate) fn given_chosen(mut self, chosen: Option<&str>) -> Result<Self, String> {
        if crate::template::uses(&self.pipeline, CHOSEN) {
            let chosen = chosen.ok_or_else(|| {
                format!(
                    "{} lists for what is chosen in another pipeline app: open it after one, as \
                     in choose-session = <other app> | {}",
                    self.name, self.name
                )
            })?;
            self.pipeline = crate::template::fill_known(
                &self.pipeline,
                &[(CHOSEN, super::line::quote(chosen).into_owned())],
            );
            if let Some(error) = super::run::source_error(&self.pipeline) {
                return Err(format!("app {}: {error}", self.name));
            }
        }
        self.chosen = chosen.map(str::to_owned);
        Ok(self)
    }

    /// What `key` does, if anything.
    pub(crate) fn action(&self, key: &KeyCombo) -> Option<&Action> {
        self.keys
            .iter()
            .find(|(combo, _)| combo == key)
            .map(|(_, action)| action)
    }
}

/// What to say when the part `part` of the app `name` has `{field}` inside quotes.
fn quoted(name: &str, part: &str, field: &str) -> String {
    format!("app {name}: {part} has {{{field}}} inside quotes: put it outside them")
}

/// The part `key` of the app `name`, from its `parts`, as one of `choices`, the first if it is
/// not given; or what is wrong.
fn one_of<T: Copy>(
    name: &str,
    parts: &BTreeMap<String, String>,
    key: &str,
    choices: &[(&str, T)],
) -> Result<T, String> {
    let Some(value) = parts.get(key).map(|value| value.trim()) else {
        return Ok(choices[0].1);
    };
    if let Some((_, choice)) = choices.iter().find(|(written, _)| *written == value) {
        return Ok(*choice);
    }
    let words: Vec<&str> = choices.iter().map(|(written, _)| *written).collect();
    let (last, rest) = words.split_last().expect("there are choices");
    Err(format!(
        "app {name}: {key} is '{value}', which is not {} or {last}",
        rest.join(", ")
    ))
}

/// Every app config defines, and what is wrong with those that are wrong, listed as other
/// errors in config are.
pub(crate) fn apps(
    config: &BTreeMap<String, BTreeMap<String, String>>,
) -> (BTreeMap<String, PipelineAppConfig>, Vec<String>) {
    let mut apps = BTreeMap::new();
    let mut errors = vec![];
    for (name, parts) in config {
        match PipelineAppConfig::parse(name, parts) {
            Ok(app) => {
                apps.insert(name.clone(), app);
            }
            Err(error) => errors.push(format!("- {error}")),
        }
    }
    (apps, errors)
}

fn parse_duration(value: &str) -> Option<Duration> {
    if let Some(ms) = value.strip_suffix("ms") {
        return ms.trim().parse().ok().map(Duration::from_millis);
    }
    if let Some(s) = value.strip_suffix('s') {
        return s.trim().parse::<f64>().ok().map(Duration::from_secs_f64);
    }
    None
}

fn parse_preview(value: &str) -> Option<Preview> {
    let (kind, rest) = value.split_once(char::is_whitespace)?;
    let rest = rest.trim().to_owned();
    match kind {
        "file" => {
            let words = shell_words::split(&rest).ok()?;
            match &words[..] {
                [path] => Some(Preview::File {
                    path: path.clone(),
                    line: None,
                }),
                [path, line] => Some(Preview::File {
                    path: path.clone(),
                    line: Some(line.clone()),
                }),
                _ => None,
            }
        }
        "markdown" => Some(Preview::Markdown(rest)),
        "rows" => Some(Preview::Rows(rest)),
        _ => None,
    }
}

fn parse_action(key: &str, value: &str) -> Option<Action> {
    let (target, rest) = value.split_once(char::is_whitespace)?;
    let (_, target) = *TARGETS.iter().find(|(name, _)| *name == target)?;
    let rest = rest.trim();
    if target == Target::Op && !OPS.contains(&rest) {
        return None;
    }
    let argument = match command_of(rest) {
        Some(command) => Argument::Command(command.to_owned()),
        None => Argument::Template(rest.to_owned()),
    };
    Some(Action {
        key: key.to_owned(),
        target,
        argument,
    })
}

/// The sources of the built-in apps that leave theirs to delta tui, by app, chosen by what is
/// `installed`: files lists with fd, else with find, or on Windows, which has no find of that
/// kind, with git ls-files; search searches with rg, else with git grep.
pub(crate) fn chosen_pipelines(installed: impl Fn(&str) -> bool) -> BTreeMap<String, String> {
    let files = if installed("fd") {
        "fd --type file --hidden --exclude .git"
    } else if cfg!(windows) {
        "git ls-files --cached --others --exclude-standard"
    } else {
        "find . -type f -not -path './.git/*'"
    };
    let search = if installed("rg") {
        "rg {query}"
    } else {
        "git grep -n --untracked {query}"
    };
    BTreeMap::from([
        ("files".to_owned(), files.to_owned()),
        ("search".to_owned(), search.to_owned()),
    ])
}

/// Whether `program` is on `PATH`.
pub(crate) fn installed(program: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    let names = if cfg!(windows) {
        vec![format!("{program}.exe")]
    } else {
        vec![program.to_owned()]
    };
    std::env::split_paths(&path).any(|dir| names.iter().any(|name| dir.join(name).is_file()))
}

/// The provider `source` names, if it is written `provider <name>`: a list delta tui gives.
pub(crate) fn provider_of(source: &str) -> Option<&str> {
    source.strip_prefix("provider ").map(str::trim)
}

/// The command in `value` if it is written `$(<command>)`.
pub(crate) fn command_of(value: &str) -> Option<&str> {
    let command = value.strip_prefix("$(")?.strip_suffix(')')?;
    Some(command.trim())
}

/// What to say when `doing` (as `open file`) can't be done because the row it is for lacks the
/// field `name`. A row of text has only its text: its output is not one delta tui recognizes.
pub(crate) fn missing_field(doing: &str, name: &str, fields: &HashMap<String, String>) -> String {
    match fields.keys().all(|field| field == "text") {
        true => format!("Cannot {doing}: this row's output format is not recognized"),
        false => format!("Cannot {doing}: this row has no {name}"),
    }
}

/// `template` with each `{name}` in it filled in with the field of that name, quoted for the
/// shell if `quote`, or the name of a field it uses that `fields` lacks.
pub(crate) fn fill(
    template: &str,
    fields: &HashMap<String, String>,
    quote: bool,
) -> Result<String, String> {
    crate::template::fill(template, |name| {
        let value = fields.get(name)?;
        Some(match quote {
            true => shell_words::quote(value).into_owned(),
            false => value.clone(),
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_lists_with_fd_if_it_is_installed() {
        let sources = chosen_pipelines(|program| program == "fd");
        assert_eq!(sources["files"], "fd --type file --hidden --exclude .git");
    }

    #[cfg(unix)]
    #[test]
    fn files_lists_with_find_without_fd() {
        let sources = chosen_pipelines(|_| false);
        assert_eq!(sources["files"], "find . -type f -not -path './.git/*'");
    }

    #[cfg(windows)]
    #[test]
    fn files_lists_with_git_ls_files_on_windows_without_fd() {
        let sources = chosen_pipelines(|_| false);
        assert_eq!(
            sources["files"],
            "git ls-files --cached --others --exclude-standard"
        );
    }

    #[test]
    fn search_searches_with_rg_if_it_is_installed_else_git_grep() {
        assert_eq!(
            chosen_pipelines(|program| program == "rg")["search"],
            "rg {query}"
        );
        assert_eq!(
            chosen_pipelines(|_| false)["search"],
            "git grep -n --untracked {query}"
        );
    }

    #[test]
    fn a_program_is_installed_if_it_is_on_path() {
        assert!(installed("git"));
        assert!(!installed("no-such-program-for-delta-tui"));
    }

    fn parts(parts: &[(&str, &str)]) -> BTreeMap<String, String> {
        parts
            .iter()
            .map(|(part, value)| ((*part).to_owned(), (*value).to_owned()))
            .collect()
    }

    #[test]
    fn an_app_is_read_from_its_parts() {
        let app = PipelineAppConfig::parse(
            "notion",
            &parts(&[
                ("pipeline", "notion-search --json {query}"),
                ("items", "json"),
                ("debounce", "300ms"),
                ("preview", "markdown notion-fetch {id}"),
                ("enter", "open $(notion-pull {id})"),
                ("ctrl+o", "run open {url}"),
            ]),
        )
        .unwrap();
        assert_eq!(app.items, Items::Json);
        assert_eq!(app.debounce, Duration::from_millis(300));
        assert!(matches!(app.preview, Some(Preview::Markdown(ref c)) if c == "notion-fetch {id}"));
        let enter = app
            .action(&vec![(KeyModifiers::NONE, KeyCode::Enter)])
            .unwrap();
        assert_eq!(enter.target, Target::Open);
        assert!(matches!(enter.argument, Argument::Command(ref c) if c == "notion-pull {id}"));
        let ctrl_o = app
            .action(&vec![(KeyModifiers::CONTROL, KeyCode::Char('o'))])
            .unwrap();
        assert_eq!(ctrl_o.target, Target::Run);
    }

    #[test]
    fn a_query_needs_a_source_with_a_query_to_fill_in() {
        let error =
            PipelineAppConfig::parse("notion", &parts(&[("pipeline", "x"), ("query", ".")]))
                .unwrap_err();
        assert_eq!(
            error,
            "app notion: query is '.', but its source has no {query} to fill in: add one, or remove the query"
        );
    }

    #[test]
    fn a_sources_query_is_a_word_of_its_own() {
        let error = PipelineAppConfig::parse("x", &parts(&[("pipeline", "rg --regexp={query}")]))
            .unwrap_err();
        assert_eq!(
            error,
            "app x: {query} must be in its source once, as a word of its own: put spaces around it"
        );
    }

    #[test]
    fn left_and_right_are_not_an_apps_keys() {
        for key in ["left", "right"] {
            let error = PipelineAppConfig::parse(
                "notion",
                &parts(&[("pipeline", "x"), (key, "open {path}")]),
            )
            .unwrap_err();
            assert_eq!(
                error,
                format!(
                    "app notion: {key} moves the text cursor in a pipeline app: put what it does on another key, such as enter"
                )
            );
        }
    }

    #[test]
    fn a_part_that_is_neither_a_part_nor_a_key_is_refused() {
        let error = PipelineAppConfig::parse("x", &parts(&[("pipeline", "x"), ("pipelin", "y")]))
            .unwrap_err();
        assert_eq!(error, "app x: 'pipelin' is not a part of an app or a key");
    }

    #[test]
    fn fields_fill_their_names_quoted_for_the_shell_in_a_command() {
        let fields: HashMap<String, String> = [("id".to_owned(), "a b".to_owned())].into();
        assert_eq!(fill("pull {id}", &fields, true).unwrap(), "pull 'a b'");
        assert_eq!(fill("{id}.md", &fields, false).unwrap(), "a b.md");
        assert_eq!(fill("pull {url}", &fields, true).unwrap_err(), "url");
        // A word in braces is taken for a field, so awk's `{print}` cannot be written in a
        // preview or an action; braces around anything else are left as they are.
        assert_eq!(
            fill("awk '{print}' {id}", &fields, true).unwrap_err(),
            "print"
        );
        assert_eq!(fill("x {} y { z }", &fields, true).unwrap(), "x {} y { z }");
    }

    /// A field inside quotes in a command could end them, as `x' ; rm -rf ~ ; '` would, so an
    /// app with one is refused.
    #[test]
    fn a_field_inside_quotes_in_a_command_is_refused() {
        for (part, value) in [
            ("preview", "markdown awk '{ print {id} }'"),
            ("preview", "rows echo \"a {id}\""),
            ("enter", "open $(f=\"/tmp/{id}.md\" && echo \"$f\")"),
            ("ctrl+o", "run echo `echo {id}`"),
            ("ctrl+o", "run echo ${id}"),
            ("ctrl+o", "run echo $'{id}'"),
        ] {
            let error = PipelineAppConfig::parse("x", &parts(&[("pipeline", "x"), (part, value)]))
                .unwrap_err();
            assert_eq!(
                error,
                format!("app x: {part} has {{id}} inside quotes: put it outside them"),
                "{value}"
            );
        }
    }

    /// A field outside quotes is quoted when it is filled in, and so is one in a substitution,
    /// which the shell reads as a command of its own, though the substitution is in quotes.
    #[test]
    fn a_field_outside_quotes_in_a_command_is_allowed() {
        for (part, value) in [
            ("preview", "markdown awk '{ print $1 }' {id}"),
            ("enter", "open $(f=\"/tmp/\"{id}\".md\" && echo \"$f\")"),
            ("ctrl+o", "run echo \"$(echo {id})\" '{' {id} \\'"),
            ("preview", "file '{file}' {line}"),
        ] {
            let parsed = PipelineAppConfig::parse("x", &parts(&[("pipeline", "x"), (part, value)]));
            assert!(parsed.is_ok(), "{value}: {:?}", parsed.err());
        }
    }
}
