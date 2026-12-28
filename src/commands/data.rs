//! Command models written as data (`model = <program> <part> <value>` in git config,
//! `[general.models.<program>]` in delta tui's default config, which ships some): a usage line
//! that is the allowlist of the program's options, the place it can take in a pipeline, and
//! what it prints.

use std::collections::BTreeMap;

use super::usage::{Unfit, Usage};
use super::{Model, Output, SideEffect, Unchecked};

/// Where a program can be in a pipeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Role {
    /// First: it reads files, not what is piped to it.
    Source,
    /// After a pipe: it reads what is piped to it.
    Filter,
    Any,
}

/// What a program prints.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Prints {
    Paths,
    Matches,
    /// Rows of any kind, decided by the first that are not blank.
    Any,
    /// The rows it is given, as they were: a filter such as sort or head.
    Rows,
}

/// A command model written as data.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DataModel {
    usage: Usage,
    role: Role,
    prints: Prints,
    /// The options that change files.
    writes: Vec<String>,
    /// The options that run other commands.
    runs: Vec<String>,
}

/// The command models written as data, by program.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Models(BTreeMap<String, DataModel>);

const PARTS: [&str; 5] = ["usage", "role", "output", "writes", "runs"];

impl Models {
    /// The models `config` has, by program, each a table of its parts, and what is wrong with
    /// those that can't be read, as config errors are listed.
    pub(crate) fn of(config: &BTreeMap<String, BTreeMap<String, String>>) -> (Self, Vec<String>) {
        let mut models = BTreeMap::new();
        let mut errors = vec![];
        for (program, parts) in config {
            match DataModel::parse(program, parts) {
                Ok(model) => {
                    models.insert(program.clone(), model);
                }
                Err(error) => errors.push(format!("- model {program}: {error}")),
            }
        }
        (Self(models), errors)
    }

    pub(crate) fn get(&self, program: &str) -> Option<&DataModel> {
        self.0.get(program)
    }

    /// The programs that can start a pipeline.
    pub(crate) fn sources(&self) -> impl Iterator<Item = &str> {
        self.0
            .iter()
            .filter(|(_, model)| model.role != Role::Filter)
            .map(|(program, _)| program.as_str())
    }
}

/// `value` as one of `choices`, or what is wrong.
fn one_of<T: Copy>(part: &str, value: &str, choices: &[(&str, T)]) -> Result<T, String> {
    choices
        .iter()
        .find(|(name, _)| *name == value)
        .map(|(_, choice)| *choice)
        .ok_or_else(|| {
            let names: Vec<&str> = choices.iter().map(|(name, _)| *name).collect();
            format!(
                "its {part} is '{value}', which is not {}",
                super::sentence(&names, "or")
            )
        })
}

impl DataModel {
    /// The model of `program` whose parts are `parts`, or what is wrong with it.
    fn parse(program: &str, parts: &BTreeMap<String, String>) -> Result<Self, String> {
        if super::is_built_in(program) {
            return Err(format!(
                "delta tui has its own model of {program}, which can't be replaced"
            ));
        }
        if let Some(part) = parts.keys().find(|part| !PARTS.contains(&part.as_str())) {
            return Err(format!(
                "there is no part {part}: the parts are {}",
                super::sentence(&PARTS, "and")
            ));
        }
        let part = |part: &str| parts.get(part).map(|value| value.trim());
        let missing =
            |part: &str, example: &str| format!("it has no {part}: add `{part} = \"{example}\"`");
        let usage = Usage::parse(
            part("usage").ok_or_else(|| missing("usage", &format!("{program} [-r]")))?,
        )
        .map_err(|why| format!("its usage can't be read: {why}"))?;
        if usage.program != program {
            return Err(format!("its usage must start with {program}"));
        }
        let role = one_of(
            "role",
            part("role").ok_or_else(|| missing("role", "filter"))?,
            &[
                ("source", Role::Source),
                ("filter", Role::Filter),
                ("any", Role::Any),
            ],
        )?;
        let prints = one_of(
            "output",
            part("output").ok_or_else(|| missing("output", "any"))?,
            &[
                ("paths", Prints::Paths),
                ("matches", Prints::Matches),
                ("any", Prints::Any),
                ("rows", Prints::Rows),
            ],
        )?;
        if prints == Prints::Rows && role != Role::Filter {
            return Err(
                "its output is rows, the rows piped to it, so its role must be filter".to_owned(),
            );
        }
        let options = |part_name: &str| -> Result<Vec<String>, String> {
            let names: Vec<String> = part(part_name)
                .unwrap_or_default()
                .split_whitespace()
                .map(str::to_owned)
                .collect();
            for name in &names {
                if !usage.has(name) {
                    return Err(format!(
                        "its {part_name} part has {name}, which its usage doesn't: add it to its usage, or leave it out of both"
                    ));
                }
            }
            Ok(names)
        };
        let writes = options("writes")?;
        let runs = options("runs")?;
        Ok(Self {
            role,
            prints,
            writes,
            runs,
            usage,
        })
    }

