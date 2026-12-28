//! `delta filter`, the filter at the end of a finder's command line. delta parses its arguments
//! with [`Args`] and runs [`run`].

use std::io::{ErrorKind, Read, Write};
use std::path::Path;

use crate::{Res, error::Error};

/// Print the lines of stdin that a finder's filter keeps, in the order a finder lists them.
/// Terms match as fzf's do: fuzzily, or exactly with `'term`, at the start with `^term`, at the
/// end with `term$`, and `!term` keeps lines without the term. Search results match by their
/// path. A finder's command line ends with this command.
#[derive(Debug, clap::Parser)]
#[command(name = "delta filter", bin_name = "delta filter")]
pub struct Args {
    /// Match each term exactly, and `'term` fuzzily, as `fzf --exact` does.
    #[arg(short, long)]
    pub exact: bool,
    /// The terms, joined by spaces: `\ ` is a space within a term.
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    pub terms: Vec<String>,
}

/// Print the lines of `input`, as a finder in `dir` would read them, that `args`' terms keep, in
/// the order a finder lists them; whether any is kept.
pub fn run(args: &Args, mut input: impl Read, mut output: impl Write, dir: &Path) -> Res<bool> {
    let mut bytes = vec![];
    input
        .read_to_end(&mut bytes)
        .map_err(Error::ReadPipedInput)?;
    let kept = super::list::kept(
        &String::from_utf8_lossy(&bytes),
        &args.terms.join(" "),
        args.exact,
        dir,
    );
    for line in &kept {
        match writeln!(output, "{line}") {
            Ok(()) => {}
            // What reads the output, as `head` does, has stopped reading it.
            Err(error) if error.kind() == ErrorKind::BrokenPipe => break,
            Err(error) => return Err(Error::Term(error)),
        }
    }
    Ok(!kept.is_empty())
}
