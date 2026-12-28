//! git log and git show, and the revision options they share with git diff, git blame, git
//! shortlog and git reflog. They print commits, with or without patches: rows that are not one
//! path or match each.
//!
//! The revision options are those of git's `revision.c` (`handle_revision_opt`,
//! `handle_revision_pseudo_opt` and `setup_revisions`) and `diff-merges.c`. No `-h` lists them,
//! so no test checks them against the git installed: a revision option added to git after 2.55
//! is one delta tui doesn't know. None of them writes a file or runs a program. git log's own
//! options, which `git log -h` lists, are read before them, and the diff options (see
//! [`super::git_diff`]) after.
//!
//! Where git reads a value only when attached (`--pretty=<format>`, `--branches=<glob>`), the
//! option's value is optional here: a next word is not its value.

use super::git_diff::DIFF;
use super::{Model, Opt, Output, Program, flag, optional, parse, valued};

/// git's revision options, with those of `diff-merges.c`.
pub(super) const REVISION: &[Opt] = &[
    // Pseudo-revisions.
    flag("--all"),
    optional("--branches"),
    optional("--tags"),
    optional("--remotes"),
    valued("--glob"),
    valued("--exclude"),
    valued("--exclude-hidden"),
    flag("--reflog"),
    flag("--not"),
    optional("--no-walk"),
    flag("--do-walk"),
    flag("--bisect"),
    flag("--indexed-objects"),
    flag("--alternate-refs"),
    flag("--single-worktree"),
    optional("--filter"),
    flag("--no-filter"),
    flag("--stdin"),
    flag("--end-of-options"),
    // Limiting.
    valued("-n --max-count"),
    valued("--max-count-oldest"),
    valued("--skip"),
    flag("-0"),
    flag("-1"),
    flag("-2"),
    flag("-3"),
    flag("-4"),
    flag("-5"),
    flag("-6"),
    flag("-7"),
    flag("-8"),
    flag("-9"),
    valued("--max-age"),
    valued("--min-age"),
    valued("--since --after"),
    valued("--since-as-filter"),
    valued("--until --before"),
    flag("--maximal-only"),
    flag("--first-parent"),
    flag("--exclude-first-parent-only"),
    optional("--ancestry-path"),
    flag("-g --walk-reflogs"),
    valued("--default"),
    flag("--merge"),
    flag("--merges"),
    flag("--no-merges"),
    optional("--min-parents"),
    flag("--no-min-parents"),
    optional("--max-parents"),
    flag("--no-max-parents"),
    flag("--boundary"),
    flag("--left-right"),
    flag("--left-only"),
    flag("--right-only"),
    flag("--cherry"),
    flag("--cherry-mark"),
    flag("--cherry-pick"),
    flag("--remove-empty"),
    flag("--ignore-missing"),
    flag("--exclude-promisor-objects"),
    valued("--author"),
    valued("--committer"),
    valued("--grep"),
    valued("--grep-reflog"),
    flag("--basic-regexp"),
    flag("-E --extended-regexp"),
    flag("-i --regexp-ignore-case"),
    flag("-F --fixed-strings"),
    flag("-P --perl-regexp"),
    flag("--all-match"),
    flag("--invert-grep"),
    // History simplification and ordering.
    flag("--full-history"),
    flag("--dense"),
    flag("--sparse"),
    flag("--simplify-merges"),
    flag("--simplify-by-decoration"),
    flag("--show-pulls"),
    flag("--topo-order"),
    flag("--date-order"),
    flag("--author-date-order"),
    flag("--reverse"),
    flag("--in-commit-order"),
    // Objects.
    flag("--objects"),
    flag("--objects-edge"),
    flag("--objects-edge-aggressive"),
    flag("--verify-objects"),
    flag("--unpacked"),
    optional("--no-kept-objects"),
    // Formatting.
    flag("--count"),
    flag("--parents"),
    flag("--children"),
    flag("-r"),
    flag("-t"),
    flag("-v"),
    optional("--pretty"),
    optional("--format"),
    flag("--oneline"),
    optional("--expand-tabs"),
    flag("--no-expand-tabs"),
    optional("--notes --show-notes"),
    flag("--no-notes"),
    flag("--show-notes-by-default"),
    flag("--standard-notes"),
    flag("--no-standard-notes"),
    flag("--show-signature"),
    flag("--no-show-signature"),
    optional("--show-linear-break"),
    flag("--graph"),
    flag("--no-graph"),
    optional("--graph-lane-limit"),
    flag("--encode-email-headers"),
    flag("--no-encode-email-headers"),
    flag("--root"),
    flag("--no-commit-id"),
    flag("--always"),
    flag("--abbrev-commit"),
    flag("--no-abbrev-commit"),
    flag("--full-diff"),
    flag("--relative-date"),
    valued("--date"),
    flag("--log-size"),
    valued("--encoding"),
    // How merges' diffs are shown.
    flag("-m"),
    flag("-c"),
    flag("--cc"),
    flag("--dd"),
    flag("--remerge-diff"),
    flag("--no-diff-merges"),
    flag("--combined-all-paths"),
    valued("--diff-merges"),
];

