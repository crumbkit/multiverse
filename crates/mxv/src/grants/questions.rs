//! The question that `mxv up`, `mxv restart` and `mxv run` ask about one set of
//! repositories, and the one that `mxv grant` asks about many.
//!
//! The question names only what a yes grants, in one line each, and gives the
//! number of the routine permissions beside it. When it does not fit the person's
//! screen, mxv prints every detail first and ends with a summary that fits, so
//! nothing is asked that was not printed.

use multiverse::in_quotes;

use super::entries::Entries;
use super::units::Units;
use super::waiting::{Skipped, Waiting};
use super::waits::Waits;
use super::{and_list, details, named_apart};
use crate::question::Question;
use crate::question::ending::{self, Screen};

/// Returns the question that asks a person to grant what the units of `waits`
/// ask for. It names no value and shows no hash.
pub(crate) fn question(screen: Screen, waits: &Waits) -> Question {
    asking(screen, &[], std::slice::from_ref(waits))
}

/// Returns the question that asks a person to grant everything that
/// `waiting` lists, after a line for each workspace left out. It names no value
/// and shows no hash.
pub(super) fn batch_question(screen: Screen, waiting: &Waiting) -> Question {
    asking(screen, &waiting.skipped, &waiting.repositories)
}

/// Returns the question about `repositories`, after the lines of `skipped`.
fn asking(screen: Screen, skipped: &[Skipped], repositories: &[Waits]) -> Question {
    let skipped: String = skipped
        .iter()
        .map(|skipped| format!("{}\n", skipped.line()))
        .collect();
    let entries = Entries::of(repositories);
    let name = |shown: &dyn Fn(&str) -> String| match repositories {
        [one] => Some(shown(one.repository())),
        _ => None,
    };
    let whole = name(&|name| in_quotes(name));
    let mut short = format!(
        "{skipped}{}\n\n",
        heading(screen, whole.as_deref(), repositories.len(), ":")
    );
    for (waits, lines) in repositories.iter().zip(&entries.lines) {
        let indent = if whole.is_some() {
            "  "
        } else {
            short.push_str(&format!(
                "  {}, for {}\n",
                named_apart(waits.grants(), repositories.iter().map(Waits::grants)),
                and_list(&waits.workspaces)
            ));
            "    "
        };
        for line in lines {
            short.push_str(&format!("{indent}{line}\n"));
        }
    }
    let routine: usize = repositories
        .iter()
        .map(|waits| waits.routine().count())
        .sum();
    short.push('\n');
    short.push_str(&last(screen, whole.as_deref(), routine, true));
    let details = details::of_all(repositories);
    if ending::fits(screen, &short) {
        return Question {
            detailed: Some(format!("{details}\n\n{short}")),
            text: short,
        };
    }
    let units = Units::of(repositories);
    let brief = name(&ending::brief);
    let end = |shown: usize| {
        format!(
            "{}\n{}\n\n{}",
            heading(screen, brief.as_deref(), repositories.len(), ". In short:"),
            units.summary(screen, &entries, shown),
            last(screen, brief.as_deref(), routine, false)
        )
    };
    let mut shown = units.most();
    while shown > 0 && !ending::fits(screen, &end(shown)) {
        shown = shown.saturating_sub(1);
    }
    let text = format!("{skipped}{details}\n\n{}", end(shown));
    // The details stand in the text itself, so `d` prints it once more.
    Question {
        detailed: Some(text.clone()),
        text,
    }
}

/// Returns the first words of the question, broken between words at `screen`: the
/// one repository `name`, or the number `count` of the repositories, and then
/// `end`.
fn heading(screen: Screen, name: Option<&str>, count: usize, end: &str) -> String {
    let words = match name {
        Some(name) => format!("{name} asks for access that leaves its workspace{end}"),
        None => {
            format!("{count} repositories ask for access that leaves their workspaces{end}")
        }
    };
    ending::wrapped(screen, &words, "")
}

/// Returns the last lines of the question: the number `routine` of permissions
/// that need no yes, unless there are none, what a yes to the one repository
/// `name`, or to each of several, covers, the offer of the `details`, and the
/// words that ask.
fn last(screen: Screen, name: Option<&str>, routine: usize, details: bool) -> String {
    let inside = if name.is_some() {
        "workspace"
    } else {
        "workspaces"
    };
    let count = match routine {
        0 => String::new(),
        1 => format!("1 routine permission inside the {inside} needs no yes."),
        count => format!("{count} routine permissions inside the {inside} need no yes."),
    };
    let (covers, asks) = match name {
        Some(name) => (
            format!("A yes covers every workspace of {name}, later ones too."),
            "Grant this?",
        ),
        None => (
            "A yes covers every workspace of each repository, later ones too.".to_owned(),
            "Grant all of this?",
        ),
    };
    let offer = "Type d for details.";
    let one = format!("{covers} {offer}");
    let mut lines = vec![count];
    if details && ending::on_one_row(screen, &one) {
        lines.push(one);
    } else {
        lines.push(covers);
        lines.extend(details.then(|| offer.to_owned()));
    }
    lines.push(asks.to_owned());
    let lines = lines.iter().filter(|line| !line.is_empty());
    let lines: Vec<String> = lines
        .map(|line| ending::wrapped(screen, line, ""))
        .collect();
    lines.join("\n")
}
