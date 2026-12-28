//! git diff, and the diff options it shares with git log, git show and the other subcommands
//! that walk revisions. It prints a patch, or with options a diffstat, names or raw records:
//! rows that are not one path or match each.
//!
//! The diff options are git's `diff.c`'s, all of which `git diff --no-index -h` lists. Of them,
//! `--output` writes a file, and `--ext-diff` has an external program, git's `diff.external` or
//! a driver's command, write the patch in place of git. `--textconv` is a flag: the filters it
//! runs are the user's own config's, which git runs without it in a patch as `git diff` and
//! `git log -p` print it, and git grep's model takes it as a flag too.
//!
//! git diff also reads the revision options (see [`super::git_log`]), as it parses its command
//! line as git log does.

use super::git_log::REVISION;
use super::{Effect, Model, Opt, Output, Program, flag, optional, parse, valued};

/// git's diff options. Few of them may be abbreviated: git reads them after the revision
/// options, with abbreviations off.
pub(super) const DIFF: &[Opt] = &[
    flag("-p -u --patch"),
    flag("-s --no-patch"),
    optional("-U --unified"),
    flag("-W --function-context"),
    flag("--no-function-context"),
    flag("--raw"),
    flag("--patch-with-raw"),
    flag("--patch-with-stat"),
    flag("--numstat"),
    flag("--shortstat"),
    optional("-X --dirstat"),
    flag("--cumulative"),
    optional("--dirstat-by-file"),
    flag("--check"),
    flag("--summary"),
    flag("--name-only"),
    flag("--name-status"),
    optional("--stat"),
    valued("--stat-width"),
    valued("--stat-name-width"),
    valued("--stat-graph-width"),
    valued("--stat-count"),
    flag("--compact-summary"),
    flag("--no-compact-summary"),
    flag("--binary"),
    flag("--full-index"),
    flag("--no-full-index"),
    optional("--color"),
    flag("--no-color"),
    valued("--ws-error-highlight"),
    flag("-z").to(Effect::NotRows),
    optional("--abbrev"),
    flag("--no-abbrev"),
    valued("--src-prefix"),
    valued("--dst-prefix"),
    valued("--line-prefix"),
    flag("--no-prefix"),
    flag("--default-prefix"),
    valued("--inter-hunk-context"),
    valued("--output-indicator-new"),
    valued("--output-indicator-old"),
    valued("--output-indicator-context"),
    optional("-B --break-rewrites"),
    optional("-M --find-renames"),
    flag("-D --irreversible-delete"),
    optional("-C --find-copies"),
    flag("--find-copies-harder"),
    flag("--no-find-copies-harder"),
    flag("--no-renames"),
    flag("--rename-empty"),
    flag("--no-rename-empty"),
    flag("--follow"),
    flag("--no-follow"),
    valued("-l"),
    flag("--minimal"),
    flag("-w --ignore-all-space"),
    flag("-b --ignore-space-change"),
    flag("--ignore-space-at-eol"),
    flag("--ignore-cr-at-eol"),
    flag("--ignore-blank-lines"),
    valued("-I --ignore-matching-lines"),
    flag("--no-ignore-matching-lines"),
    flag("--indent-heuristic"),
    flag("--no-indent-heuristic"),
    flag("--patience"),
    flag("--histogram"),
    valued("--diff-algorithm"),
    valued("--anchored"),
    optional("--word-diff"),
    valued("--word-diff-regex"),
    optional("--color-words"),
    optional("--color-moved"),
    flag("--no-color-moved"),
    valued("--color-moved-ws"),
    flag("--no-color-moved-ws"),
    optional("--relative"),
    flag("--no-relative"),
    flag("-a --text"),
    flag("--no-text"),
    flag("-R"),
    flag("--exit-code"),
    flag("--no-exit-code"),
    flag("--quiet"),
    flag("--no-quiet"),
    flag("--ext-diff").to(Effect::RunsCommands),
    flag("--no-ext-diff"),
    flag("--textconv"),
    flag("--no-textconv"),
    optional("--ignore-submodules"),
    optional("--submodule"),
    flag("--ita-invisible-in-index"),
    flag("--ita-visible-in-index"),
    valued("-S"),
    valued("-G"),
    flag("--pickaxe-all"),
    flag("--pickaxe-regex"),
    // The order in which files are shown, read from a file.
    valued("-O"),
    valued("--rotate-to"),
    valued("--skip-to"),
    valued("--find-object"),
    valued("--diff-filter"),
    valued("--max-depth"),
    valued("--output").to(Effect::ChangesFiles),
];

pub(super) const GIT_DIFF: Program = Program {
    name: "git diff",
    abbreviations: false,
    operators: &[],
    shared: &[DIFF, REVISION],
    options: &[
        flag("--cached --staged"),
        flag("--merge-base"),
        flag("--no-index"),
        // Which stage of a conflict to compare the working tree with.
        flag("--base"),
        flag("--ours"),
        flag("--theirs"),
        flag("-q"),
    ],
};

/// The model of `argv`, whose options start at `start`, after `diff`.
pub(super) fn model(argv: &[String], start: usize) -> Result<Model, String> {
    Ok(parse(&GIT_DIFF, argv, start)?.model(Output::NotRows))
}

#[cfg(test)]
mod tests {
    use super::super::tests::{assert_knows, git_options, help, ok};
    use super::super::{SideEffect, Unchecked, checked};
    use super::*;

    #[test]
    fn it_prints_no_rows() {
        for command in [
            "git diff",
            "git diff -U8 main",
            "git diff --cached --stat",
            "git diff --name-only HEAD~1",
        ] {
            let model = ok(command);
            assert_eq!(model.output, Output::NotRows, "{command}");
            assert_eq!(model.side_effect, None, "{command}");
            assert_eq!(model.unknown_options, Vec::<String>::new(), "{command}");
        }
    }

    #[test]
    fn writing_a_file_or_an_external_differ_is_a_side_effect() {
        for (command, option, changes_files) in [
            ("git diff --output=x", "--output", true),
            ("git diff --output x", "--output", true),
            ("git diff --ext-diff", "--ext-diff", false),
        ] {
            assert_eq!(
                ok(command).side_effect,
                Some(SideEffect {
                    program: "git diff".to_owned(),
                    option: option.to_owned(),
                    changes_files,
                }),
                "{command}"
            );
        }
        // After `--`, a path.
        assert_eq!(ok("git diff -- --output=x").side_effect, None);
        // The order file is read.
        assert_eq!(ok("git diff -O order").side_effect, None);
    }

    /// git reads no abbreviation of a diff option, so one is an option delta tui doesn't know.
    #[test]
    fn an_abbreviated_option_is_unknown() {
        assert_eq!(
            checked(&super::super::tests::argv("git diff --outp=x"), None),
            Err(Unchecked::UnknownOption {
                program: "git diff".to_owned(),
                option: "--outp".to_owned(),
            })
        );
    }

    #[test]
    fn the_table_has_every_option_of_the_git_installed() {
        let help = help("git", &["diff", "--no-index", "-h"]).unwrap();
        let options = git_options(&help);
        assert!(options.len() > 80, "{help}");
        assert_knows(&GIT_DIFF, &options);
    }
}
