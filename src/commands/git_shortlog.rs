//! git shortlog. It prints commits' subjects grouped by author, or counts: rows that are not one
//! path or match each. It reads its own options, which `git shortlog -h` lists, and then the
//! revision and diff options, as git log does (see [`super::git_log`]).

use super::git_diff::DIFF;
use super::git_log::REVISION;
use super::{Model, Output, Program, flag, optional, parse, valued};

const GIT_SHORTLOG: Program = Program {
    name: "git shortlog",
    abbreviations: true,
    operators: &[],
    shared: &[REVISION, DIFF],
    options: &[
        flag("-c --committer"),
        flag("--no-committer"),
        flag("-n --numbered"),
        flag("--no-numbered"),
        flag("-s --summary"),
        flag("--no-summary"),
        flag("-e --email"),
        flag("--no-email"),
        optional("-w"),
        valued("--group"),
        flag("--no-group"),
    ],
};

/// The model of `argv`, whose options start at `start`, after `shortlog`.
pub(super) fn model(argv: &[String], start: usize) -> Result<Model, String> {
    Ok(parse(&GIT_SHORTLOG, argv, start)?.model(Output::NotRows))
}

#[cfg(test)]
mod tests {
    use super::super::tests::{assert_knows, git_options, help, ok};
    use super::*;

    #[test]
    fn it_prints_no_rows() {
        let model = ok("git shortlog -sne --since=1.year HEAD");
        assert_eq!(model.output, Output::NotRows);
        assert_eq!(model.unknown_options, Vec::<String>::new());
    }

    #[test]
    fn the_table_has_every_option_of_the_git_installed() {
        let help = help("git", &["shortlog", "-h"]).unwrap();
        let options = git_options(&help);
        assert!(options.len() > 8, "{help}");
        assert_knows(&GIT_SHORTLOG, &options);
    }
}
