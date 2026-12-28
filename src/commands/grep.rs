//! grep, GNU's and BSD's (which macOS ships). It prints matches, with file names when it
//! searches recursively or more than one file, or is given `-H`: without them its rows have no
//! file names, which cannot be opened.
//!
//! Where the two differ: `-Z` is GNU's `--null` (no rows) and BSD's `--decompress`, so it is
//! taken as no rows. `--context` and `--label` take a value, as GNU's do (BSD's take one only
//! after `=`). `-X` takes no value, as BSD's (`--xz`); GNU's undocumented `-X MATCHER` does.

use super::{Effect, Model, Output, Program, flag, optional, parse, valued};

pub(super) const GREP: Program = Program {
    name: "grep",
    abbreviations: true,
    operators: &[],
    shared: &[],
    options: &[
        flag("-E --extended-regexp"),
        flag("-F --fixed-strings"),
        flag("-G --basic-regexp"),
        flag("-P --perl-regexp"),
        valued("-e --regexp").to(Effect::Pattern),
        valued("-f --file").to(Effect::PatternFile),
        flag("-i -y --ignore-case"),
        flag("--no-ignore-case"),
        flag("-w --word-regexp"),
        flag("-x --line-regexp"),
        flag("-z --null-data").to(Effect::NotRows),
        flag("-s --no-messages"),
        flag("-v --invert-match"),
        flag("-V --version").to(Effect::NotRows),
        flag("--help").to(Effect::NotRows),
        valued("-m --max-count"),
        flag("-b --byte-offset"),
        flag("-n --line-number"),
        flag("--line-buffered"),
        flag("-H --with-filename"),
        flag("-h --no-filename").to(Effect::NotRows),
        valued("--label"),
        flag("-o --only-matching"),
        flag("-q --quiet --silent").to(Effect::NotRows),
        valued("--binary-files"),
        flag("-a --text"),
        flag("-I"),
        valued("-d --directories"),
        valued("-D --devices"),
        flag("-r --recursive"),
        flag("-R --dereference-recursive"),
        valued("--include"),
        valued("--exclude"),
        valued("--exclude-from"),
        valued("--exclude-dir"),
        flag("-L --files-without-match").to(Effect::Paths),
        flag("-l --files-with-matches").to(Effect::Paths),
        flag("-c --count").to(Effect::NotRows),
        flag("-T --initial-tab"),
        flag("-Z --null").to(Effect::NotRows),
        valued("-B --before-context"),
        valued("-A --after-context"),
        valued("-C --context"),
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
        valued("--group-separator"),
        flag("--no-group-separator"),
        optional("--color --colour"),
        flag("-U --binary"),
        // BSD's own.
        flag("-J --bz2decompress"),
        flag("-M --lzma"),
        flag("-X --xz"),
        flag("--decompress"),
        valued("--include-dir"),
        flag("--mmap"),
        flag("-O"),
        flag("-S"),
        flag("-p"),
        // BSD's, and GNU's before 3.8 as --unix-byte-offsets, which Git for Windows has.
        flag("-u --unix-byte-offsets"),
    ],
};

pub(super) fn model(argv: &[String]) -> Result<Model, String> {
    let parsed = parse(&GREP, argv, 1)?;
    let (mut model, files) = parsed.searching(Output::Matches);
    let recursive = parsed.has("-r")
        || parsed.has("-R")
        || parsed.value("-d").is_some_and(|action| action == "recurse");
    if model.output == Output::Matches && !recursive && !parsed.has("-H") && files.len() < 2 {
        model.output = Output::NotRows;
    }
    Ok(model)
}

#[cfg(test)]
mod tests {
    use super::super::tests::{assert_knows, help, long_options, ok, printing};
    use super::*;

    #[test]
    fn it_prints_matches_with_file_names() {
        assert_eq!(ok("grep -rn foo ."), printing(Output::Matches, Some(2)));
        assert_eq!(ok("grep -n foo a b"), printing(Output::Matches, Some(2)));
        assert_eq!(ok("grep -Hn foo a"), printing(Output::Matches, Some(2)));
        assert_eq!(ok("grep -n foo a -r"), printing(Output::Matches, Some(2)));
        assert_eq!(
            ok("grep --directories=recurse foo ."),
            printing(Output::Matches, Some(2))
        );
        assert_eq!(ok("grep -r -efoo"), printing(Output::Matches, Some(2)));
        assert_eq!(
            ok("grep -r -e foo -e bar"),
            printing(Output::Matches, Some(3))
        );
        assert_eq!(ok("grep -r -C 3 foo"), printing(Output::Matches, Some(4)));
        assert_eq!(ok("grep -r -3 foo"), printing(Output::Matches, Some(3)));
        assert_eq!(
            ok("grep -r --color foo"),
            printing(Output::Matches, Some(3))
        );
    }

    /// One file, or none (stdin), without -r or -H, gives rows without file names.
    #[test]
    fn rows_without_file_names_are_not_rows() {
        assert_eq!(ok("grep -n foo a").output, Output::NotRows);
        assert_eq!(ok("grep -n foo").output, Output::NotRows);
        assert_eq!(ok("grep -e foo a").output, Output::NotRows);
    }

    #[test]
    fn some_options_print_paths() {
        assert_eq!(ok("grep -rl foo"), printing(Output::Paths, Some(2)));
        assert_eq!(ok("grep -L foo a"), printing(Output::Paths, Some(2)));
        assert_eq!(
            ok("grep --files-with-matches foo a"),
            printing(Output::Paths, Some(2))
        );
    }

    #[test]
    fn some_options_print_no_rows() {
        for command in [
            "grep -rc foo",
            "grep -rq foo",
            "grep -r --silent foo",
            "grep --help",
            "grep -V",
            "grep -rh foo",
            "grep -rZ foo",
            "grep -r --null foo",
            "grep -rz foo",
        ] {
            assert_eq!(ok(command).output, Output::NotRows, "{command}");
        }
    }

    /// A long option may be shortened to the start of one option; the start of more than one
    /// is not an option the model knows, and grep says so when it runs.
    #[test]
    fn a_long_option_may_be_shortened() {
        assert_eq!(ok("grep --files-with-m foo a").output, Output::Paths);
        assert_eq!(ok("grep --files foo -r .").unknown_options, ["--files"]);
    }

    /// An option the model doesn't know is taken as a flag: the rest of the command line is read
    /// as it would be without it.
    #[test]
    fn an_unknown_option_is_taken_as_a_flag() {
        assert_eq!(ok("grep -rk foo .").pattern, Some(2));
        assert_eq!(ok("grep --frob foo -r .").pattern, Some(2));
    }

    /// Every option `grep --help` mentions is in the table: GNU grep's help lists them all;
    /// BSD grep's prints a usage line with its short options and some long ones.
    #[test]
    fn the_table_has_every_option_of_the_grep_installed() {
        let Some(help) = help("grep", &["--help"]) else {
            return;
        };
        let mut options = long_options(&help);
        if let Some(usage) = help.strip_prefix("usage: grep [-") {
            let shorts = usage.split(']').next().unwrap();
            options.extend(shorts.chars().map(|c| format!("-{c}")));
        } else {
            assert!(help.contains("GNU"), "{help}");
        }
        assert!(options.len() > 5, "{help}");
        assert_knows(&GREP, &options);
    }
}
