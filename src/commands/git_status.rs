//! git status. It prints the state of the working tree: rows that are not one path or match
//! each.

use super::{Effect, Model, Output, Program, flag, optional, parse};

const GIT_STATUS: Program = Program {
    name: "git status",
    abbreviations: true,
    operators: &[],
    shared: &[],
    options: &[
        flag("-v --verbose"),
        flag("--no-verbose"),
        flag("-s --short"),
        flag("--no-short"),
        flag("-b --branch"),
        flag("--no-branch"),
        flag("--show-stash"),
        flag("--no-show-stash"),
        flag("--ahead-behind"),
        flag("--no-ahead-behind"),
        optional("--porcelain"),
        flag("--no-porcelain"),
        flag("--long"),
        flag("--no-long"),
        flag("-z --null").to(Effect::NotRows),
        flag("--no-null"),
        optional("-u --untracked-files"),
        flag("--no-untracked-files"),
        optional("--ignored"),
        flag("--no-ignored"),
        optional("--ignore-submodules"),
        flag("--no-ignore-submodules"),
        optional("--column"),
        flag("--no-column"),
        flag("--renames"),
        flag("--no-renames"),
        optional("-M --find-renames"),
    ],
};

/// The model of `argv`, whose options start at `start`, after `status`.
pub(super) fn model(argv: &[String], start: usize) -> Result<Model, String> {
    Ok(parse(&GIT_STATUS, argv, start)?.model(Output::NotRows))
}

#[cfg(test)]
mod tests {
    use super::super::tests::{assert_knows, git_options, help, ok};
    use super::*;

    #[test]
    fn it_prints_no_rows() {
        for command in [
            "git status",
            "git status -sb",
            "git status --porcelain=v2 -uno",
        ] {
            let model = ok(command);
            assert_eq!(model.output, Output::NotRows, "{command}");
            assert_eq!(model.unknown_options, Vec::<String>::new(), "{command}");
        }
    }

    #[test]
    fn the_table_has_every_option_of_the_git_installed() {
        let help = help("git", &["status", "-h"]).unwrap();
        let options = git_options(&help);
        assert!(options.len() > 20, "{help}");
        assert_knows(&GIT_STATUS, &options);
    }
}
