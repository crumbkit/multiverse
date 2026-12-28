//! The steps of a refused line, for the check that an agent loses nothing by
//! running one.

use std::ffi::OsString;
use std::path::Path;

use clap::CommandFactory as _;
use crumbkit::Call;

use super::offer_for;
use crate::cli::Cli;

/// Returns the calls that the refusal of `line` offers, whose first word after
/// `mxv` is the command's name, with no mirror below `empty`.
pub(crate) fn calls(line: &str, empty: &Path) -> Vec<Call> {
    let words: Vec<OsString> = line.split(' ').skip(1).map(OsString::from).collect();
    let mut tree = Cli::command();
    tree.build();
    let command = tree.find_subcommand(&words[0]).unwrap();
    offer_for(command, &words, &empty.join("none")).map_or_else(Vec::new, |offer| offer.calls)
}
