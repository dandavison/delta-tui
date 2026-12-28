//! git reflog. Its subcommand `show`, which it runs when given none, prints a log, and takes git
//! log's options (see [`super::git_log`]); `list` and `exists` take none; `expire`, `delete`,
//! `drop` and `write` change the reflog. Each prints rows that are not one path or match each.

use super::git_log::GIT_LOG;
use super::{Model, Output, Program, SideEffect, parse};

const GIT_REFLOG: Program = Program {
    name: "git reflog",
    ..GIT_LOG
};

/// `list` and `exists`, which take no options.
const NO_OPTIONS: Program = Program {
    name: "git reflog",
    abbreviations: false,
    operators: &[],
    shared: &[],
    options: &[],
};

/// Its subcommands that change the reflog.
const CHANGING: [&str; 4] = ["expire", "delete", "drop", "write"];

/// The model of `argv`, whose arguments start at `start`, after `reflog`.
pub(super) fn model(argv: &[String], start: usize) -> Result<Model, String> {
    let model = match argv.get(start).map(String::as_str) {
        Some("show") => parse(&GIT_REFLOG, argv, start + 1)?.model(Output::NotRows),
        Some("list" | "exists") => parse(&NO_OPTIONS, argv, start + 1)?.model(Output::NotRows),
        Some(subcommand) if CHANGING.contains(&subcommand) => Model {
            side_effect: Some(SideEffect {
                program: "git reflog".to_owned(),
                option: subcommand.to_owned(),
                changes_files: true,
            }),
            ..Model::new(Output::NotRows)
        },
        _ => parse(&GIT_REFLOG, argv, start)?.model(Output::NotRows),
    };
    Ok(model)
}

#[cfg(test)]
mod tests {
    use super::super::tests::{help, ok};
    use super::*;

    #[test]
    fn showing_or_listing_it_only_reads() {
        for command in [
            "git reflog",
            "git reflog -p",
            "git reflog show -p --date=iso main",
            "git reflog list",
            "git reflog exists HEAD",
        ] {
            let model = ok(command);
            assert_eq!(model.output, Output::NotRows, "{command}");
            assert_eq!(model.side_effect, None, "{command}");
            assert_eq!(model.unknown_options, Vec::<String>::new(), "{command}");
        }
    }

    #[test]
    fn changing_it_changes_files() {
        for subcommand in CHANGING {
            let model = ok(&format!("git reflog {subcommand} --all"));
            assert_eq!(
                model.side_effect,
                Some(SideEffect {
                    program: "git reflog".to_owned(),
                    option: subcommand.to_owned(),
                    changes_files: true,
                }),
                "{subcommand}"
            );
        }
    }

    /// Every subcommand the git installed has is modelled as reading or changing the reflog.
    #[test]
    fn every_subcommand_of_the_git_installed_is_modelled() {
        let help = help("git", &["reflog", "-h"]).unwrap();
        let subcommands: Vec<&str> = help
            .lines()
            .filter_map(|line| {
                let line = line.trim_start();
                let line = line
                    .strip_prefix("usage: ")
                    .or_else(|| line.strip_prefix("or: "))?;
                line.strip_prefix("git reflog ")?.split_whitespace().next()
            })
            .map(|word| word.trim_matches(['[', ']']))
            .collect();
        assert!(subcommands.len() > 5, "{help}");
        for subcommand in subcommands {
            assert!(
                ["show", "list", "exists"].contains(&subcommand) || CHANGING.contains(&subcommand),
                "{subcommand}"
            );
        }
    }
}
