//! ripgrep. It prints matches, and with `--files` the files it would search, taking no pattern.
//!
//! `rg PATTERN FILE` with one file prints rows without file names, which is not known from the
//! command line, since its one path may be a directory: such a command is modelled as printing
//! matches.

use super::{Effect, Model, Output, Program, flag, parse, valued};

/// Lists the files rg would search, and takes no pattern.
const FILES: &str = "--files";

pub(super) const RG: Program = Program {
    name: "rg",
    abbreviations: false,
    operators: &[],
    shared: &[],
    options: &[
        valued("-e --regexp").to(Effect::Pattern),
        valued("-f --file").to(Effect::PatternFile),
        valued("--in"),
        valued("--in0"),
        valued("--pre").to(Effect::RunsCommands),
        flag("--no-pre"),
        valued("--pre-glob"),
        flag("-z --search-zip"),
        flag("--no-search-zip"),
        flag("-s --case-sensitive"),
        flag("--crlf"),
        flag("--no-crlf"),
        valued("--dfa-size-limit"),
        valued("-E --encoding"),
        flag("--no-encoding"),
        valued("--engine"),
        flag("-F --fixed-strings"),
        flag("--no-fixed-strings"),
        flag("-i --ignore-case"),
        flag("-v --invert-match"),
        flag("--no-invert-match"),
        flag("-x --line-regexp"),
        valued("--max-bytes"),
        valued("-m --max-count"),
        flag("--mmap"),
        flag("--no-mmap"),
        flag("-U --multiline"),
        flag("--no-multiline"),
        flag("--multiline-dotall"),
        flag("--no-multiline-dotall"),
        flag("--no-unicode"),
        flag("--unicode"),
        flag("--null-data").to(Effect::NotRows),
        flag("-P --pcre2"),
        flag("--no-pcre2"),
        valued("--regex-size-limit"),
        flag("-S --smart-case"),
        flag("--stop-on-nonmatch"),
        flag("-a --text"),
        flag("--no-text"),
        valued("-j --threads"),
        flag("-w --word-regexp"),
        flag("--auto-hybrid-regex"),
        flag("--no-auto-hybrid-regex"),
        flag("--no-pcre2-unicode"),
        flag("--pcre2-unicode"),
        flag("--binary"),
        flag("--no-binary"),
        flag("-L --follow"),
        flag("--no-follow"),
        valued("-g --glob"),
        flag("--glob-case-insensitive"),
        flag("--no-glob-case-insensitive"),
        valued("-G --glob-not"),
        flag("-. --hidden"),
        flag("--no-hidden"),
        valued("--iglob"),
        valued("--ignore-file"),
        flag("--ignore-file-case-insensitive"),
        flag("--no-ignore-file-case-insensitive"),
        valued("-d --max-depth --maxdepth"),
        valued("--max-filesize"),
        flag("--no-ignore"),
        flag("--ignore"),
        flag("--no-ignore-dot"),
        flag("--ignore-dot"),
        flag("--no-ignore-exclude"),
        flag("--ignore-exclude"),
        flag("--no-ignore-files"),
        flag("--ignore-files"),
        flag("--no-ignore-global"),
        flag("--ignore-global"),
        flag("--no-ignore-parent"),
        flag("--ignore-parent"),
        flag("--no-ignore-vcs"),
        flag("--ignore-vcs"),
        flag("--no-require-git"),
        flag("--require-git"),
        flag("--one-file-system"),
        flag("--no-one-file-system"),
        valued("-t --type"),
        valued("-T --type-not"),
        valued("--type-add"),
        valued("--type-clear"),
        flag("-u --unrestricted"),
        valued("-A --after-context"),
        valued("-B --before-context"),
        flag("--block-buffered"),
        flag("--no-block-buffered"),
        flag("-b --byte-offset"),
        flag("--no-byte-offset"),
        valued("--color"),
        valued("--colors"),
        flag("--column"),
        flag("--no-column"),
        valued("-C --context"),
        valued("--context-separator"),
        flag("--no-context-separator"),
        valued("--field-context-separator").to(Effect::NotRows),
        valued("--field-match-separator").to(Effect::NotRows),
        flag("--heading").to(Effect::NotRows),
        flag("--no-heading"),
        flag("-h --help").to(Effect::NotRows),
        valued("--hostname-bin").to(Effect::RunsCommands),
        valued("--hyperlink-format"),
        flag("--include-zero"),
        flag("--no-include-zero"),
        flag("--line-buffered"),
        flag("--no-line-buffered"),
        flag("-n --line-number"),
        flag("-N --no-line-number"),
        valued("-M --max-columns"),
        flag("--max-columns-preview"),
        flag("--no-max-columns-preview"),
        flag("-0 --null").to(Effect::NotRows),
        flag("-o --only-matching"),
        valued("--path-separator"),
        flag("--passthru --passthrough"),
        flag("-p --pretty").to(Effect::NotRows),
        flag("-q --quiet").to(Effect::NotRows),
        valued("-r --replace"),
        valued("--sort"),
        valued("--sortr"),
        flag("--sort-files"),
        flag("--no-sort-files"),
        flag("--trim"),
        flag("--no-trim"),
        flag("--vimgrep"),
        flag("-H --with-filename"),
        flag("-I --no-filename").to(Effect::NotRows),
        flag("-c --count").to(Effect::NotRows),
        flag("--count-matches").to(Effect::NotRows),
        flag("-l --files-with-matches").to(Effect::Paths),
        flag("--files-without-match").to(Effect::Paths),
        // Search results, which delta reads exactly; rg ignores it with -l, --files or -c.
        flag("--json"),
        flag("--no-json"),
        flag("--debug").to(Effect::NotRows),
        flag("--no-ignore-messages"),
        flag("--ignore-messages"),
        flag("--no-messages"),
        flag("--messages"),
        flag("--stats").to(Effect::NotRows),
        flag("--no-stats"),
        flag("--trace").to(Effect::NotRows),
        flag(FILES).to(Effect::Paths),
        valued("--generate").to(Effect::NotRows),
        flag("--no-config"),
        flag("--pcre2-version").to(Effect::NotRows),
        flag("--type-list").to(Effect::NotRows),
        flag("-V --version").to(Effect::NotRows),
    ],
};

