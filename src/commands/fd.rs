//! fd (`fdfind` on Debian). It prints paths. Its first positional argument is its pattern, and
//! the rest are paths to search. `-x` and `-X` take the rest of the command line, up to a `;`,
//! as a command to run. With `-C`/`--base-directory` it runs in that directory, so its paths
//! are relative to it.

use super::{Effect, Model, Output, Program, flag, optional, parse, valued};

pub(super) const FD: Program = Program {
    name: "fd",
    abbreviations: false,
    operators: &[],
    shared: &[],
    options: &[
        flag("-H --hidden"),
        flag("--no-hidden"),
        flag("-I --no-ignore"),
        flag("--ignore"),
        flag("--no-ignore-vcs"),
        flag("--ignore-vcs"),
        flag("--no-require-git"),
        flag("--require-git"),
        flag("--no-ignore-parent"),
        flag("--no-global-ignore-file"),
        flag("-u --unrestricted"),
        flag("-s --case-sensitive"),
        flag("-i --ignore-case"),
        flag("-g --glob"),
        flag("--regex"),
        flag("-F --fixed-strings"),
        valued("--and"),
        flag("-a --absolute-path"),
        flag("--relative-path"),
        flag("-l --list-details").to(Effect::NotRows),
        flag("-L --follow"),
        flag("--no-follow"),
        flag("-p --full-path"),
        flag("-0 --print0").to(Effect::NotRows),
        valued("-d --max-depth --maxdepth"),
        valued("--min-depth"),
        valued("--exact-depth"),
        valued("-E --exclude"),
        flag("--prune"),
        valued("-t --type"),
        valued("-e --extension"),
        valued("-S --size"),
        valued("--changed-within --change-newer-than --newer --changed-after"),
        valued("--changed-before --change-older-than --older"),
        valued("-o --owner"),
        valued("--format").to(Effect::NotRows),
        flag("-x --exec").to(Effect::Command),
        flag("-X --exec-batch").to(Effect::Command),
        valued("--batch-size"),
        valued("--ignore-file"),
        valued("-c --color"),
        optional("--hyperlink"),
        valued("--ignore-contain"),
        valued("-j --threads"),
        valued("--max-results"),
        flag("-1"),
        flag("-q --quiet --has-results").to(Effect::NotRows),
        flag("--show-errors"),
        valued("-C --base-directory"),
        valued("--path-separator"),
        valued("--search-path"),
        optional("--strip-cwd-prefix"),
        flag("--one-file-system --mount --xdev"),
        optional("--gen-completions").to(Effect::NotRows),
        flag("-h --help").to(Effect::NotRows),
        flag("-V --version").to(Effect::NotRows),
    ],
};

pub(super) fn model(argv: &[String]) -> Result<Model, String> {
    let parsed = parse(&FD, argv, 1)?;
    Ok(Model {
        pattern: parsed.positionals.first().copied(),
        base: parsed.value("-C").map(str::to_owned),
        ..parsed.model(Output::Paths)
    })
}

#[cfg(test)]
mod tests {
    use super::super::SideEffect;
    use super::super::tests::{assert_knows, help, long_options, ok, printing};
    use super::*;

    #[test]
    fn the_pattern_is_the_first_positional() {
        assert_eq!(ok("fd foo"), printing(Output::Paths, Some(1)));
        assert_eq!(ok("fd -e rs foo src"), printing(Output::Paths, Some(3)));
        assert_eq!(ok("fd"), printing(Output::Paths, None));
        assert_eq!(ok("fdfind -H foo"), printing(Output::Paths, Some(2)));
        assert_eq!(ok("fd -tf -- -foo"), printing(Output::Paths, Some(3)));
    }

    /// A side effect of fd's, running `option`.
    fn running(option: &str) -> Option<SideEffect> {
        Some(SideEffect {
            program: "fd".to_owned(),
            option: option.to_owned(),
            changes_files: false,
        })
    }

    #[test]
    fn exec_runs_commands() {
        assert_eq!(
            ok("fd -x rm"),
            Model {
                side_effect: running("-x"),
                ..printing(Output::Paths, None)
            }
        );
        assert_eq!(
            ok("fd foo -X rm -f"),
            Model {
                side_effect: running("-X"),
                ..printing(Output::Paths, Some(1))
            }
        );
        let model = ok("fd --exec rm {} ; -e rs foo");
        assert_eq!(model.side_effect, running("--exec"));
        assert_eq!(model.pattern, Some(7));
    }

    #[test]
    fn a_base_directory_is_where_paths_start() {
        assert_eq!(
            ok("fd -C src foo"),
            Model {
                base: Some("src".to_owned()),
                ..printing(Output::Paths, Some(3))
            }
        );
    }

    #[test]
    fn some_options_print_no_rows() {
        for command in [
            "fd -l",
            "fd -0",
            "fd --print0",
            "fd -h",
            "fd --help",
            "fd -V",
            "fd --gen-completions",
            "fd --format {/}",
            "fd -q foo",
        ] {
            assert_eq!(ok(command).output, Output::NotRows, "{command}");
        }
    }

    /// An option the model doesn't know is taken as a flag: the rest of the command line is read
    /// as it would be without it.
    #[test]
    fn an_unknown_option_is_taken_as_a_flag() {
        assert_eq!(ok("fd --frob foo").pattern, Some(2));
        assert_eq!(ok("fd -Hk foo").pattern, Some(2));
        assert_eq!(ok("fd --frob=x foo").pattern, Some(2));
    }

    #[test]
    fn the_table_has_every_option_of_the_fd_installed() {
        let Some(help) = help("fd", &["--help"]) else {
            return;
        };
        let options = long_options(&help);
        assert!(options.len() > 40, "{help}");
        assert_knows(&FD, &options);
    }
}
