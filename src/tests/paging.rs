use crate::cli::{Args, Commands};
use crate::pages;

/// As delta does, gitu reads a patch when one is piped to it, as git pipes one
/// to its pager.
#[test]
fn piped_input_is_paged() {
    assert!(pages(&Args::default(), false));
}

#[test]
fn input_from_the_terminal_opens_the_status_view() {
    assert!(!pages(&Args::default(), true));
}

/// git runs its sequence editor with whatever stdin it was given, which need
/// not be the terminal.
#[test]
fn a_subcommand_runs_whatever_its_input() {
    let args = Args {
        command: Some(Commands::Show {
            reference: "HEAD".to_owned(),
        }),
        ..Default::default()
    };
    assert!(!pages(&args, false));
}

/// `delta tui -- <command>` runs the command, whatever its input.
#[test]
fn a_command_after_dashes_runs_whatever_its_input() {
    let args = Args {
        search: vec!["sh".to_owned()],
        ..Default::default()
    };
    assert!(!pages(&args, false));
}

/// A search command runs outside a git repository too; the status screen needs one.
#[test]
fn only_a_search_command_or_paging_runs_outside_a_repository() {
    let grep = Args {
        command: Some(Commands::Grep {
            args: vec!["-rn".to_owned(), "foo".to_owned()],
        }),
        ..Default::default()
    };
    let dashes = Args {
        search: vec!["sh".to_owned()],
        ..Default::default()
    };
    assert!(!crate::needs_repository(&grep, false));
    assert!(!crate::needs_repository(&dashes, false));
    assert!(!crate::needs_repository(&Args::default(), true));
    assert!(crate::needs_repository(&Args::default(), false));
}
