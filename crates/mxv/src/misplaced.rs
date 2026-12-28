//! The words of `mxv new NAME WORD...`, each of which names a repository, and
//! the steps of the refusal of a word that does not.
//!
//! [`words`] looks each word up while clap reads the command line, and the
//! line runs when each names exactly one repository. Otherwise mxv refuses the
//! first word as clap refuses one that no command takes, and crumbkit asks
//! [`steps`] and [`hint`] for the steps of that refusal. `mxv new` and `mxv
//! add` refuse a `--repo WORD` that names no repository themselves, and
//! [`value`] gives that refusal its steps. A line that can mean something else,
//! and a lookup that fails, leave each refusal without a step of its own.

use std::cell::RefCell;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

use clap::Command;
use clap::error::ErrorKind;
use crumbkit::Call;
use crumbkit::tool::RefusalContext;

use crate::environment::Environment;

mod repository;
#[cfg(test)]
pub(crate) mod testing;
pub(crate) mod value;
pub(crate) mod words;

/// Returns the directory of the mirrors that `environment` names, or `None`
/// without a home directory.
fn mirrors(environment: &Environment) -> Option<PathBuf> {
    environment.mirrors().ok()
}

thread_local! {
    /// The directory of the mirrors of this run, because clap and crumbkit pass
    /// the functions that read it no environment.
    static MIRRORS: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
}

/// Keeps the directory of the mirrors of `environment` for the command line,
/// which crumbkit's parser reads, and refuses, before it returns.
pub(crate) fn remember(environment: &Environment) {
    MIRRORS.set(mirrors(environment));
}

/// Returns the calls that the refusal of the command line of `context` offers,
/// the likeliest first.
pub(crate) fn steps(context: &RefusalContext<'_>) -> Vec<Call> {
    offer(context).map_or_else(Vec::new, |offer| offer.calls)
}

/// Returns the sentence that tells the caller to choose one of the calls of
/// [`steps`], or `None` when the first is the one to run.
pub(crate) fn hint(context: &RefusalContext<'_>) -> Option<String> {
    offer(context)?.choose
}

/// The steps of a refusal.
#[derive(Debug)]
struct Offer {
    /// The sentence that comes first when the caller chooses a call.
    choose: Option<String>,
    /// The calls.
    calls: Vec<Call>,
}

impl From<Call> for Offer {
    fn from(call: Call) -> Self {
        Self {
            choose: None,
            calls: vec![call],
        }
    }
}

/// Returns the steps of the refusal of `context`, or `None` when it keeps the
/// steps that crumbkit gives it.
fn offer(context: &RefusalContext<'_>) -> Option<Offer> {
    if context.kind() != ErrorKind::UnknownArgument {
        return None;
    }
    let mirrors = MIRRORS.with_borrow(Clone::clone)?;
    offer_for(context.command(), context.words(), &mirrors)
}

/// Returns the steps of the refusal of a word of `mxv new`, whose clap command
/// is `command`, among `words`, the words after `mxv`, where the lookups read
/// `mirrors`.
fn offer_for(command: &Command, words: &[OsString], mirrors: &Path) -> Option<Offer> {
    let line = Line::read(command, words)?;
    let offer = repository::after_the_name(&line, mirrors)?;
    offer
        .calls
        .iter()
        .all(crate::calls::prints)
        .then_some(offer)
}

/// The words of a refused command line, once each is known to be an option,
/// the value of one, or a bare word.
struct Line<'a> {
    /// The words after `mxv`.
    words: Vec<&'a str>,
    /// The places in `words` of the bare words after the command's name.
    bare: Vec<usize>,
    /// The place of the command's name.
    command: usize,
    /// The clap id of each option that the caller typed.
    options: Vec<&'a str>,
}

impl<'a> Line<'a> {
    /// Returns `words`, those of a line of `command`, or `None` when mxv
    /// cannot tell what one of them is: one that is not UTF-8, a `--`, a short
    /// option, or an option that the command lacks.
    fn read(command: &'a Command, words: &'a [OsString]) -> Option<Self> {
        let typed = words.iter();
        let words: Vec<&str> = typed.map(|word| word.to_str()).collect::<Option<_>>()?;
        let (mut bare, mut options) = (Vec::new(), Vec::new());
        let mut at = 0;
        while let Some(word) = words.get(at) {
            if let Some(long) = word.strip_prefix("--") {
                let (name, value) = match long.split_once('=') {
                    Some((name, value)) => (name, Some(value)),
                    None => (long, None),
                };
                let mut known = command.get_arguments();
                let option = known.find(|option| option.get_long() == Some(name))?;
                options.push(option.get_id().as_str());
                if option.get_action().takes_values() && value.is_none() {
                    at += 1;
                }
            } else if word.starts_with('-') {
                return None;
            } else {
                bare.push(at);
            }
            at += 1;
        }
        // The first bare word is the command's name, which has one word.
        let command = *bare.first()?;
        bare.remove(0);
        Some(Self {
            words,
            bare,
            command,
            options,
        })
    }

    /// Reports whether the caller typed the option with the clap id `id`.
    fn has(&self, id: &str) -> bool {
        self.options.contains(&id)
    }
}
