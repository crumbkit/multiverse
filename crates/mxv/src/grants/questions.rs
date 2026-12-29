//! The question that `mxv up`, `mxv restart`, `mxv run` and `mxv grant` ask
//! about the repositories that wait.
//!
//! The question names only what a yes grants, in one line each, and gives the
//! number of the routine permissions beside it. When it does not fit the person's
//! screen, mxv prints every detail first and ends with a summary that fits, so
//! nothing is asked that was not printed.

use multiverse::in_quotes;

use super::entries::Entries;
use super::skipped::Skipped;
use super::units::Units;
use super::waiting::Waiting;
use super::waits::Waits;
use super::{and_list, counts, details, named_apart};
use crate::question::Question;
use crate::question::ending::{self, Screen};

/// Returns the question that asks a person to grant what the units and tasks of
/// `repositories` ask for. It names no value and shows no hash.
pub(crate) fn question(screen: Screen, repositories: &[Waits]) -> Question {
    asking(screen, &[], repositories)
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
    let whole: Shown<'_> = &|name| in_quotes(name);
    let mut short = format!("{skipped}{}\n\n", heading(screen, repositories, whole, ":"));
    for (waits, lines) in repositories.iter().zip(&entries.lines) {
        let indent = if repositories.len() == 1 {
            "  "
        } else {
            let name = named_apart(waits.grants(), repositories.iter().map(Waits::grants));
            short.push_str(&if waits.is_workspace() {
                format!("  {name}\n")
            } else {
                format!("  {name}, for {}\n", and_list(&waits.workspaces))
            });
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
    short.push_str(&last(screen, repositories, whole, routine, true));
    let details = details::of_all(repositories);
    if ending::fits(screen, &short) {
        return Question {
            detailed: Some(format!("{details}\n\n{short}")),
            text: short,
        };
    }
    let units = Units::of(repositories);
    let brief: Shown<'_> = &ending::brief;
    let end = |shown: usize| {
        format!(
            "{}\n{}\n\n{}",
            heading(screen, repositories, brief, ". In short:"),
            units.summary(screen, &entries, shown),
            last(screen, repositories, brief, routine, false)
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

/// How a line shows a name: whole, or its start and its end.
type Shown<'a> = &'a dyn Fn(&str) -> String;

/// Returns the first words of the question about `repositories`, broken between
/// words at `screen`: the name of the only one as `shown` gives it, or how many
/// there are, and then `end`.
fn heading(screen: Screen, repositories: &[Waits], shown: Shown<'_>, end: &str) -> String {
    let words = match repositories {
        [one] if one.is_workspace() => format!(
            "The workspace {} asks for access that leaves it{end}",
            shown(one.repository())
        ),
        [one] => format!(
            "{} asks for access that leaves its workspace{end}",
            shown(one.repository())
        ),
        all => {
            let own = all.iter().all(Waits::is_workspace);
            let left = if own { "them" } else { "their workspaces" };
            let count = counts(all.iter().map(Waits::is_workspace));
            format!("{count} ask for access that leaves {left}{end}")
        }
    };
    ending::wrapped(screen, &words, "")
}

/// Returns the sentences that say what a yes to `repositories` covers, one for
/// each line, with a name as `shown` gives it.
fn covers(repositories: &[Waits], shown: Shown<'_>) -> Vec<String> {
    match repositories {
        [one] if one.is_workspace() => vec!["A yes covers this workspace only.".to_owned()],
        [one] => vec![format!(
            "A yes covers every workspace that contains {}, later ones too.",
            shown(one.repository())
        )],
        all if all.iter().all(Waits::is_workspace) => {
            vec!["A yes covers these workspaces only.".to_owned()]
        }
        all => {
            let mut lines = vec![
                "A yes covers every workspace that contains one of these repositories, later ones too."
                    .to_owned(),
            ];
            if all.iter().any(Waits::is_workspace) {
                lines.push("For a workspace, it covers that workspace only.".to_owned());
            }
            lines
        }
    }
}

/// Returns the last lines of the question about `repositories`: the number
/// `routine` of permissions that need no yes, unless there are none, what a yes
/// covers, the offer of the `details`, and the words that ask.
fn last(
    screen: Screen,
    repositories: &[Waits],
    shown: Shown<'_>,
    routine: usize,
    details: bool,
) -> String {
    let (inside, asks) = if repositories.len() == 1 {
        ("workspace", "Grant this?")
    } else {
        ("workspaces", "Grant all of this?")
    };
    let mut lines = match routine {
        0 => Vec::new(),
        1 => vec![format!(
            "1 routine permission inside the {inside} needs no yes."
        )],
        count => vec![format!(
            "{count} routine permissions inside the {inside} need no yes."
        )],
    };
    lines.extend(covers(repositories, shown));
    if details {
        let offer = "Type d for details.";
        let one = lines.last().map(|covers| format!("{covers} {offer}"));
        match one {
            Some(one) if ending::on_one_row(screen, &one) => {
                lines.pop();
                lines.push(one);
            }
            _ => lines.push(offer.to_owned()),
        }
    }
    lines.push(asks.to_owned());
    let lines: Vec<String> = lines
        .iter()
        .map(|line| ending::wrapped(screen, line, ""))
        .collect();
    lines.join("\n")
}