    /// Whether it can start a pipeline.
    pub(crate) fn is_source(&self) -> bool {
        self.role != Role::Filter
    }

    /// Whether it can read what is piped to it.
    pub(crate) fn is_filter(&self) -> bool {
        self.role != Role::Source
    }

    /// What it prints.
    pub(crate) fn prints(&self) -> Prints {
        self.prints
    }

    /// The model of `argv` as a source, if it fits the usage line and gives no option that
    /// changes files or runs other commands; else why not.
    pub(crate) fn check(&self, argv: &[String]) -> Result<Model, Unchecked> {
        let program = &self.usage.program;
        let given = self.usage.fit(argv).map_err(|unfit| match unfit {
            Unfit::Option(option) => Unchecked::UnknownOption {
                program: program.clone(),
                option,
            },
            Unfit::Argument(argument) => Unchecked::UnknownArgument {
                program: program.clone(),
                argument,
            },
            Unfit::NeedsValue(option) => {
                Unchecked::Wrong(format!("{program}'s {option} needs a value"))
            }
            Unfit::TakesNoValue(option) => {
                Unchecked::Wrong(format!("{program}'s {option} takes no value"))
            }
            Unfit::Missing(what) => Unchecked::Wrong(format!("{program} needs {what}")),
        })?;
        let is = |listed: &[String], option: &str| {
            listed.iter().any(|name| {
                self.usage
                    .synonyms(name)
                    .is_some_and(|names| names.iter().any(|n| n == option))
            })
        };
        if let Some((option, changes_files)) = given.iter().find_map(|option| {
            if is(&self.writes, option) {
                Some((option, true))
            } else if is(&self.runs, option) {
                Some((option, false))
            } else {
                None
            }
        }) {
            return Err(Unchecked::SideEffect(SideEffect {
                program: program.clone(),
                option: option.clone(),
                changes_files,
            }));
        }
        let output = match self.prints {
            Prints::Paths => Output::Paths,
            Prints::Matches => Output::Matches,
            Prints::Any | Prints::Rows => Output::Any,
        };
        Ok(Model::new(output))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn models(lines: &[(&str, &str, &str)]) -> (Models, Vec<String>) {
        let mut config: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
        for (program, part, value) in lines {
            config
                .entry((*program).to_owned())
                .or_default()
                .insert((*part).to_owned(), (*value).to_owned());
        }
        Models::of(&config)
    }

    fn argv(command: &str) -> Vec<String> {
        shell_words::split(command).unwrap()
    }

    #[test]
    fn a_model_checks_options_against_its_usage_and_says_which_change_files() {
        let (models, errors) = models(&[
            (
                "jq",
                "usage",
                "jq [-r] [-o <file>|--output=<file>] <filter> [<file>]...",
            ),
            ("jq", "role", "any"),
            ("jq", "output", "any"),
            ("jq", "writes", "-o"),
        ]);
        assert_eq!(errors, Vec::<String>::new());
        let jq = models.get("jq").unwrap();
        assert_eq!(
            jq.check(&argv("jq -r .")).map(|m| m.output),
            Ok(Output::Any)
        );
        assert_eq!(
            jq.check(&argv("jq --output=x .")),
            Err(Unchecked::SideEffect(SideEffect {
                program: "jq".to_owned(),
                option: "--output".to_owned(),
                changes_files: true
            }))
        );
        assert_eq!(
            jq.check(&argv("jq -S .")),
            Err(Unchecked::UnknownOption {
                program: "jq".to_owned(),
                option: "-S".to_owned()
            })
        );
        assert_eq!(
            jq.check(&argv("jq")),
            Err(Unchecked::Wrong("jq needs <filter>".to_owned()))
        );
    }

    /// The text of `program`'s manual page `path`, if `man` can show it, without the
    /// backspaces that embolden it.
    #[cfg(target_os = "macos")]
    fn manual(path: &str) -> Option<String> {
        let output = std::process::Command::new("man")
            .arg(path)
            .env("MANPAGER", "cat")
            .env("PAGER", "cat")
            .output()
            .ok()?;
        let mut text = String::new();
        for c in String::from_utf8_lossy(&output.stdout).chars() {
            match c {
                '\u{8}' => {
                    text.pop();
                }
                c => text.push(c),
            }
        }
        Some(text)
    }

    /// Whether `text`, a program's help, has `option`: a long option as itself, a short one as
    /// a letter of a word starting with one `-`, which may bundle several (`[-Lclmw]`).
    fn mentions(text: &str, option: &str) -> bool {
        // GNU's help may have links and bold in it.
        let escapes = regex::Regex::new("\x1b\\][^\x1b]*\x1b\\\\|\x1b\\[[0-9;]*m").unwrap();
        let text = &escapes.replace_all(text, "");
        if option.starts_with("--") {
            return crate::commands::tests::long_options(text)
                .iter()
                .any(|o| o == option);
        }
        let c = option.chars().nth(1).unwrap();
        text.split(|c: char| c.is_whitespace() || "[]|,()".contains(c))
            .any(|word| word.starts_with('-') && !word.starts_with("--") && word[1..].contains(c))
    }

    /// Every model delta tui ships can be read: what is wrong with one is also listed on startup
    /// with the config's errors.
    #[test]
    fn every_shipped_model_can_be_read() {
        let config = crate::config::configured("", "");
        let (models, errors) = Models::of(&config.general.models);
        assert_eq!(errors, Vec::<String>::new());
        assert_eq!(config.binding_errors, Vec::<String>::new());
        assert!(!models.0.is_empty());
        assert_eq!(models.0.len(), config.general.models.len());
    }

    /// The models delta tui ships have only options the programs installed have: on PATH, and
    /// on macOS BSD's in /usr/bin too, whose long options its manual pages give.
    #[test]
    fn the_shipped_models_have_only_options_the_installed_programs_have() {
        let general: crate::config::GeneralConfig = figment::Figment::from(
            <figment::providers::Toml as figment::providers::Format>::string(
                crate::config::DEFAULT_CONFIG,
            ),
        )
        .extract_inner("general")
        .unwrap();
        let (models, errors) = Models::of(&general.models);
        assert_eq!(errors, Vec::<String>::new());
        assert!(models.0.len() >= 7, "{:?}", models.0.keys());
        for (program, model) in &models.0 {
            // Windows has a sort of its own, an unrelated program, before Git's on PATH.
            if cfg!(windows) && program == "sort" {
                continue;
            }
            let mut helps = vec![];
            helps.extend(crate::commands::tests::help(program, &["--help"]));
            #[cfg(target_os = "macos")]
            {
                let bsd = format!("/usr/bin/{program}");
                if let Some(help) = crate::commands::tests::help(&bsd, &["--help"]) {
                    let manual = manual(&format!("/usr/share/man/man1/{program}.1"));
                    helps.push(help + &manual.unwrap_or_default());
                }
            }
            for help in &helps {
                assert!(!mentions(help, "--no-such-option"), "{program}");
                let missing: Vec<&str> = model
                    .usage
                    .options()
                    .filter(|option| !mentions(help, option))
                    .collect();
                assert!(missing.is_empty(), "{program} has no {missing:?}:\n{help}");
            }
        }
    }

    #[test]
    fn a_model_that_cant_be_read_says_why() {
        for (lines, said) in [
            (
                vec![("jq", "role", "any"), ("jq", "output", "any")],
                "- model jq: it has no usage: add `usage = \"jq [-r]\"`",
            ),
            (
                vec![
                    ("jq", "usage", "jq [-r"),
                    ("jq", "role", "any"),
                    ("jq", "output", "any"),
                ],
                "- model jq: its usage can't be read: a [ isn't closed",
            ),
            (
                vec![
                    ("jq", "usage", "yq [-r]"),
                    ("jq", "role", "any"),
                    ("jq", "output", "any"),
                ],
                "- model jq: its usage must start with jq",
            ),
            (
                vec![
                    ("jq", "usage", "jq"),
                    ("jq", "role", "all"),
                    ("jq", "output", "any"),
                ],
                "- model jq: its role is 'all', which is not source, filter or any",
            ),
            (
                vec![
                    ("jq", "usage", "jq"),
                    ("jq", "role", "any"),
                    ("jq", "output", "rows"),
                ],
                "- model jq: its output is rows, the rows piped to it, so its role must be filter",
            ),
            (
                vec![
                    ("jq", "usage", "jq"),
                    ("jq", "role", "any"),
                    ("jq", "output", "any"),
                    ("jq", "writes", "-o"),
                ],
                "- model jq: its writes part has -o, which its usage doesn't: add it to its usage, or leave it out of both",
            ),
            (
                vec![
                    ("jq", "usage", "jq"),
                    ("jq", "role", "any"),
                    ("jq", "output", "text"),
                ],
                "- model jq: its output is 'text', which is not paths, matches, any or rows",
            ),
            (
                vec![("jq", "usage", "jq"), ("jq", "frob", "x")],
                "- model jq: there is no part frob: the parts are usage, role, output, writes and runs",
            ),
            (
                vec![
                    ("rg", "usage", "rg"),
                    ("rg", "role", "any"),
                    ("rg", "output", "any"),
                ],
                "- model rg: delta tui has its own model of rg, which can't be replaced",
            ),
        ] {
            assert_eq!(models(&lines).1, [said]);
        }
    }
}
