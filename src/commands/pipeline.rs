//! Live pipelines: a source command piped through filters, each a command delta tui has a model
//! of, checked stage by stage. A filter keeps the rows it is given as they were (sort, head,
//! grep) or changes them (cut, wc), leaving what they are to be decided by the first rows, as an
//! unknown command's are; what the rows are at the end decides what the finder does with them.

use super::data::{Models, Prints};
use super::{Model, Output, Program, Unchecked, grep, parse, rg};

/// Why a pipeline may not run without the user's say.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Unpiped {
    /// Its first command is one delta tui has no model of as a source.
    NotASource,
    /// A command after a pipe is one delta tui has no model of as a filter: it has no model, or
    /// it doesn't read what is piped to it.
    NotAFilter,
    /// A command fails the check.
    Stage(Unchecked),
}

/// A pipeline that runs without the user's say, as each command in it only reads: the argv of
/// each command to run, and what the pipeline prints.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CheckedPipeline {
    pub(crate) stages: Vec<Vec<String>>,
    pub(crate) model: Model,
}

/// `stages`, a pipeline's commands, checked to only read, with `models`, the models written as
/// config; or why they may not run. The first is checked as [`super::check`] checks a command
/// (a command alone is returned as that check returns it); each other must read what is piped to
/// it. A source printing search results is given line numbers where the rows at the end are
/// search results, so that each has a line to go to.
pub(crate) fn check(stages: &[Vec<String>], models: &Models) -> Result<CheckedPipeline, Unpiped> {
    checked(stages, models, &super::rg_config())
}

/// [`check`], with rg's config file's text, if there is one.
fn checked(
    stages: &[Vec<String>],
    models: &Models,
    rg_config: &Option<Result<String, String>>,
) -> Result<CheckedPipeline, Unpiped> {
    let (source, filters) = stages.split_first().expect("a pipeline has a command");
    // git is modelled, but not every one of its subcommands.
    let checked_source = |numbering| {
        source_checked(source, models, rg_config, numbering).map_err(|why| match why {
            Unpiped::NotASource if super::program(&source[0]) == Some("git") => {
                Unpiped::Stage(Unchecked::Subcommand)
            }
            why => why,
        })
    };
    if filters.is_empty() {
        let (argv, model) = checked_source(true)?;
        return Ok(CheckedPipeline {
            stages: vec![argv],
            model,
        });
    }
    let (source_argv, source_model) = checked_source(false)?;
    let mut output = source_model.output;
    let mut base = source_model.base.clone();
    let mut checked = vec![source_argv];
    for filter in filters {
        let (argv, prints) = filter_checked(filter, models, rg_config)?;
        if let Some(prints) = prints {
            output = prints;
            base = None;
        }
        checked.push(argv);
    }
    if output == Output::Matches && source_model.output == Output::Matches {
        let numbered = numbered(source);
        if numbered != *source {
            checked[0] = source_checked(&numbered, models, rg_config, false)?.0;
        }
    }
    Ok(CheckedPipeline {
        stages: checked,
        model: Model {
            base,
            ..Model::new(output)
        },
    })
}

/// `argv` checked as a command alone, with `models`: what runs and what it prints, if it only
/// reads, or `None` if delta tui has no model of it; else why it may not run.
pub(crate) fn check_alone(
    argv: &[String],
    models: &Models,
) -> Result<Option<(Vec<String>, Model)>, Unchecked> {
    match source_checked(argv, models, &super::rg_config(), true) {
        Ok(checked) => Ok(Some(checked)),
        Err(Unpiped::Stage(why)) => Err(why),
        Err(Unpiped::NotASource) => match data_model(argv, models) {
            // A filter alone reads nothing, but its options are checked.
            Some(model) => model.check(argv).map(|model| Some((argv.to_vec(), model))),
            None => Ok(None),
        },
        Err(Unpiped::NotAFilter) => unreachable!("a source is not a filter"),
    }
}

/// The model in `models` of `argv`'s program, if it has one.
fn data_model<'a>(argv: &[String], models: &'a Models) -> Option<&'a super::data::DataModel> {
    models.get(super::program(argv.first()?)?)
}

/// `argv`, the first command of a pipeline, checked: what runs and what it prints, given line
/// numbers if it is a grep that needs them and `numbering`.
fn source_checked(
    argv: &[String],
    models: &Models,
    rg_config: &Option<Result<String, String>>,
    numbering: bool,
) -> Result<(Vec<String>, Model), Unpiped> {
    if super::model(argv).is_some() {
        let argv = match numbering {
            true => super::numbered(argv),
            false => argv.to_vec(),
        };
        let checked = super::checked_as_given(&argv, rg_config.clone()).map_err(Unpiped::Stage)?;
        return Ok((checked.argv, checked.model));
    }
    match data_model(argv, models) {
        Some(model) if model.is_source() => model
            .check(argv)
            .map(|model| (argv.to_vec(), model))
            .map_err(Unpiped::Stage),
        _ => Err(Unpiped::NotASource),
    }
}

