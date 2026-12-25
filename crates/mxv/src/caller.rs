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

use std::fmt;

use crumbkit::{Call, Code, Failure, Field, Recovery, Then};

use crate::archive::failure::{ARCHIVE_GOES, Given, goes};
use crate::cli::{CleanArgs, RemoveArgs, Verb};
use crate::environment::Environment;
use crate::failures::removal::REMOVED_TOO;
use crate::failures::steps::Steps;
use crate::failures::{
    GRANTS_BUSY, KEYCHAIN_REFUSED, MIRROR_LOCKED, RemoveFlags, WORKSPACE_BUSY, WORKSPACE_CHANGED,
    WORKSPACE_NOT_FOUND, WORKSPACE_STATE_CHANGED,
};
use crate::grants::GrantArgs;
use crate::proxy::{ForwardCommand, ProxyCommand};
use crate::reclaim::{Need, ReclaimArgs};
use crate::repair::RepairArgs;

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

    /// Returns the caller of the removal that `args` name.
    fn remove(args: &RemoveArgs) -> Self {
        if args.archived {
            let volumes = if args.delete_volumes {
                ", and its docker volumes with the data in them"
            } else {
                ""
            };
            return Self::Deletes {
                words: chosen(&[
                    (true, "remove"),
                    (true, "--archived"),
                    (true, &args.name),
                    (args.delete_volumes, "--delete-volumes"),
                ]),
                goes: format!("{ARCHIVE_GOES}{volumes}"),
                loses: true,
                always: None,
            };
        }
        let flags = RemoveFlags::new(args, false);
        Self::Deletes {
            words: flags.words(&args.name),
            goes: flags.goes(),
            loses: flags.loses(),
            always: Some(REMOVED_TOO.to_owned()),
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

    /// Returns the caller of the repair that `args` name.
    fn repair(args: &RepairArgs) -> Self {
        let Some(name) = &args.name else {
            return Self::Deletes {
                words: chosen(&[
                    (true, "repair"),
                    (true, "--orphans"),
                    (args.delete_aside, "--delete-aside"),
                    (args.delete_volumes, "--delete-volumes"),
                ]),
                goes: orphans_goes(args.delete_aside, args.delete_volumes),
                loses: true,
                always: None,
            };
        };
        let words = chosen(&[(true, "repair"), (true, name)]);
        Self::asked(words, REPAIR_GOES.to_owned(), false)
    }

    /// Returns the caller of the clean that `args` name.
    fn clean(args: &CleanArgs) -> Self {
        if args.over_limit && !args.disposable {
            return Self::Safe;
        }
        let mut words = chosen(&[
            (true, "clean"),
            (args.all, "--all"),
            (args.over_limit, "--over-limit"),
        ]);
        words.extend(args.names.iter().cloned());
        add_age(&mut words, args.idle, args.disposable);
        let archived = if args.over_limit {
            ""
        } else {
            ", the directory of each merged or idle workspace that it archives, whose work the archive keeps, and the docker volumes of each merged one with the data in them"
        };
        let goes = format!("{}{archived}", disposable_goes(args.disposable));
        Self::asked(words, goes, args.disposable)
    }

    /// Returns the caller of the reclaim that `args` name. One of memory
    /// only stops units.
    fn reclaim(args: &ReclaimArgs) -> Self {
        let Need::Disk(bytes) = args.need else {
            return Self::Safe;
        };
        let mut words = chosen(&[(true, "reclaim"), (true, "--need")]);
        words.push(format!("disk={bytes}B"));
        add_age(&mut words, args.idle, args.disposable);
        let goes = format!(
            "{}, and the directory of each idle workspace that it archives, whose work the archive keeps",
            disposable_goes(args.disposable)
        );
        Self::asked(words, goes, args.disposable)
    }

    /// Returns the caller of `mxv proxy` with `command`.
    fn proxy(command: &ProxyCommand) -> Self {
        let (words, allows): (&[&str], _) = match command {
            ProxyCommand::Trust => (&["proxy", "trust"], TRUST_ALLOWS),
            ProxyCommand::Install => (&["proxy", "install"], TRUST_ALLOWS),
            ProxyCommand::Forward {
                command: ForwardCommand::Install,
            } => (&["proxy", "forward", "install"], FORWARD_ALLOWS),
            ProxyCommand::Forward {
                command: ForwardCommand::Remove,
            } => (&["proxy", "forward", "remove"], UNFORWARD_ALLOWS),
            ProxyCommand::Status
            | ProxyCommand::Start
            | ProxyCommand::Stop
            | ProxyCommand::Check => return Self::Safe,
        };
        Self::Asks {
            words: words.iter().map(|word| (*word).to_owned()).collect(),
            allows,
        }
    }

    /// Returns the caller of the grant that `args` name.
    fn grant(args: &GrantArgs) -> Self {
        let mut words = chosen(&[(true, "grant"), (args.all, "--all")]);
        words.extend(args.workspaces.iter().cloned());
        Self::Asks {
            words,
            allows: grant_allows(args.all),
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

/// Returns what a person allows with `mxv grant`, of every live workspace
/// when `all`. A grant is of a repository, so it covers more than the
/// workspace that asked for it.
pub(crate) const fn grant_allows(all: bool) -> &'static str {
    if all {
        "the command lists what the units and tasks of the repositories of every live workspace ask for, and asks that person to grant all of it, and each grant covers every workspace of its repository, later ones included"
    } else {
        "the command lists what the units and tasks of the repositories of the workspaces that it names ask for, and asks that person to grant it, and each grant covers every workspace of its repository, later ones included"
    }
}

/// Returns the words beside a retry of a command that deletes `goes`.
pub(crate) fn also(goes: &str) -> String {
    format!("the same command also deletes {goes}")
}

/// Returns the check of a person before a command that deletes `goes`.
fn check(goes: &str) -> String {
    format!("check that you can do without what goes, because the command deletes {goes}")
}

/// What each start and stop of units loses. docker makes a new container for
/// each start, so an agent runs these commands and knows it.
pub(crate) const CONTAINER_GOES: &str =
    "a container that the command stops or starts loses what it holds outside a named volume";

/// What a held lock asks of a command that says more than a bare retry.
const OTHER_DONE: &str = "wait until the other command has finished";

/// What a sweep of merged workspaces deletes.
const SWEEP_GOES: &str = "the directory, the build output and the docker volumes, with the data in them, of each merged workspace, whose commits and uncommitted work its archive keeps";

/// What `mxv new` deletes, which sweeps first.
pub(crate) const SWEPT_FIRST: &str = "unless it has --no-sweep, the command first archives each merged workspace, which keeps its commits and uncommitted work and deletes its directory, its build output and its docker volumes with the data in them";

/// What the repair of the records of one name can delete.
pub(crate) const REPAIR_GOES: &str = "what its dry run names: the record, the pins and the copies of ignored files of an archive that it abandons or that a restore rebuilt, or what a stopped restore made";

/// What a person allows with `mxv proxy trust`.
pub(crate) const TRUST_ALLOWS: &str = "the command asks that person to let this machine trust the certificate authority of mxv's proxy, for every app";
/// What a person allows with `mxv proxy forward install`.
pub(crate) const FORWARD_ALLOWS: &str = "the command asks that person for the password of sudo and installs mxv-forward as root, which passes ports 80 and 443 of this machine to mxv's proxy";
/// What a person allows with `mxv proxy forward remove`.
pub(crate) const UNFORWARD_ALLOWS: &str = "the command asks that person for the password of sudo and removes mxv-forward, which passes ports 80 and 443 of this machine to mxv's proxy";

/// Returns what `mxv repair --orphans` deletes, with `--delete-aside` when
/// `aside` and with `--delete-volumes` when `volumes`.
pub(crate) fn orphans_goes(aside: bool, volumes: bool) -> String {
    let volumes = if volumes {
        ", docker data volumes included"
    } else {
        ""
    };
    let aside = if aside {
        ", and each archive that a repair moved aside, with the only copies of its files"
    } else {
        ""
    };
    format!(
        "everything that no record names, service data and what other removed workspaces left included{volumes}{aside}"
    )
}

/// Returns what a clean deletes, with the paths that only a repository
/// declares disposable when `disposable`.
fn disposable_goes(disposable: bool) -> String {
    let declared = if disposable {
        " and each path that only a repository's mxv.toml declares disposable"
    } else {
        ""
    };
    format!(
        "the disposable directories, such as target/ and node_modules/{declared}, of each workspace that its dry run names"
    )
}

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

/// A failure with the steps for its caller.
#[derive(Debug)]
struct Told {
    /// The failure.
    error: crumbkit::Error,
    /// Its steps.
    steps: Steps,
}

impl fmt::Display for Told {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.error.fmt(formatter)
    }
}

impl std::error::Error for Told {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.error.source()
    }
}

impl Failure for Told {
    fn code(&self) -> Code<'_> {
        self.error.failure().code()
    }

    fn causes(&self) -> Vec<String> {
        self.error.failure().causes()
    }

    fn recovery(&self) -> Recovery {
        self.steps.recovery.clone()
    }

    fn alternatives(&self) -> Vec<Recovery> {
        self.steps.alternatives.clone()
    }

    fn fields(&self) -> Vec<Field<'_>> {
        self.error.failure().fields()
    }

    fn url(&self) -> Option<&str> {
        self.error.failure().url()
    }

    fn sentence(&self) -> Option<&'static str> {
        self.error.failure().sentence()
    }
}