/// git log's own options, which `git log -h` lists.
const LOG: &[Opt] = &[
    flag("-q --quiet"),
    flag("--no-quiet"),
    flag("--source"),
    flag("--no-source"),
    flag("--use-mailmap --mailmap"),
    flag("--no-use-mailmap --no-mailmap"),
    flag("--clear-decorations"),
    valued("--decorate-refs"),
    flag("--no-decorate-refs"),
    valued("--decorate-refs-exclude"),
    flag("--no-decorate-refs-exclude"),
    optional("--decorate"),
    flag("--no-decorate"),
    valued("-L"),
    // Hidden: git whatchanged's.
    flag("--i-still-use-this"),
];

pub(super) const GIT_LOG: Program = Program {
    name: "git log",
    // git reads its own options, then the revision and diff options, with abbreviations off.
    abbreviations: false,
    operators: &[],
    options: LOG,
    shared: &[REVISION, DIFF],
};

const GIT_SHOW: Program = Program {
    name: "git show",
    ..GIT_LOG
};

/// The model of `argv`, whose options start at `start`, after `log`.
pub(super) fn log(argv: &[String], start: usize) -> Result<Model, String> {
    Ok(parse(&GIT_LOG, argv, start)?.model(Output::NotRows))
}

/// The model of `argv`, whose options start at `start`, after `show`.
pub(super) fn show(argv: &[String], start: usize) -> Result<Model, String> {
    Ok(parse(&GIT_SHOW, argv, start)?.model(Output::NotRows))
}

#[cfg(test)]
mod tests {
    use super::super::tests::{assert_knows, git_options, help, ok};
    use super::super::{SideEffect, Value};
    use super::*;

    #[test]
    fn it_prints_no_rows() {
        for command in [
            "git log",
            "git log -p --stat",
            "git log --oneline --graph --all -n 5",
            "git show HEAD",
            "git show -s --format=%H HEAD~1",
        ] {
            let model = ok(command);
            assert_eq!(model.output, Output::NotRows, "{command}");
            assert_eq!(model.side_effect, None, "{command}");
            assert_eq!(model.unknown_options, Vec::<String>::new(), "{command}");
        }
    }

    #[test]
    fn writing_a_file_or_an_external_differ_is_a_side_effect() {
        for (command, program, option) in [
            ("git log -p --output=x", "git log", "--output"),
            ("git show --ext-diff", "git show", "--ext-diff"),
        ] {
            assert_eq!(
                ok(command).side_effect.map(
                    |SideEffect {
                         program, option, ..
                     }| (program, option)
                ),
                Some((program.to_owned(), option.to_owned())),
                "{command}"
            );
        }
        // The value of an option that takes the next word is not an option.
        assert_eq!(ok("git log --grep --output=x").side_effect, None);
    }

    /// A word after an option whose value git reads only when attached is git's next argument.
    #[test]
    fn a_value_git_reads_only_attached_is_optional() {
        for name in [
            "--pretty",
            "--format",
            "--branches",
            "--decorate",
            "--abbrev",
        ] {
            let opt = GIT_LOG.long(&name[2..]).unwrap();
            assert_eq!(opt.value, Value::Optional, "{name}");
        }
        assert!(ok("git log --decorate --output=x").side_effect.is_some());
    }

    /// Each option is in one table only, so that which a name is doesn't depend on the order
    /// the tables are read in.
    #[test]
    fn no_option_is_in_two_tables() {
        let names = |table: &[Opt]| -> Vec<&'static str> {
            table.iter().flat_map(|opt| opt.names()).collect()
        };
        for (a, b) in [(LOG, REVISION), (LOG, DIFF), (REVISION, DIFF)] {
            let b = names(b);
            let both: Vec<&str> = names(a)
                .into_iter()
                .filter(|name| b.contains(name) && *name != "--quiet" && *name != "--no-quiet")
                .collect();
            assert_eq!(both, Vec::<&str>::new());
        }
    }

    #[test]
    fn the_table_has_every_option_of_the_git_installed() {
        let mut options = git_options(&help("git", &["log", "-h"]).unwrap());
        assert!(options.len() > 10, "{options:?}");
        options.extend(git_options(
            &help("git", &["diff", "--no-index", "-h"]).unwrap(),
        ));
        assert_knows(&GIT_LOG, &options);
        assert_knows(&GIT_SHOW, &options);
    }
}