/// `argv`, a command after a pipe, checked: what runs, and what it makes the rows, if not what
/// they were.
fn filter_checked(
    argv: &[String],
    models: &Models,
    rg_config: &Option<Result<String, String>>,
) -> Result<(Vec<String>, Option<Output>), Unpiped> {
    if super::model(argv).is_some() {
        let table = match super::program(&argv[0]) {
            Some("rg") => &rg::RG,
            Some("grep") => &grep::GREP,
            _ => return Err(Unpiped::NotAFilter),
        };
        let checked = super::checked_as_given(argv, rg_config.clone()).map_err(Unpiped::Stage)?;
        let prints = filtering(table, &checked.argv).ok_or(Unpiped::NotAFilter)?;
        return Ok((checked.argv, prints));
    }
    match data_model(argv, models) {
        Some(model) if model.is_filter() => {
            model.check(argv).map_err(Unpiped::Stage)?;
            let prints = match model.prints() {
                Prints::Rows => None,
                Prints::Paths => Some(Output::Paths),
                Prints::Matches => Some(Output::Matches),
                Prints::Any => Some(Output::Any),
            };
            Ok((argv.to_vec(), prints))
        }
        _ => Err(Unpiped::NotAFilter),
    }
}

/// rg's options that change the rows it filters, or make it print something else.
const RG_CHANGES_ROWS: [&str; 34] = [
    "-n",
    "-b",
    "-H",
    "-o",
    "-c",
    "-l",
    "-q",
    "-A",
    "-B",
    "-C",
    "--color",
    "--help",
    "--column",
    "-r",
    "--count-matches",
    "--files-without-match",
    "--json",
    "--vimgrep",
    "--heading",
    "-0",
    "-p",
    "--colors",
    "--trim",
    "-M",
    "--max-columns-preview",
    "--stats",
    "--type-list",
    "-V",
    "--null-data",
    "--field-context-separator",
    "--field-match-separator",
    "--context-separator",
    "--include-zero",
    "--hyperlink-format",
];

/// grep's options that change the rows it filters, or make it print something else, with its
/// context options `-0` to `-9`.
const GREP_CHANGES_ROWS: [&str; 19] = [
    "-n", "-b", "-H", "-o", "-c", "-l", "-L", "-q", "-A", "-B", "-C", "--color", "--help", "-V",
    "--label", "-Z", "-z", "-T", "-u",
];

/// What rg or grep, `table`, given `argv`, makes the rows it is piped, if it reads them: `None`
/// if it searches files; `Some(None)` if it keeps them as they were, `Some(Some(Any))` if it
/// changes them.
fn filtering(table: &Program, argv: &[String]) -> Option<Option<Output>> {
    let parsed = parse(table, argv, 1).ok()?;
    let (_, files) = parsed.searching(Output::Matches);
    let searches_files = !files.is_empty()
        || parsed.has("--files")
        || (table.name == "grep"
            && (parsed.has("-r")
                || parsed.has("-R")
                || parsed.value("-d").is_some_and(|action| action == "recurse")));
    if searches_files {
        return None;
    }
    let changes_rows = |name: &str| match table.name {
        "grep" => {
            GREP_CHANGES_ROWS.contains(&name)
                || (name.len() == 2 && name.as_bytes()[1].is_ascii_digit())
        }
        _ => RG_CHANGES_ROWS.contains(&name),
    };
    let changes = parsed
        .given
        .iter()
        .any(|(opt, _)| opt.names().any(changes_rows));
    Some(changes.then_some(Output::Any))
}

