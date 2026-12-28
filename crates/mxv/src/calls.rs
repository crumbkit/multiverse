//! The commands of mxv that the text of a result, a warning or a table's cell
//! names.
//!
//! A listing holds its next steps as typed steps ([`crate::next`]). Any other
//! result has no place for one, so its text names the command. This module
//! renders each command from a [`Call`] against mxv's command tree, so the
//! text names no command that the tree lacks and quotes each value for a
//! shell. A command that can lose work goes through [`left_to_person`], which leaves
//! it to a person and says what goes.

use std::cell::RefCell;

use clap::CommandFactory as _;
use crumbkit::{Call, CallTarget, RenderCall as _};

use crate::cli::Cli;
use crate::command;

#[cfg(test)]
mod tests;

thread_local! {
    /// mxv's command tree, which each call renders against. A run builds it
    /// once, when it first names a command.
    static TREE: RefCell<clap::Command> = RefCell::new(Cli::command());
}

/// Returns `mxv archive` of the workspace `name`.
pub(crate) fn archive(name: &str) -> Call {
    Call::new(&["archive"]).value("workspace", name)
}

/// Returns `mxv list` of every archive.
pub(crate) fn list_archived() -> Call {
    Call::new(&["list"]).flag("archived").flag("all")
}

/// Returns `mxv restore` of the archive `name`.
pub(crate) fn restore(name: &str) -> Call {
    Call::new(&["restore"]).value("name", name)
}

/// Returns `mxv repair` of the records of `name`.
pub(crate) fn repair(name: &str) -> Call {
    Call::new(&["repair"]).value("name", name)
}

/// Returns `mxv remove` of the workspace `name`.
pub(crate) fn remove(name: &str) -> Call {
    Call::new(&["remove"]).value("name", name)
}

/// Returns `call` with `--dry-run`, which changes nothing.
pub(crate) fn dry_run(call: Call) -> Call {
    call.flag(crate::failures::add::DRY_RUN)
}

/// Returns the command line of `call`, or `None` when a value of it holds a
/// character that no command line prints, as [`command::line`] does. A call
/// that the tree lacks is a defect of mxv, which a debug build stops at.
fn printed(call: &Call) -> Option<String> {
    let rendered = TREE.with_borrow_mut(|tree| call.render(tree));
    debug_assert!(rendered.is_ok(), "{rendered:?}");
    rendered.ok().filter(|line| plain(line))
}

/// Reports whether `text` holds no character that a command line between
/// backticks cannot print.
pub(crate) fn plain(text: &str) -> bool {
    crumbkit::escaped(text) == text && multiverse::printable(text) == text && !text.contains('`')
}

/// Reports whether a command line can print every value of `call`.
pub(crate) fn prints(call: &Call) -> bool {
    printed(call).is_some()
}

/// Returns the command line of `call` for a field or a cell of a table. When
/// a value cannot print, it is the command without its values.
pub(crate) fn line(call: &Call) -> String {
    printed(call).unwrap_or_else(|| match call.target() {
        CallTarget::Command { path, .. } => format!("mxv {}", path.join(" ")),
        CallTarget::Typed(words) => format!("mxv {}", words.first().map_or("", String::as_str)),
        CallTarget::Help(_) | _ => "mxv".to_owned(),
    })
}

/// Returns the command line of `call` between backticks, for a sentence.
pub(crate) fn ticked(call: &Call) -> String {
    command::pasted(Some(line(call)), "")
}

/// Returns the clause that leaves `call` to a person, because the command
/// deletes `goes`. The text before it names what an agent can run.
pub(crate) fn left_to_person(call: &Call, goes: &str) -> String {
    format!(
        "let a person run {}, because the command deletes {goes}",
        ticked(call)
    )
}
