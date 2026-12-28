//! The command that failed, for a step that repeats it.
//!
//! A failure such as a held lock can end any command, so its step is a bare
//! `retry`, which repeats the caller's own request. It is a person's step in
//! two cases: the caller gave a flag that can lose work, or the state that the
//! caller had decided about has changed since. The command's dry run then
//! comes first, and the command for a person at a terminal after it, without
//! `--yes`, with the words that say what goes. A retry of a removal names what
//! goes in any case. A command that only a person can answer, such as `mxv
//! grant`, is a step for that person.

use crumbkit::{Call, Code, Recovery, Then};

use crate::archive::failure::{Given, goes};
use crate::cli::Verb;
use crate::environment::Environment;
use crate::failures::steps::Steps;
use crate::failures::{
    GRANTS_BUSY, KEYCHAIN_REFUSED, MIRROR_LOCKED, WORKSPACE_BUSY, WORKSPACE_CHANGED,
    WORKSPACE_NOT_FOUND, WORKSPACE_STATE_CHANGED,
};

mod consequences;
mod told;
mod verbs;

use self::consequences::SWEEP_GOES;
pub(crate) use self::consequences::{
    CONTAINER_GOES, FORWARD_ALLOWS, REPAIR_GOES, SWEPT_FIRST, TRUST_ALLOWS, UNFORWARD_ALLOWS,
    expiry_goes, grant_allows, orphans_goes,
};
pub(crate) use self::told::Told;

/// The command that the caller typed, without `--yes`.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Caller {
    /// A command that loses nothing, or its dry run.
    Safe,
    /// A command whose retry is always the caller's, beside the sentence that
    /// says what it loses: `mxv up`, `down` and `restart`, and `mxv new`, which
    /// sweeps first.
    Tells(&'static str),
    /// A command that deletes `goes`.
    Deletes {
        /// The words after `mxv`.
        words: Vec<String>,
        /// What the command deletes.
        goes: String,
        /// Whether the caller gave a flag that can lose work or data.
        loses: bool,
        /// What the command deletes in any case, for the text beside a
        /// retry of it.
        always: Option<String>,
    },
    /// A command that asks a person.
    Asks {
        /// The words after `mxv`.
        words: Vec<String>,
        /// What the person allows.
        allows: &'static str,
    },
}

/// Returns `words` as owned strings, without those whose flag the caller did
/// not give.
fn chosen(words: &[(bool, &str)]) -> Vec<String> {
    let given = words.iter().filter(|(given, _)| *given);
    given.map(|(_, word)| (*word).to_owned()).collect()
}

impl Caller {
    /// Returns the caller of `verb`, in a run that is a dry run when
    /// `dry_run`.
    pub(crate) fn new(verb: &Verb, dry_run: bool, environment: &Environment) -> Self {
        Self::of(verb, dry_run, || {
            let store = crate::verbs::store(environment).ok()?;
            let workspace = crate::processes::current(&store, environment).ok()??;
            Some(workspace.name.to_string())
        })
    }

    /// Returns the caller of `verb`, where `current` returns the name of the
    /// workspace that holds the current directory. The steps of an archive
    /// that named no workspace name that one, because a person can take them
    /// in another directory.
    pub(crate) fn of(verb: &Verb, dry_run: bool, current: impl FnOnce() -> Option<String>) -> Self {
        match verb {
            Verb::Proxy { command } => Self::proxy(command),
            Verb::Grant(args) if !args.list => Self::grant(args),
            _ if dry_run => Self::Safe,
            Verb::Up(_) | Verb::Down(_) | Verb::Restart(_) => Self::Tells(CONTAINER_GOES),
            Verb::New(args) if !args.no_sweep => Self::Tells(SWEPT_FIRST),
            Verb::Remove(args) => Self::remove(args),
            Verb::Archive(args) => {
                let name = args.workspace.clone().or_else(current);
                let words: Vec<&str> = match &name {
                    Some(name) => vec!["archive", "--workspace", name],
                    None => vec!["archive"],
                };
                Self::with(Given::archive(args, false), &words)
            }
            Verb::Restore(args) => {
                Self::with(Given::restore(args, false), &["restore", &args.name])
            }
            Verb::Repair(args) => Self::repair(args),
            Verb::Clean(args) => Self::clean(args),
            Verb::Reclaim(args) => Self::reclaim(args),
            Verb::Sweep(_) => Self::asked(vec!["sweep".to_owned()], SWEEP_GOES.to_owned(), false),
            // Each other verb deletes no work, or asks no person. A verb that
            // is new does not compile until it stands here or above.
            Verb::New(_)
            | Verb::Add(_)
            | Verb::List(_)
            | Verb::Show(_)
            | Verb::Cd(_)
            | Verb::Preflight(_)
            | Verb::Needs(_)
            | Verb::Definition(_)
            | Verb::Status(_)
            | Verb::Grant(_)
            | Verb::Revoke(_)
            | Verb::Logs(_)
            | Verb::Exec(_)
            | Verb::Run(_)
            | Verb::Pin(_)
            | Verb::Unpin(_)
            | Verb::Ports { .. }
            | Verb::Commands { .. }
            | Verb::Schemas { .. }
            | Verb::SelfCommand { .. }
            | Verb::Skills { .. }
            | Verb::Completion { .. } => Self::Safe,
        }
    }

    /// Returns the caller of `words`, an archive or a restore with the flags
    /// `flags`.
    fn with(flags: Given, words: &[&str]) -> Self {
        if !flags.loses() {
            return Self::Safe;
        }
        Self::Deletes {
            words: flags.words(words),
            goes: goes(flags, words),
            loses: true,
            always: None,
        }
    }