/// `argv`, a source printing search results, given line numbers if it has none: grep and git
/// grep as a command alone are ([`super::numbered`]), and rg too, which a finder otherwise has
/// delta run.
fn numbered(argv: &[String]) -> Vec<String> {
    if super::program(&argv[0]) != Some("rg") {
        return super::numbered(argv);
    }
    let Ok(parsed) = parse(&rg::RG, argv, 1) else {
        return argv.to_vec();
    };
    if ["-n", "-N"].iter().any(|option| parsed.has(option)) {
        return argv.to_vec();
    }
    let mut argv = argv.to_vec();
    argv.insert(1, "-n".to_owned());
    argv
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn shipped() -> Models {
        let defaults: crate::config::GeneralConfig = figment::Figment::from(
            <figment::providers::Toml as figment::providers::Format>::string(
                crate::config::DEFAULT_CONFIG,
            ),
        )
        .extract_inner("general")
        .unwrap();
        let (models, errors) = Models::of(&defaults.models);
        assert_eq!(errors, Vec::<String>::new());
        models
    }

    fn stages(line: &str) -> Vec<Vec<String>> {
        line.split(" | ")
            .map(|stage| shell_words::split(stage).unwrap())
            .collect()
    }

    fn checked(line: &str) -> Result<CheckedPipeline, Unpiped> {
        super::checked(&stages(line), &shipped(), &None)
    }

    fn output(line: &str) -> Output {
        checked(line)
            .unwrap_or_else(|why| panic!("{line}: {why:?}"))
            .model
            .output
    }

    #[test]
    fn a_filter_that_keeps_rows_keeps_what_they_are() {
        assert_eq!(output("rg foo | sort -r | head -n 3"), Output::Matches);
        assert_eq!(output("fd | sort | head -n 3"), Output::Paths);
        assert_eq!(output("fd | grep -v x"), Output::Paths);
        assert_eq!(output("fd | rg -i x"), Output::Paths);
    }

    #[test]
    fn a_filter_that_changes_rows_leaves_what_they_are_to_their_first_rows() {
        assert_eq!(output("rg foo | cut -c1-5"), Output::Any);
        assert_eq!(output("fd | grep -n x"), Output::Any);
        assert_eq!(output("fd | rg -o x"), Output::Any);
        assert_eq!(output("fd | cut -c1-5 | sort"), Output::Any);
    }

    #[test]
    fn a_source_of_search_results_is_given_line_numbers_where_they_stay_search_results() {
        for (line, runs) in [
            ("rg foo | sort", "rg -n foo"),
            ("rg -N foo | sort", "rg -N foo"),
            ("grep -r foo . | sort", "grep -n -r foo ."),
            ("git grep foo | sort", "git grep -n foo"),
            ("rg foo | cut -c1-5", "rg foo"),
        ] {
            assert_eq!(
                checked(line).unwrap().stages[0],
                shell_words::split(runs).unwrap(),
                "{line}"
            );
        }
    }

    /// The filters delta tui ships, each keeping rows or changing them, with only the options
    /// that GNU's and BSD's versions both have, and no files to read or write.
    #[test]
    fn the_shipped_filters_keep_rows_or_change_them() {
        for (line, prints) in [
            ("fd | sort -rn -k 2 -t :", Output::Paths),
            ("fd | uniq -i", Output::Paths),
            ("fd | head -n 2", Output::Paths),
            ("fd | tail -n 2", Output::Paths),
            ("fd | tail -n +2", Output::Paths),
            ("fd | cut -d / -f 1", Output::Any),
            ("fd | tr a-z A-Z", Output::Any),
            ("fd | tr -d a", Output::Any),
            ("fd | wc -l", Output::Any),
        ] {
            assert_eq!(output(line), prints, "{line}");
        }
        let unknown = |program: &str, option: &str| {
            Err(Unpiped::Stage(Unchecked::UnknownOption {
                program: program.to_owned(),
                option: option.to_owned(),
            }))
        };
        let argument = |program: &str, argument: &str| {
            Err(Unpiped::Stage(Unchecked::UnknownArgument {
                program: program.to_owned(),
                argument: argument.to_owned(),
            }))
        };
        assert_eq!(checked("fd | tail -f"), unknown("tail", "-f"));
        assert_eq!(checked("fd | uniq -c"), unknown("uniq", "-c"));
        assert_eq!(checked("fd | uniq a b"), argument("uniq", "a"));
        assert_eq!(checked("fd | sort x"), argument("sort", "x"));
        assert_eq!(checked("fd | wc x"), argument("wc", "x"));
    }

    #[test]
    fn a_stage_that_wont_run_says_why() {
        for (line, why) in [
            ("sort x", Unpiped::NotASource),
            ("vim x | sort", Unpiped::NotASource),
            ("git commit | sort", Unpiped::Stage(Unchecked::Subcommand)),
            ("git branch", Unpiped::Stage(Unchecked::Subcommand)),
            ("fd | xargs rm", Unpiped::NotAFilter),
            ("fd | ls", Unpiped::NotAFilter),
            ("fd | grep x y", Unpiped::NotAFilter),
            ("fd | grep -r x", Unpiped::NotAFilter),
            ("fd | rg x src", Unpiped::NotAFilter),
            (
                "fd | sort -o x",
                Unpiped::Stage(Unchecked::UnknownOption {
                    program: "sort".to_owned(),
                    option: "-o".to_owned(),
                }),
            ),
            (
                "fd | rg --pre=sh x",
                Unpiped::Stage(Unchecked::SideEffect(super::super::SideEffect {
                    program: "rg".to_owned(),
                    option: "--pre".to_owned(),
                    changes_files: false,
                })),
            ),
        ] {
            assert_eq!(checked(line), Err(why), "{line}");
        }
    }

    #[test]
    fn a_command_alone_is_checked_as_the_check_checks_it() {
        let models = Models::of(&BTreeMap::new()).0;
        for line in ["rg foo", "git grep foo", "ls src", "fd -e rs"] {
            let argv = shell_words::split(line).unwrap();
            let alone = super::checked(std::slice::from_ref(&argv), &models, &None).unwrap();
            let checked = super::super::checked(&argv, None).unwrap();
            assert_eq!(
                (alone.stages, alone.model),
                (vec![checked.argv], checked.model)
            );
        }
    }
}
