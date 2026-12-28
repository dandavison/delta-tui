//! git ls-files. It prints paths relative to where it runs, or with `--full-name` relative to
//! the repository's root. The model has no base for `--full-name`: the finder runs commands in
//! the repository's root, where the two are the same, except a command given on the command
//! line in a subdirectory, whose paths under `--full-name` the model gets wrong.

use super::{Effect, Model, Output, Program, flag, optional, parse, valued};

pub(super) const GIT_LS_FILES: Program = Program {
    name: "git ls-files",
    abbreviations: true,
    operators: &[],
    shared: &[],
    options: &[
        flag("-z").to(Effect::NotRows),
        flag("-t").to(Effect::NotRows),
        flag("-v").to(Effect::NotRows),
        flag("-f").to(Effect::NotRows),
        flag("-c --cached"),
        flag("--no-cached"),
        flag("-d --deleted"),
        flag("--no-deleted"),
        flag("-m --modified"),
        flag("--no-modified"),
        flag("-o --others"),
        flag("--no-others"),
        flag("-i --ignored"),
        flag("--no-ignored"),
        flag("-s --stage").to(Effect::NotRows),
        flag("--no-stage"),
        flag("-k --killed"),
        flag("--no-killed"),
        flag("--directory"),
        flag("--no-directory"),
        flag("--eol").to(Effect::NotRows),
        flag("--no-eol"),
        flag("--empty-directory"),
        flag("--no-empty-directory"),
        // Unmerged entries are shown as --stage shows them.
        flag("-u --unmerged").to(Effect::NotRows),
        flag("--no-unmerged"),
        flag("--resolve-undo").to(Effect::NotRows),
        flag("--no-resolve-undo"),
        valued("-x --exclude"),
        valued("-X --exclude-from"),
        valued("--exclude-per-directory"),
        flag("--no-exclude-per-directory"),
        flag("--exclude-standard"),
        flag("--full-name"),
        flag("--recurse-submodules"),
        flag("--no-recurse-submodules"),
        flag("--error-unmatch"),
        flag("--no-error-unmatch"),
        valued("--with-tree"),
        flag("--no-with-tree"),
        optional("--abbrev"),
        flag("--no-abbrev"),
        flag("--debug").to(Effect::NotRows),
        flag("--no-debug"),
        flag("--deduplicate"),
        flag("--no-deduplicate"),
        flag("--sparse"),
        flag("--no-sparse"),
        valued("--format").to(Effect::NotRows),
    ],
};

/// The model of `argv`, whose options start at `start`, after `ls-files`.
pub(super) fn model(argv: &[String], start: usize) -> Result<Model, String> {
    let parsed = parse(&GIT_LS_FILES, argv, start)?;
    Ok(parsed.model(Output::Paths))
}

#[cfg(test)]
mod tests {
    use super::super::tests::{assert_knows, git_options, help, ok, printing};
    use super::*;

    #[test]
    fn it_prints_paths() {
        for command in [
            "git ls-files",
            "git ls-files src",
            "git ls-files --others --exclude-standard",
            "git ls-files --full-name",
            "git -C sub ls-files -x '*.o'",
        ] {
            assert_eq!(ok(command), printing(Output::Paths, None), "{command}");
        }
    }

    #[test]
    fn some_options_print_no_rows() {
        for command in [
            "git ls-files -s",
            "git ls-files --stage",
            "git ls-files -z",
            "git ls-files -t",
            "git ls-files -v",
            "git ls-files -f",
            "git ls-files --debug",
            "git ls-files --eol",
            "git ls-files --format=%(path)",
            "git ls-files -u",
        ] {
            assert_eq!(ok(command).output, Output::NotRows, "{command}");
        }
    }

    /// An option the model doesn't know is taken as a flag: the rest of the command line is read
    /// as it would be without it.
    #[test]
    fn an_unknown_option_is_taken_as_a_flag() {
        assert_eq!(ok("git ls-files --frob").output, Output::Paths);
    }

    #[test]
    fn the_table_has_every_option_of_the_git_installed() {
        let help = help("git", &["ls-files", "-h"]).unwrap();
        let options = git_options(&help);
        assert!(options.len() > 30, "{help}");
        assert_knows(&GIT_LS_FILES, &options);
    }
}
