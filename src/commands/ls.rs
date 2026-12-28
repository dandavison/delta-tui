//! ls, GNU's and BSD's. Run by the finder, its output is not a terminal, so it prints one name
//! per line. With one operand its names are relative to that operand, which the model gives as
//! the base: the model cannot tell whether the operand is a directory, and if it is a file ls
//! prints it as given, so the finder must check that the base is a directory before using it.
//! With `-d` ls prints its operands as given. With two or more operands it prints a `dir:`
//! heading above each directory's names.
//!
//! Options are read anywhere, as GNU's ls reads them; BSD's takes a word after an operand as
//! another operand. Colors and hyperlinks are escape sequences, which the finder strips from
//! rows, so they print paths.
//!
//! Where the two differ: `-D` is GNU's `--dired`, printing more than names, and BSD's date
//! format for `-l`, so it is taken as printing no rows. `-I`, `-T` and `-w` take a value, as
//! GNU's do; BSD's take none. `-B` and `-G` print names on both.

use super::{Effect, Model, Output, Program, flag, optional, parse, valued};

pub(super) const LS: Program = Program {
    name: "ls",
    abbreviations: true,
    operators: &[],
    shared: &[],
    options: &[
        flag("-a --all"),
        flag("-A --almost-all"),
        flag("--author"),
        flag("-b --escape").to(Effect::NotRows),
        valued("--block-size"),
        flag("-B --ignore-backups"),
        flag("-c"),
        flag("-C").to(Effect::NotRows),
        optional("--color --colour"),
        flag("-d --directory"),
        flag("-D --dired").to(Effect::NotRows),
        flag("-f"),
        optional("-F --classify").to(Effect::NotRows),
        flag("--file-type").to(Effect::NotRows),
        valued("--format"),
        flag("--full-time").to(Effect::NotRows),
        flag("-g").to(Effect::NotRows),
        flag("--group-directories-first"),
        flag("-G --no-group"),
        flag("-h --human-readable"),
        flag("--si"),
        flag("-H --dereference-command-line"),
        flag("--dereference-command-line-symlink-to-dir"),
        valued("--hide"),
        optional("--hyperlink"),
        valued("--indicator-style"),
        flag("-i --inode").to(Effect::NotRows),
        valued("-I --ignore"),
        flag("-k --kibibytes"),
        // --long is uutils' own.
        flag("-l --long").to(Effect::NotRows),
        flag("-L --dereference"),
        flag("-m").to(Effect::NotRows),
        flag("-n --numeric-uid-gid").to(Effect::NotRows),
        flag("-N --literal"),
        flag("-o").to(Effect::NotRows),
        flag("-p"),
        flag("-q --hide-control-chars"),
        flag("--show-control-chars"),
        flag("-Q --quote-name").to(Effect::NotRows),
        valued("--quoting-style"),
        flag("-r --reverse"),
        flag("-R --recursive").to(Effect::NotRows),
        flag("-s --size").to(Effect::NotRows),
        flag("-S"),
        valued("--sort"),
        valued("--time"),
        valued("--time-style"),
        flag("-t"),
        valued("-T --tabsize"),
        flag("-u"),
        flag("-U"),
        flag("-v"),
        valued("-w --width"),
        flag("-x").to(Effect::NotRows),
        flag("-X"),
        flag("-Z --context").to(Effect::NotRows),
        flag("--zero").to(Effect::NotRows),
        flag("-1"),
        flag("--help").to(Effect::NotRows),
        flag("--version").to(Effect::NotRows),
        // BSD's own, all but -W about the long listing.
        flag("-@"),
        flag("-O"),
        flag("-P"),
        flag("-W"),
        flag("-e"),
        flag("-y"),
        flag("-%"),
        flag("-,"),
        // Cygwin's own, which Git for Windows has: still a path a row.
        flag("--append-exe"),
    ],
};

pub(super) fn model(argv: &[String]) -> Result<Model, String> {
    let parsed = parse(&LS, argv, 1)?;
    let mut model = parsed.model(Output::Paths);
    let one_per_line = [
        ("--format", &["single-column"][..]),
        ("--indicator-style", &["none", "slash"]),
        ("--quoting-style", &["literal"]),
    ];
    if one_per_line
        .iter()
        .any(|(option, names)| parsed.value(option).is_some_and(|v| !names.contains(&v)))
    {
        model.output = Output::NotRows;
    }
    match parsed.positionals[..] {
        [] => {}
        [operand] if !parsed.has("-d") && argv[operand] != "." => {
            model.base = Some(argv[operand].clone());
        }
        [_] => {}
        _ if parsed.has("-d") => {}
        _ => model.output = Output::NotRows,
    }
    Ok(model)
}

#[cfg(test)]
mod tests {
    use super::super::tests::{assert_knows, help, long_options, ok, printing};
    use super::*;

    #[test]
    fn it_prints_paths() {
        for command in [
            "ls",
            "ls .",
            "ls -1aA",
            "ls -p",
            "ls -G",
            "ls --color=always",
            "ls -t -r",
            "ls -I '*.o'",
            "ls --format=single-column",
            "ls -d a b",
        ] {
            assert_eq!(ok(command), printing(Output::Paths, None), "{command}");
        }
    }

    #[test]
    fn one_operand_is_the_base() {
        assert_eq!(
            ok("ls src"),
            Model {
                base: Some("src".to_owned()),
                ..printing(Output::Paths, None)
            }
        );
        assert_eq!(ok("ls -a src").base, Some("src".to_owned()));
        assert_eq!(ok("ls -d src").base, None);
    }

    #[test]
    fn some_options_print_no_rows() {
        for command in [
            "ls -l",
            "ls -la src",
            "ls -R",
            "ls -C",
            "ls -x",
            "ls -m",
            "ls -F",
            "ls --classify",
            "ls -s",
            "ls -i",
            "ls -n",
            "ls -o",
            "ls -g",
            "ls -Q",
            "ls -b",
            "ls -D",
            "ls --zero",
            "ls --format=long",
            "ls --format=commas",
            "ls --indicator-style=classify",
            "ls --quoting-style=shell",
            "ls --help",
            "ls a b",
        ] {
            assert_eq!(ok(command).output, Output::NotRows, "{command}");
        }
    }

    /// An option the model doesn't know is taken as a flag: the rest of the command line is read
    /// as it would be without it.
    #[test]
    fn an_unknown_option_is_taken_as_a_flag() {
        assert_eq!(ok("ls -j").output, Output::Paths);
        assert_eq!(ok("ls --frob").output, Output::Paths);
    }

    /// GNU ls's help lists every option, as uutils' (Ubuntu's since 25.10) does; BSD ls has no
    /// `--help`, and prints its usage line.
    #[test]
    fn the_table_has_every_option_of_the_ls_installed() {
        let Some(help) = help("ls", &["--help"]) else {
            return;
        };
        let mut options = long_options(&help);
        if let Some(usage) = help.split("usage: ls [-").nth(1) {
            let shorts = usage.split(']').next().unwrap();
            options.extend(shorts.chars().map(|c| format!("-{c}")));
        } else {
            assert!(help.contains("Usage: ls [OPTION]... [FILE]..."), "{help}");
        }
        assert!(options.len() > 5, "{help}");
        assert_knows(&LS, &options);
    }
}
