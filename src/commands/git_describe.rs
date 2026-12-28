//! git describe. It prints a name for each commit it is given: rows that are not one path or
//! match each.

use super::{Model, Output, Program, flag, optional, parse, valued};

const GIT_DESCRIBE: Program = Program {
    name: "git describe",
    abbreviations: true,
    operators: &[],
    shared: &[],
    options: &[
        flag("--contains"),
        flag("--no-contains"),
        flag("--debug"),
        flag("--no-debug"),
        flag("--all"),
        flag("--no-all"),
        flag("--tags"),
        flag("--no-tags"),
        flag("--long"),
        flag("--no-long"),
        flag("--first-parent"),
        flag("--no-first-parent"),
        optional("--abbrev"),
        flag("--no-abbrev"),
        flag("--exact-match"),
        flag("--no-exact-match"),
        valued("--candidates"),
        flag("--no-candidates"),
        valued("--match"),
        flag("--no-match"),
        valued("--exclude"),
        flag("--no-exclude"),
        flag("--always"),
        flag("--no-always"),
        optional("--dirty"),
        flag("--no-dirty"),
        optional("--broken"),
        flag("--no-broken"),
    ],
};

/// The model of `argv`, whose options start at `start`, after `describe`.
pub(super) fn model(argv: &[String], start: usize) -> Result<Model, String> {
    Ok(parse(&GIT_DESCRIBE, argv, start)?.model(Output::NotRows))
}

#[cfg(test)]
mod tests {
    use super::super::tests::{assert_knows, git_options, help, ok};
    use super::*;

    #[test]
    fn it_prints_no_rows() {
        let model = ok("git describe --tags --always --dirty");
        assert_eq!(model.output, Output::NotRows);
        assert_eq!(model.unknown_options, Vec::<String>::new());
    }

    #[test]
    fn the_table_has_every_option_of_the_git_installed() {
        let help = help("git", &["describe", "-h"]).unwrap();
        let options = git_options(&help);
        assert!(options.len() > 20, "{help}");
        assert_knows(&GIT_DESCRIBE, &options);
    }
}
