//! git blame. It prints each line of a file with the commit that last changed it: rows that are
//! not one path or match each. It reads its own options, which `git blame -h` lists, and then
//! the revision and diff options, as git log does (see [`super::git_log`]).

use super::git_diff::DIFF;
use super::git_log::REVISION;
use super::{Model, Output, Program, flag, optional, parse, valued};

const GIT_BLAME: Program = Program {
    name: "git blame",
    abbreviations: true,
    operators: &[],
    shared: &[REVISION, DIFF],
    options: &[
        flag("--incremental"),
        flag("--no-incremental"),
        flag("-b"),
        flag("--root"),
        flag("--no-root"),
        flag("--show-stats"),
        flag("--no-show-stats"),
        flag("--progress"),
        flag("--no-progress"),
        flag("--score-debug"),
        flag("--no-score-debug"),
        flag("-f --show-name"),
        flag("--no-show-name"),
        flag("-n --show-number"),
        flag("--no-show-number"),
        flag("-p --porcelain"),
        flag("--no-porcelain"),
        flag("--line-porcelain"),
        flag("--no-line-porcelain"),
        flag("-c"),
        flag("-t"),
        flag("-l"),
        flag("-s"),
        flag("-e --show-email"),
        flag("--no-show-email"),
        flag("-w"),
        valued("--diff-algorithm"),
        valued("--ignore-rev"),
        flag("--no-ignore-rev"),
        // Files it reads.
        valued("--ignore-revs-file"),
        flag("--no-ignore-revs-file"),
        flag("--color-lines"),
        flag("--no-color-lines"),
        flag("--color-by-age"),
        flag("--no-color-by-age"),
        flag("--minimal"),
        valued("-S"),
        valued("--contents"),
        flag("--no-contents"),
        optional("-C"),
        optional("-M"),
        valued("-L"),
        optional("--abbrev"),
        flag("--no-abbrev"),
    ],
};

/// The model of `argv`, whose options start at `start`, after `blame`.
pub(super) fn model(argv: &[String], start: usize) -> Result<Model, String> {
    Ok(parse(&GIT_BLAME, argv, start)?.model(Output::NotRows))
}

#[cfg(test)]
mod tests {
    use super::super::tests::{assert_knows, git_options, help, ok};
    use super::*;

    #[test]
    fn it_prints_no_rows() {
        for command in ["git blame f", "git blame -w -C -C -M -L 10,20 HEAD -- f"] {
            let model = ok(command);
            assert_eq!(model.output, Output::NotRows, "{command}");
            assert_eq!(model.unknown_options, Vec::<String>::new(), "{command}");
        }
    }

    #[test]
    fn the_table_has_every_option_of_the_git_installed() {
        let help = help("git", &["blame", "-h"]).unwrap();
        let options = git_options(&help);
        assert!(options.len() > 30, "{help}");
        assert_knows(&GIT_BLAME, &options);
    }
}
