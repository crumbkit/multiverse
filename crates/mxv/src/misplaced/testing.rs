//! The steps of a refused line, for the check that an agent loses nothing by
//! running one.

use std::ffi::OsString;
use std::path::Path;

use clap::CommandFactory as _;
use crumbkit::Call;

use super::{Places, offer_for};
use crate::cli::Cli;

/// Returns the calls that the refusal of `line` offers, whose first word after
/// `mxv` is the command's name, with the workspace records in `records` and no
/// mirror.
pub(crate) fn calls(line: &str, records: &Path) -> Vec<Call> {
    let words: Vec<OsString> = line.split(' ').skip(1).map(OsString::from).collect();
    let mut tree = Cli::command();
    tree.build();
    let command = tree.find_subcommand(&words[0]).unwrap();
    let places = Places {
        records: records.to_path_buf(),
        mirrors: records.join("none"),
    };
    offer_for(command, &words, &places).map_or_else(Vec::new, |offer| offer.calls)
}
