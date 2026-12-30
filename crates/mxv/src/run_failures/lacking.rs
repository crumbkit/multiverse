//! The refusal of `mxv up`, `mxv restart` and `mxv exec` for access that no
//! person granted, which [`RunFailure::PermissionsNotGranted`] holds.

use std::fmt;
use std::path::PathBuf;

use super::RunFailure;
use crate::grants::{Waits, and_list, in_quotes};
use crate::processes::before_builds::wanted;
use crate::question::seen;

/// The command that a person runs to grant what units ask for: the `mxv up`
/// or `mxv restart` of the caller.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Start<'a> {
    /// The units that the caller named, or none for all of them.
    pub(crate) units: &'a [String],
    /// Whether the caller ran `mxv restart`.
    pub(crate) restart: bool,
    /// Whether the caller gave `--now`.
    pub(crate) now: bool,
}

/// A repository that asks for access and gets none, or a workspace whose own
/// units do.
#[derive(Clone, Debug)]
pub(crate) struct Asking {
    /// The repository's name, such as its folder, or the workspace's name.
    pub(crate) name: String,
    /// The repository's source directory, or the workspace's stable id.
    pub(crate) paths: Vec<PathBuf>,
    /// Whether it is a workspace.
    pub(crate) workspace: bool,
}

/// Returns `asking` for a sentence: the repositories, each as `named` gives it,
/// and then the workspaces, such as `the repositories "a" and "b" and the
/// workspace "cart"`.
pub(super) fn all_of(asking: &[Asking], named: &dyn Fn(&Asking) -> String) -> String {
    let of = |workspace: bool, one: &str, many: &str| {
        let names: Vec<String> = asking
            .iter()
            .filter(|asking| asking.workspace == workspace)
            .map(named)
            .collect();
        match names.len() {
            0 => None,
            1 => Some(format!("the {one} {}", and_list(&names))),
            _ => Some(format!("the {many} {}", and_list(&names))),
        }
    };
    let words = [
        of(false, "repository", "repositories"),
        of(true, "workspace", "workspaces"),
    ];
    let words: Vec<String> = words.into_iter().flatten().collect();
    words.join(" and ")
}

/// What the units of a refused command need and no person granted. When several
/// repositories ask, each text starts with the name of its own.
#[derive(Debug)]
pub(crate) struct Lacking {
    /// One short line for each thing that no person granted, as the question
    /// prints them, which the message holds.
    pub(crate) lines: Vec<String>,
    /// One sentence for each unit that asks for more permissions, in plain
    /// words.
    pub(crate) asks: Vec<String>,
    /// One text for each secret of the same units that no person approved
    /// either, with the unit, the variable and where the value comes from.
    pub(crate) secrets: Vec<String>,
}

impl RunFailure {
    /// Returns the failure of the workspace `workspace`, whose units wait for
    /// the permissions and secrets of `waits`, by repository, which no person
    /// granted.
    /// `declined` says that
    /// a person at a terminal answered something other than yes, and
    /// `start` is the command that asks again. The person who declined read the
    /// secrets in the question, so the failure names none then.
    pub(crate) fn not_granted(
        workspace: &str,
        waits: &[Waits],
        declined: bool,
        start: Start<'_>,
    ) -> Self {
        let several = waits.len() > 1;
        let texts = |of: &dyn Fn(&Waits) -> Vec<String>| -> Vec<String> {
            let all = waits.iter().flat_map(|one| {
                let whose = if several {
                    format!("for {}, ", one.named_among(waits))
                } else {
                    String::new()
                };
                let texts = of(one).into_iter();
                texts.map(move |text| format!("{whose}{text}"))
            });
            all.collect()
        };
        let asking = waits.iter().map(|waits| Asking {
            name: waits.repository().to_owned(),
            paths: waits.paths().to_vec(),
            workspace: waits.is_workspace(),
        });
        Self::PermissionsNotGranted {
            workspace: workspace.to_owned(),
            asking: asking.collect(),
            lacking: Box::new(Lacking {
                lines: texts(&Waits::lines),
                asks: texts(&Waits::sentences),
                secrets: texts(&|waits| {
                    let secrets = waits.secrets().filter(|_| !declined);
                    secrets
                        .map(|asked| format!("{} reads {}", asked.consumer, wanted(asked)))
                        .collect()
                }),
            }),
            declined,
            units: start.units.to_vec(),
            restart: start.restart,
            now: start.now,
        }
    }
}

/// Writes the message of [`RunFailure::PermissionsNotGranted`].
pub(super) fn fmt_not_granted(
    formatter: &mut fmt::Formatter<'_>,
    asking: &[Asking],
    lacking: &Lacking,
    declined: bool,
) -> fmt::Result {
    let whole = all_of(asking, &|asking| {
        let name = in_quotes(&asking.name);
        if asking.workspace {
            return name;
        }
        let paths: Vec<String> = asking.paths.iter().map(|path| seen(path)).collect();
        format!("{name} ({})", paths.join(", "))
    });
    if declined {
        write!(
            formatter,
            "the answer was not yes, so mxv granted nothing to {whole} and started, stopped and ran nothing"
        )
    } else {
        write!(
            formatter,
            "{whole} {} for access that only a person can grant, so mxv started, stopped and ran nothing: {}",
            if asking.len() == 1 { "asks" } else { "ask" },
            crate::question::joined(&lacking.lines, "; ")
        )
    }
}
