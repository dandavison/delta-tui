//! git grep. It prints matches, always with file names (unless `-h`).
//!
//! `--break` adds a blank line between files and `-p`/`--show-function` adds `path=NN=text`
//! rows naming the function, which delta reads as grep output, so both still print matches.
//! `--heading` puts each file name on a line of its own, so its rows are not matches.

use super::{Effect, Model, Output, Program, flag, optional, parse, valued};

pub(super) const GIT_GREP: Program = Program {
    name: "git grep",
    abbreviations: true,
    operators: &["(", ")"],
    shared: &[],
    options: &[
        flag("--cached"),
        flag("--no-cached"),
        flag("--no-index"),
        flag("--index"),
        flag("--untracked"),
        flag("--no-untracked"),
        flag("--exclude-standard"),
        flag("--no-exclude-standard"),
        flag("--recurse-submodules"),
        flag("--no-recurse-submodules"),
        flag("-v --invert-match"),
        flag("--no-invert-match"),
        flag("-i --ignore-case"),
        flag("--no-ignore-case"),
        flag("-w --word-regexp"),
        flag("--no-word-regexp"),
        flag("-a --text"),
        flag("--no-text"),
        flag("-I"),
        flag("--textconv"),
        flag("--no-textconv"),
        flag("-r --recursive"),
        flag("--no-recursive"),
        valued("--max-depth"),
        flag("-E --extended-regexp"),
        flag("--no-extended-regexp"),
        flag("-G --basic-regexp"),
        flag("--no-basic-regexp"),
        flag("-F --fixed-strings"),
        flag("--no-fixed-strings"),
        flag("-P --perl-regexp"),
        flag("--no-perl-regexp"),
        flag("-n --line-number"),
        flag("--no-line-number"),
        flag("--column"),
        flag("--no-column"),
        flag("-h").to(Effect::NotRows),
        flag("-H"),
        flag("--full-name"),
        flag("--no-full-name"),
        flag("-l --files-with-matches --name-only").to(Effect::Paths),
        flag("--no-files-with-matches --no-name-only"),
        flag("-L --files-without-match").to(Effect::Paths),
        flag("--no-files-without-match"),
        flag("-z --null").to(Effect::NotRows),
        flag("--no-null"),
        flag("-o --only-matching"),
        flag("--no-only-matching"),
        flag("-c --count").to(Effect::NotRows),
        flag("--no-count"),
        optional("--color"),
        flag("--no-color"),
        flag("--break"),
        flag("--no-break"),
        flag("--heading").to(Effect::NotRows),
        flag("--no-heading"),
        valued("-C --context"),
        flag("--no-context"),
        valued("-B --before-context"),
        valued("-A --after-context"),
        valued("--threads"),
        flag("--no-threads"),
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
        flag("-p --show-function"),
        flag("--no-show-function"),
        flag("-W --function-context"),
        flag("--no-function-context"),
        valued("-f").to(Effect::PatternFile),
        valued("-e").to(Effect::Pattern),
        flag("--and"),
        flag("--or"),
        flag("--not"),
        flag("-q --quiet").to(Effect::NotRows),
        flag("--no-quiet"),
        flag("--all-match"),
        flag("--no-all-match"),
        optional("-O --open-files-in-pager").to(Effect::RunsCommands),
        flag("--no-open-files-in-pager"),
        flag("--ext-grep"),
        flag("--no-ext-grep"),
        valued("-m --max-count"),
        flag("--no-max-count"),
    ],
};

/// The model of `argv`, whose options start at `start`, after `grep`.
pub(super) fn model(argv: &[String], start: usize) -> Result<Model, String> {
    Ok(parse(&GIT_GREP, argv, start)?.searching(Output::Matches).0)
}

#[cfg(test)]
mod tests {
    use super::super::tests::{assert_knows, git_options, help, ok, printing};
    use super::*;

    #[test]
    fn it_prints_matches() {
        assert_eq!(ok("git grep -n foo"), printing(Output::Matches, Some(3)));
        assert_eq!(
            ok("git -C sub grep -n foo"),
            printing(Output::Matches, Some(5))
        );
        assert_eq!(
            ok("git --no-pager grep foo -- src"),
            printing(Output::Matches, Some(3))
        );
        assert_eq!(
            ok("git grep foo HEAD~1"),
            printing(Output::Matches, Some(2))
        );
        assert_eq!(
            ok("git grep --break -p foo"),
            printing(Output::Matches, Some(4))
        );
        assert_eq!(ok("git grep -n5 foo"), printing(Output::Matches, Some(3)));
    }

    #[test]
    fn the_pattern_is_the_first_regexp() {
        assert_eq!(
            ok("git grep -e foo --and -e bar"),
            printing(Output::Matches, Some(3))
        );
        assert_eq!(
            ok("git grep ( -e foo --or -e bar ) --and --not -e baz"),
            printing(Output::Matches, Some(4))
        );
        assert_eq!(ok("git grep -efoo"), printing(Output::Matches, Some(2)));
        assert_eq!(ok("git grep -f pats"), printing(Output::Matches, None));
    }

    #[test]
    fn some_options_print_paths() {
        for command in [
            "git grep -l foo",
            "git grep --name-only foo",
            "git grep --files-with-matches foo",
            "git grep -L foo",
        ] {
            assert_eq!(ok(command), printing(Output::Paths, Some(3)), "{command}");
        }
    }

    #[test]
    fn some_options_print_no_rows() {
        for command in [
            "git grep -c foo",
            "git grep -q foo",
            "git grep -h foo",
            "git grep -z foo",
            "git grep --null foo",
            "git grep --heading foo",
        ] {
            assert_eq!(ok(command).output, Output::NotRows, "{command}");
        }
    }

    #[test]
    fn opening_files_in_a_pager_runs_commands() {
        for (command, option) in [
            ("git grep -O foo", "-O"),
            ("git grep -Ovim foo", "-O"),
            (
                "git grep --open-files-in-pager=vim foo",
                "--open-files-in-pager",
            ),
        ] {
            assert_eq!(
                ok(command).side_effect,
                Some(super::super::SideEffect {
                    program: "git grep".to_owned(),
                    option: option.to_owned(),
                    changes_files: false
                }),
                "{command}"
            );
        }
        assert_eq!(ok("git grep -O foo").pattern, Some(3));
    }

    /// An option the model doesn't know is taken as a flag: the rest of the command line is read
    /// as it would be without it.
    #[test]
    fn an_unknown_option_is_taken_as_a_flag() {
        assert_eq!(ok("git grep --frob foo").pattern, Some(3));
    }

    #[test]
    fn the_table_has_every_option_of_the_git_installed() {
        let help = help("git", &["grep", "-h"]).unwrap();
        let options = git_options(&help);
        assert!(options.len() > 50, "{help}");
        assert_knows(&GIT_GREP, &options);
    }
}