pub(super) fn model(argv: &[String]) -> Result<Model, String> {
    let parsed = parse(&RG, argv, 1)?;
    if parsed.has(FILES) {
        return Ok(parsed.model(Output::Paths));
    }
    Ok(parsed.searching(Output::Matches).0)
}

#[cfg(test)]
mod tests {
    use super::super::tests::{assert_knows, err, help, long_options, ok, printing};
    use super::*;

    fn matches(pattern: usize) -> Model {
        printing(Output::Matches, Some(pattern))
    }

    #[test]
    fn the_pattern_is_the_first_positional() {
        assert_eq!(ok("rg foo src"), matches(1));
        assert_eq!(ok("rg -i foo"), matches(2));
        assert_eq!(ok("rg foo -i"), matches(1));
        assert_eq!(ok("rg -A 3 foo"), matches(3));
        assert_eq!(ok("rg -A3 foo"), matches(2));
        assert_eq!(ok("rg -g '*.rs' foo"), matches(3));
        assert_eq!(ok("rg -- -foo"), matches(2));
        assert_eq!(ok("rg -inA3 foo"), matches(2));
    }

    #[test]
    fn the_pattern_is_the_first_regexp() {
        assert_eq!(ok("rg -e foo -e bar"), matches(2));
        assert_eq!(ok("rg -efoo"), printing(Output::Matches, Some(1)));
        assert_eq!(ok("rg -iefoo"), printing(Output::Matches, Some(1)));
        assert_eq!(ok("rg --regexp=foo"), printing(Output::Matches, Some(1)));
        assert_eq!(ok("rg --regexp foo src"), matches(2));
    }

    #[test]
    fn patterns_from_a_file_leave_no_pattern() {
        assert_eq!(ok("rg -f pats.txt"), printing(Output::Matches, None));
        assert_eq!(ok("rg -f pats.txt src"), printing(Output::Matches, None));
    }

    #[test]
    fn some_options_print_paths() {
        assert_eq!(ok("rg -l foo"), printing(Output::Paths, Some(2)));
        assert_eq!(
            ok("rg --files-without-match foo"),
            printing(Output::Paths, Some(2))
        );
        assert_eq!(ok("rg --files"), printing(Output::Paths, None));
        assert_eq!(ok("rg --files src"), printing(Output::Paths, None));
    }

    /// rg's JSON is search results, which delta reads exactly; with -l, --files or -c, rg
    /// ignores --json and prints those.
    #[test]
    fn json_changes_nothing_about_what_is_printed() {
        assert_eq!(ok("rg --json foo"), matches(2));
        assert_eq!(ok("rg --json -l foo"), printing(Output::Paths, Some(3)));
        assert_eq!(ok("rg -l --json foo"), printing(Output::Paths, Some(3)));
        assert_eq!(ok("rg --json -c foo").output, Output::NotRows);
    }

    #[test]
    fn some_options_print_no_rows() {
        for command in [
            "rg -c foo",
            "rg --count-matches foo",
            "rg -h",
            "rg --help",
            "rg -V",
            "rg --type-list",
            "rg --pcre2-version",
            "rg -q foo",
            "rg --stats foo",
            "rg -I foo",
            "rg -0 foo",
            "rg --null foo",
            "rg --generate man",
            "rg --debug foo",
            "rg --trace foo",
            "rg --heading foo",
            "rg -l -c foo",
        ] {
            assert_eq!(ok(command).output, Output::NotRows, "{command}");
        }
    }

    #[test]
    fn a_preprocessor_runs_commands() {
        assert_eq!(
            ok("rg --pre pdftotext foo").side_effect,
            Some(super::super::SideEffect {
                program: "rg".to_owned(),
                option: "--pre".to_owned(),
                changes_files: false
            })
        );
        assert_eq!(ok("rg foo").side_effect, None);
    }

    /// An option the model doesn't know is taken as a flag: the rest of the command line is read
    /// as it would be without it.
    #[test]
    fn an_unknown_option_is_taken_as_a_flag() {
        assert_eq!(ok("rg --frob foo").pattern, Some(2));
        assert_eq!(ok("rg -ik foo").pattern, Some(2));
        assert_eq!(ok("rg --frob=x foo").pattern, Some(2));
    }

    #[test]
    fn an_option_missing_its_value_is_an_error() {
        assert_eq!(err("rg -A"), "rg's -A needs a value");
    }

    /// Every long option `rg --help` mentions is in the table, but for find's `--print0`,
    /// mentioned in the help of `--null`.
    #[test]
    fn the_table_has_every_option_of_the_rg_installed() {
        let Some(help) = help("rg", &["--help"]) else {
            return;
        };
        let options: Vec<String> = long_options(&help)
            .into_iter()
            .filter(|o| o != "--print0")
            .collect();
        assert!(options.len() > 100, "{help}");
        assert_knows(&RG, &options);
    }
}