    /// Returns the caller of `words`, which deletes `goes` in any case, and
    /// more than an archive keeps when `loses`.
    fn asked(words: Vec<String>, goes: String, loses: bool) -> Self {
        Self::Deletes {
            words,
            always: Some(goes.clone()),
            goes,
            loses,
        }
    }

    /// Returns `result` with the steps of its failure for this caller.
    pub(crate) fn told<T>(&self, result: Result<T, crumbkit::Error>) -> Result<T, crumbkit::Error> {
        result.map_err(|error| {
            let failure = error.failure();
            let mut steps = vec![failure.recovery()];
            steps.extend(failure.alternatives());
            match self.steps(failure.code(), steps) {
                Some(steps) => Told { error, steps }.into(),
                None => error,
            }
        })
    }

    /// Returns `steps`, those of a failure with `code`, for this caller, or
    /// `None` when they stay as they are.
    pub(crate) fn steps(&self, code: Code<'_>, steps: Vec<Recovery>) -> Option<Steps> {
        let last = steps.iter().rposition(repeats)?;
        let terminal = |words: &[String]| Then::Terminal(Call::typed(words.to_vec()));
        let held = [WORKSPACE_BUSY, GRANTS_BUSY, MIRROR_LOCKED].contains(&code);
        let mut steps = steps;
        for step in steps
            .iter_mut()
            .filter(|step| held && **step == Recovery::Retry)
        {
            *step = Recovery::after(OTHER_DONE, Then::Retry);
        }
        let told: Vec<Recovery> = match self {
            Self::Safe => return None,
            Self::Tells(loses) => {
                let beside = |step| repeated(step, loses, Then::Retry);
                steps.into_iter().map(beside).collect()
            }
            Self::Asks { words, allows } => {
                let why = format!("let a person answer it, because {allows}");
                let person = |step| repeated(step, &why, terminal(words));
                steps.into_iter().map(person).collect()
            }
            // Only a person changes the Keychain.
            Self::Deletes { words, goes, .. } if code == KEYCHAIN_REFUSED => {
                let why = check(goes);
                let person = |step| repeated(step, &why, terminal(words));
                steps.into_iter().map(person).collect()
            }
            Self::Deletes {
                loses: false,
                always,
                ..
            } if !changed(code) => {
                let why = also(always.as_deref()?);
                let beside = |step| repeated(step, &why, Then::Retry);
                steps.into_iter().map(beside).collect()
            }
            Self::Deletes { words, goes, .. } => {
                let person = terminal(words);
                let named = steps
                    .iter()
                    .any(|step| matches!(step, Recovery::After { then, .. } if *then == person));
                let mut checking = words.clone();
                checking.push("--dry-run".to_owned());
                let look = |step| repeated(step, "", Then::Run(Call::typed(checking.clone())));
                let mut told: Vec<Recovery> = steps.into_iter().map(look).collect();
                if !named {
                    let then = format!("then {}", check(goes));
                    told.insert(last + 1, Recovery::after(then, person));
                }
                told
            }
        };
        let mut told = told.into_iter();
        Some(Steps {
            recovery: told.next()?,
            alternatives: told.collect(),
        })
    }
}

/// Reports whether a failure with `code` says that the workspace of the name
/// is not as the caller had seen it, or is another one.
fn changed(code: Code<'_>) -> bool {
    [
        WORKSPACE_CHANGED,
        WORKSPACE_STATE_CHANGED,
        WORKSPACE_NOT_FOUND,
    ]
    .contains(&code)
}

/// Returns the words beside a retry of a command that deletes `goes`.
pub(crate) fn also(goes: &str) -> String {
    format!("the same command also deletes {goes}")
}

/// Returns the check of a person before a command that deletes `goes`.
fn check(goes: &str) -> String {
    format!("check that you can do without what goes, because the command deletes {goes}")
}

/// What a held lock asks of a command that says more than a bare retry.
const OTHER_DONE: &str = "wait until the other command has finished";

/// Adds `--idle` with `idle` and `--disposable` to `words` when the caller
/// gave them.
pub(crate) fn add_age(
    words: &mut Vec<String>,
    idle: Option<std::time::Duration>,
    disposable: bool,
) {
    if let Some(idle) = idle {
        words.extend(["--idle".to_owned(), format!("{}s", idle.as_secs())]);
    }
    if disposable {
        words.push("--disposable".to_owned());
    }
}

/// Reports whether `step` repeats the caller's command.
pub(crate) fn repeats(step: &Recovery) -> bool {
    matches!(
        step,
        Recovery::Retry
            | Recovery::After {
                then: Then::Retry,
                ..
            }
    )
}

/// Returns `step` with `then` in place of the caller's command, after `why`
/// when it holds words.
fn repeated(step: Recovery, why: &str, then: Then) -> Recovery {
    let repair = if let Recovery::Retry = step {
        why.to_owned()
    } else if let Recovery::After {
        repair,
        then: Then::Retry,
    } = &step
    {
        let parts = [repair.as_str(), why].map(str::to_owned);
        let parts: Vec<String> = parts.into_iter().filter(|part| !part.is_empty()).collect();
        parts.join("; ")
    } else {
        return step;
    };
    if let (Then::Run(call), true) = (&then, repair.is_empty()) {
        return Recovery::Run(call.clone());
    }
    Recovery::after(repair, then)
}
