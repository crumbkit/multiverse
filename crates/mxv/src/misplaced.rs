//! The steps of a refusal of a repository's or a workspace's name in the wrong
//! place: the caller's command with the name in the right place.
//!
//! clap refuses the extra word of `mxv new NAME WORD`, `mxv status WORD` and
//! `mxv archive WORD`, and crumbkit asks [`steps`] and [`hint`] for the steps
//! of that refusal. `mxv new` and `mxv add` refuse a `--repo WORD` that names
//! no repository themselves, and [`value`] gives that refusal its steps. A
//! line that can mean something else, and a lookup that fails, leave each
//! refusal as it was.

use std::cell::RefCell;
use std::ffi::OsString;
use std::path::PathBuf;

use clap::Command;
use clap::error::ErrorKind;
use crumbkit::Call;
use crumbkit::tool::RefusalContext;

use crate::environment::Environment;

mod repository;
#[cfg(test)]
pub(crate) mod testing;
pub(crate) mod value;
mod workspace;

/// Where the lookups read.
#[derive(Clone, Debug)]
struct Places {
    /// The directory of the workspace records.
    records: PathBuf,
    /// The directory of the mirrors.
    mirrors: PathBuf,
}

impl Places {
    /// Returns the directories that `environment` names, or `None` without a
    /// home directory.
    fn of(environment: &Environment) -> Option<Self> {
        Some(Self {
            records: environment.records().ok()?,
            mirrors: environment.mirrors().ok()?,
        })
    }
}

thread_local! {
    /// The directories of this run, because crumbkit passes a refusal's
    /// function no environment.
    static PLACES: RefCell<Option<Places>> = const { RefCell::new(None) };
}

/// Keeps the directories of `environment` for a refusal of the command line,
/// which crumbkit's parser prints before it returns.
pub(crate) fn remember(environment: &Environment) {
    PLACES.set(Places::of(environment));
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
    let places = PLACES.with_borrow(Clone::clone)?;
    offer_for(context.command(), context.words(), &places)
}

/// Returns the steps of the refusal of an extra word of `command` among
/// `words`, the words after `mxv`, where the lookups read `places`.
fn offer_for(command: &Command, words: &[OsString], places: &Places) -> Option<Offer> {
    let line = Line::read(command, words)?;
    let offer = match command.get_name() {
        "new" => repository::after_the_name(&line, &places.mirrors)?,
        _ => workspace::bare(&line, places)?.into(),
    };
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
