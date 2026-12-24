//! The check that an agent can run each step of every failure of mxv
//! without losing work.
//!
//! [`SAFE`] lists the commands that lose nothing, and the check fails on any
//! other: in a step to run, in the refused command that a `retry` repeats
//! with the caller's flags, in the words of a repair, and in the lines that
//! a refusal prints for each item. A step for a person in a terminal may
//! hold another command. It then has no `--yes`, says what goes, and stands
//! after a step that loses nothing.
//!
//! The walk reads each failure of [`every`] for each command line of
//! [`callers`], which holds each verb with every flag that the caller can
//! give.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::thread::LocalKey;

use clap::{CommandFactory as _, Parser as _};
use crumbkit::{Call, Failure, Recovery, RenderCall as _, Then};
use multiverse::{FileStatus, Operation, UnkeptKind};

use super::steps_tests::{code_of, every, split};
use crate::archive::ArchiveFailure;
use crate::archive::failure::{Given, remedy};
use crate::archive::tests::{archive_cases, cases, restore_cases};
use crate::caller::{Caller, repeats};
use crate::cli::Cli;

thread_local! {
    /// mxv's command tree, which each step renders against.
    static TREE: RefCell<clap::Command> = RefCell::new(Cli::command());
    /// The line of each call that the walk rendered, by the call, because
    /// the walk reads the same step for many callers.
    static LINES: RefCell<HashMap<String, String>> = RefCell::default();
    /// The faults of each text that the walk read.
    static FAULTS: RefCell<HashMap<String, Vec<String>>> = RefCell::default();
}

/// Returns the value of `key` in `cache`, which `make` makes once.
fn once<T: Clone>(
    cache: &'static LocalKey<RefCell<HashMap<String, T>>>,
    key: &str,
    make: impl FnOnce() -> T,
) -> T {
    if let Some(found) = cache.with_borrow(|cache| cache.get(key).cloned()) {
        return found;
    }
    let made = make();
    cache.with_borrow_mut(|cache| cache.insert(key.to_owned(), made.clone()));
    made
}

/// Returns the command line of `call`.
fn printed(call: &Call) -> String {
    once(&LINES, &format!("{call:?}"), || {
        TREE.with_borrow_mut(|tree| call.render(tree)).unwrap()
    })
}

/// Where a command stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    /// A step to run.
    Step,
    /// The refused command, which a `retry` repeats.
    Retry,
    /// The words of a repair or of an item.
    Words,
}

/// A command that loses nothing.
struct Safe {
    /// Where the command loses nothing.
    places: &'static [Place],
    /// The command, with `*` for one word, `[...]` around a word that it
    /// can lack, and a last `...` for any other words.
    line: &'static str,
    /// What the text beside the command must say, because the command loses
    /// nothing only in the state that the text names. One of them is enough.
    beside: &'static [&'static str],
    /// What the text must not say, because the command then loses something.
    never: &'static [&'static str],
    /// Why it loses nothing in every state in which a step prints it.
    _why: &'static str,
}

const fn safe(places: &'static [Place], line: &'static str, why: &'static str) -> Safe {
    Safe {
        places,
        line,
        beside: &[],
        never: &[],
        _why: why,
    }
}

const STEP: &[Place] = &[Place::Step];
const RETRY: &[Place] = &[Place::Retry];
const BOTH: &[Place] = &[Place::Step, Place::Retry];
const WORDS: &[Place] = &[Place::Words];

/// Every command that an agent may run from a step, beside each command with
/// `--dry-run`, which changes nothing.
const SAFE: &[Safe] = &[
    safe(BOTH, "mxv list [--archived]", "it only reads"),
    safe(BOTH, "mxv show *", "it only reads"),
    safe(RETRY, "mxv cd *", "it only reads"),
    safe(RETRY, "mxv needs --repo *", "it only reads"),
    safe(BOTH, "mxv definition [--repo] [*]", "it only reads"),
    safe(BOTH, "mxv status --workspace *", "it only reads"),
    safe(BOTH, "mxv logs --workspace * *", "it only reads"),
    safe(BOTH, "mxv proxy status", "it only reads"),
    safe(BOTH, "mxv proxy check", "it only reads"),
    safe(STEP, "mxv grant --list", "it only reads"),
    safe(
        RETRY,
        "mxv preflight --workspace *",
        "it runs the checks that a person approved, and asks an agent nothing",
    ),
    safe(
        BOTH,
        "mxv up --workspace * ...",
        "it starts units and stops only those that it started; the files, the volumes and the service data stay, and it asks an agent nothing",
    ),
    safe(
        BOTH,
        "mxv down --workspace * ...",
        "it stops units, whose files, volumes and service data stay",
    ),
    safe(
        RETRY,
        "mxv restart --workspace * ...",
        "it stops and starts units, whose files, volumes and service data stay",
    ),
    safe(
        BOTH,
        "mxv ports reset --workspace * *",
        "it gives a port another number while no unit runs",
    ),
    safe(
        BOTH,
        "mxv run --workspace * ...",
        "it lists the tasks, or runs the task that the caller named with the caller's words, which mxv had not started",
    ),
    safe(
        RETRY,
        "mxv exec --workspace * ...",
        "it runs the command that the caller typed, which mxv had not started",
    ),
    safe(
        BOTH,
        "mxv proxy start",
        "it starts the proxy as this user, as mxv up does, and changes nothing that is installed",
    ),
    safe(
        RETRY,
        "mxv proxy stop",
        "the next start serves the same routes",
    ),
    safe(RETRY, "mxv pin --workspace *", "it only sets a mark"),
    safe(
        RETRY,
        "mxv unpin --workspace *",
        "it only takes a mark away",
    ),
    safe(
        BOTH,
        "mxv revoke * --yes",
        "it grants nothing, and a person can grant the same again",
    ),
    safe(
        RETRY,
        "mxv new * --repo *",
        "it makes a workspace under a free name; the sweep before it runs with each mxv new, a first one too, and archives only merged workspaces",
    ),
    safe(
        RETRY,
        "mxv clean --over-limit [--idle] [*] [--yes]",
        "without --disposable it keeps each path that only a repository declares disposable, so it deletes only build output that a build makes again",
    ),
    safe(
        RETRY,
        "mxv remove * [--yes]",
        "without a flag it refuses each change, stash, ignored file, commit and docker volume that would go, and the check reads it only for a workspace without service data",
    ),
    Safe {
        places: STEP,
        line: "mxv remove *",
        beside: &["mxv new did not finish the workspace"],
        never: &[],
        _why: "mxv never ran a workspace that mxv new did not finish, and without a flag it refuses each change, file and commit that would go",
    },
    safe(
        BOTH,
        "mxv archive --workspace * [--yes]",
        "without --force it refuses what it cannot keep, without --delete-volumes the volumes stay, and with --yes it refuses the paths that only a repository declares disposable; it deletes only build output that a build makes again",
    ),
    safe(
        &[Place::Retry],
        "mxv restore * [--yes]",
        "the refusals that a retry follows come before or undo the rebuild, so no workspace has the name, and mxv deletes the archive only once the workspace holds all of it; without --force and --from-origin it refuses to leave anything out",
    ),
    safe(
        BOTH,
        "mxv add --workspace * --repo * [--as] [*] [--manifest] [*] [--no-clone]",
        "it adds a checkout or finishes one that an earlier add began, and refuses a directory that holds anything else",
    ),
    safe(
        BOTH,
        "mxv add --workspace * --needed [--manifest] [*] [--no-clone]",
        "it adds checkouts, and refuses a folder that is taken",
    ),
    safe(
        STEP,
        "mxv new * --repo * [--as] [*] --no-sweep",
        "it makes a workspace under a free name, and --no-sweep keeps it from archiving merged workspaces, whose docker volumes a sweep deletes",
    ),
    Safe {
        places: STEP,
        line: "mxv repair *",
        beside: &[
            "moves it aside",
            "moves the archive aside",
            "finishes the move",
        ],
        never: &["abandon"],
        _why: "a repair that moves the archive aside, or finishes it, deletes no commit and no file; one that abandons the archive deletes its pins and files, so the text must say which it is",
    },
    safe(
        WORDS,
        "git -C * worktree repair",
        "it writes the .git file of a worktree that lacks a usable one, and mxv names it only when the repository lists the worktree at a commit that it holds",
    ),
    Safe {
        places: WORDS,
        line: "git -C * worktree unlock *",
        beside: &["whose directory is there"],
        never: &[],
        _why: "it takes only the lock away, and mxv names it only while the worktree's directory is there, so git does not prune the worktree",
    },
    safe(
        WORDS,
        "git -C * branch -m * *",
        "the branch keeps its commits and its reflog under the new name, and git refuses a name that is taken",
    ),
    safe(
        WORDS,
        "git -C * switch -c *",
        "it makes a branch at the commit that is checked out",
    ),
    safe(
        WORDS,
        "git -C * push origin HEAD",
        "it sends commits, and git refuses it when origin's branch holds other ones",
    ),
    safe(
        WORDS,
        "git -C * stash pop",
        "it puts the entry's changes into the checkout, and git keeps the entry when they do not apply",
    ),
    safe(
        WORDS,
        "git -C * remote set-head origin --auto",
        "it writes which branch of origin is the default",
    ),
    safe(
        WORDS,
        "git -C * remote add origin *",
        "it adds an origin to a repository that has none",
    ),
    safe(
        WORDS,
        "git -C * remote set-url origin *",
        "it changes the origin that the error names, whose URL mxv does not fetch from",
    ),
    safe(
        WORDS,
        "git commit --allow-empty -m Start && git push -u origin HEAD:main",
        "it adds an empty commit to a repository whose origin has no commit",
    ),
    safe(
        WORDS,
        "docker volume create ...",
        "docker leaves a volume of the name as it is",
    ),
    safe(
        WORDS,
        "docker run --rm -v * -v * * cp -a /from/. /to/",
        "it reads the old volume and writes the one that the container has not mounted yet",
    ),
    safe(WORDS, "ps -g *", "it only reads"),
    safe(WORDS, "ps -p *", "it only reads"),
    safe(
        WORDS,
        "deadband run",
        "the words name the program under which a person runs the build",
    ),
    safe(WORDS, "docker network ls", "it only reads"),
    safe(
        WORDS,
        "docker pull",
        "the words name the operation that failed",
    ),
    safe(WORDS, "ssh-add -l", "it only reads"),
    safe(
        WORDS,
        "git -C * fetch * *",
        "it adds objects and writes only FETCH_HEAD",
    ),
    safe(
        WORDS,
        "git -C * commit",
        "it records the merge, and git refuses while a conflict is left",
    ),
    safe(
        WORDS,
        "git -C * rebase --continue",
        "it records the resolution, and git refuses while a conflict is left",
    ),
    safe(WORDS, "git -C * cherry-pick --continue", "as for a rebase"),
    safe(WORDS, "git -C * revert --continue", "as for a rebase"),
    safe(WORDS, "git -C * bisect log", "it only reads"),
    Safe {
        places: WORDS,
        line: "git -C * bisect reset",
        beside: &["bisect log"],
        never: &[],
        _why: "it checks the earlier commit out, which git refuses when a change would go, and drops only the marks, which the text says to save first",
    },
    safe(
        WORDS,
        "git -C * update-index --no-skip-worktree -- *",
        "it clears a mark in the index and leaves the file as it is",
    ),
    safe(
        WORDS,
        "git -C * update-index --no-assume-unchanged -- *",
        "it clears a mark in the index and leaves the file as it is",
    ),
];

/// Every command that asks a person for what no agent can give, such as a
/// grant or a password. It can be the first step, because no other step
/// comes before that answer.
const ASKS: &[&str] = &[
    "mxv grant ...",
    "mxv up --workspace * ...",
    "mxv restart --workspace * ...",
    "mxv preflight --workspace *",
    "mxv proxy start",
    "mxv proxy trust",
    "mxv proxy install",
    "mxv proxy forward install",
    "mxv proxy forward remove",
];

/// The start of each word that says to lose something. A sentence of a
/// repair may hold one only when it leaves the choice to a person.
const LOSSES: &[&str] = &[
    "abort", "clean", "deinit", "delet", "discard", "drop", "erase", "forc", "overwrit", "prun",
    "purg", "remov", "reset", "revert", "wip",
];

/// The words that follow `git` in a sentence that names no git command.
const PROSE: &[&str] = &[
    "and",
    "back",
    "can",
    "cannot",
    "command",
    "does",
    "file",
    "hook",
    "ignores",
    "keeps",
    "kept",
    "knows",
    "lists",
    "of",
    "reads",
    "repository",
    "s",
    "then",
    "which",
];

/// The other programs whose commands a repair names.
const PROGRAMS: &[&str] = &[
    "aws",
    "brew",
    "deadband",
    "docker",
    "gh",
    "kill",
    "ps",
    "rm",
    "ssh",
    "ssh-add",
    "ssh-keygen",
    "sudo",
];

/// What leaves a choice to a person.
const PERSON: &[&str] = &[
    "only a person decides",
    "without asking a person",
    "let a person",
];

/// What only a person does. An agent's step says so, or does not name it.
const PERSON_ONLY: &[&str] = &[
    "/etc/hosts",
    "authority",
    "brew ",
    "certificate",
    "gh auth",
    "keychain",
    "password",
    "sign in",
    "sso login",
    "sudo",
];

/// Reports whether `line` is the command `pattern`.
fn matches(pattern: &str, line: &str) -> bool {
    let line = split(line);
    let mut words = line.iter().peekable();
    for part in pattern.split(' ') {
        if part == "..." {
            return true;
        }
        let optional = part
            .strip_prefix('[')
            .and_then(|part| part.strip_suffix(']'));
        let wanted = optional.unwrap_or(part);
        let fits = |word: &&String| (wanted == "*" && !word.starts_with("--")) || *word == wanted;
        if words.next_if(fits).is_none() && optional.is_none() {
            return false;
        }
    }
    words.next().is_none()
}

/// Returns why `line`, which stands at `place` beside `text`, is no command
/// that loses nothing, or `None` when it is one.
fn unsafe_line(place: Place, line: &str, text: &str) -> Option<String> {
    let dry = line.starts_with("mxv ") && split(line).iter().any(|word| word == "--dry-run");
    let listed = SAFE.iter().any(|safe| {
        safe.places.contains(&place)
            && matches(safe.line, line)
            && (safe.beside.is_empty() || safe.beside.iter().any(|says| text.contains(says)))
            && !safe.never.iter().any(|says| text.contains(says))
    });
    (!dry && !listed).then(|| format!("{place:?} `{line}` is not known to lose nothing"))
}

/// Reports whether `part`, a text between backticks, is a command line: its
/// first word is a program, and no value of a setting follows it.
fn is_command(part: &str) -> bool {
    let first = part.split(' ').next().unwrap_or_default();
    part.contains(' ') && (["git", "mxv"].contains(&first) || PROGRAMS.contains(&first))
}

/// Reports whether `words`, which follow `git` in a sentence, are a safe git
/// command without its values, as a repair names one whose directory no
/// command line prints, such as `stash pop in <DIR>`.
fn safe_in_words(words: &[String]) -> bool {
    let Some(end) = words.iter().position(|word| word == "in") else {
        return false;
    };
    SAFE.iter().any(|safe| {
        let named = safe.line.strip_prefix("git -C * ").unwrap_or_default();
        let named = named.trim_end_matches([' ', '*', '-']);
        safe.places.contains(&Place::Words)
            && !named.is_empty()
            && named.to_lowercase() == words[..end].join(" ")
    })
}

/// Returns the sentences and clauses of `text`, each of which ends at `. ` or
/// `; ` outside a command between backticks.
fn sentences(text: &str) -> Vec<&str> {
    let mut sentences = Vec::new();
    let mut start = 0;
    let ends = [". ", "; "].map(|end| text.match_indices(end));
    let mut ends: Vec<usize> = ends.into_iter().flatten().map(|(at, _)| at).collect();
    ends.sort_unstable();
    for at in ends {
        if text[..at].matches('`').count().is_multiple_of(2) {
            sentences.push(&text[start..at]);
            start = at + 2;
        }
    }
    sentences.push(&text[start..]);
    sentences
}

/// Returns each fault of `text`, the words that an agent follows: a command
/// that is not in [`SAFE`], between backticks or not, and a sentence that
/// says to lose something and leaves the choice to nobody.
fn faults(text: &str) -> Vec<String> {
    once(&FAULTS, text, || faults_of(text))
}

/// Returns what [`faults`] returns for a text that the walk reads first.
fn faults_of(text: &str) -> Vec<String> {
    let mut faults = Vec::new();
    for sentence in sentences(text) {
        let lower = sentence.to_lowercase();
        if PERSON.iter().any(|person| lower.contains(person)) {
            continue;
        }
        let only = PERSON_ONLY.iter().filter(|words| lower.contains(**words));
        faults.extend(only.map(|words| format!("only a person does `{words}`: {sentence}")));
        let mut prose = String::new();
        for (index, part) in sentence.split('`').enumerate() {
            if index % 2 == 0 {
                prose.push_str(part);
            } else if is_command(part) {
                faults.extend(unsafe_line(Place::Words, part, text));
            }
        }
        let words: Vec<String> = prose
            .split(|character: char| !(character.is_alphanumeric() || "/._-".contains(character)))
            .filter(|word| !word.is_empty())
            .map(str::to_lowercase)
            .collect();
        faults.extend(words.windows(2).enumerate().filter_map(|(at, pair)| {
            // `a git checkout` is a thing, and `git fetch can` a subject.
            let noun = at > 0 && ["a", "an", "each", "no", "the"].contains(&words[at - 1].as_str());
            let subject = words.get(at + 2).is_some_and(|word| word == "can");
            let command = !noun
                && !subject
                && match pair[0].as_str() {
                    "mxv" => TREE.with_borrow(|tree| tree.find_subcommand(&pair[1]).is_some()),
                    "git" => !PROSE.contains(&pair[1].as_str()) && !safe_in_words(&words[at + 1..]),
                    _ => false,
                };
            command.then(|| format!("the words name `{} {}`", pair[0], pair[1]))
        }));
        let losses = words
            .iter()
            .filter(|word| LOSSES.iter().any(|loss| word.starts_with(loss)));
        faults.extend(
            losses.map(|word| format!("the words say `{word}` to nobody: {}", sentence.trim())),
        );
    }
    faults
}

/// Reports whether a caller who gave `given` can meet `failure`.
fn arises(failure: &ArchiveFailure, given: Given) -> bool {
    let words = refused(failure, given);
    let gave = |flag: &str| words.split(' ').any(|word| word == flag);
    let changed = matches!(
        failure,
        ArchiveFailure::Changed { .. } | ArchiveFailure::WorkspaceChanged { .. }
    );
    if matches!(failure, ArchiveFailure::ManifestDisposable { .. }) {
        return gave("--yes") && !gave("--force") && !gave("--dry-run");
    }
    if matches!(failure, ArchiveFailure::VolumesInUse { .. }) {
        return gave("--delete-volumes");
    }
    let kept = matches!(
        failure,
        ArchiveFailure::Unkeepable { .. } | ArchiveFailure::IgnoredDamaged { .. }
    );
    let mirror = matches!(failure, ArchiveFailure::RestoreMirrorMissing { .. });
    // A dry run asks nothing, so nothing changes after its question.
    !(changed && gave("--dry-run") || kept && gave("--force") || mirror && gave("--from-origin"))
}

/// Returns the refused command that a `retry` repeats, for the failure
/// `failure` of a caller who gave `given`.
fn refused(failure: &ArchiveFailure, given: Given) -> String {
    let code = failure.code();
    let removal = matches!(
        failure,
        ArchiveFailure::Changed { .. } | ArchiveFailure::VolumesInUse { .. }
    );
    let words: &[&str] = if removal {
        &["remove", "--archived", "triage"]
    } else if ["repository", "restore"].contains(&code.area())
        || matches!(failure, ArchiveFailure::OriginRefused { .. })
    {
        &["restore", "triage"]
    } else {
        &["archive", "--workspace", "triage"]
    };
    printed(&given.call_for_test(words))
}

/// Returns the steps of `failure`, its recovery first.
fn steps_of(failure: &dyn Failure) -> Vec<Recovery> {
    let mut steps = vec![failure.recovery()];
    steps.extend(failure.alternatives());
    steps
}

/// Returns each fault of `steps`, those of `failure`, where a `retry` runs
/// `refused`.
fn step_faults(failure: &dyn Failure, steps: Vec<Recovery>, refused: &str) -> Vec<String> {
    let message = failure.to_string();
    let (mut faults, mut lines) = (Vec::new(), Vec::new());
    for (index, step) in steps.into_iter().enumerate() {
        let (text, then) = match step {
            Recovery::After { repair, then } => (repair, Some(then)),
            Recovery::Run(call) => (String::new(), Some(Then::Run(call))),
            Recovery::Terminal(call) => (String::new(), Some(Then::Terminal(call))),
            Recovery::Retry => (String::new(), Some(Then::Retry)),
            Recovery::Hint(text) => (text, None),
            // `git ls-remote` only reads the origin.
            Recovery::Program { args, .. } if args[0] == "ls-remote" => continue,
            other @ (Recovery::Program { .. } | Recovery::None { .. } | _) => {
                faults.push(format!("the check does not know {other:?}"));
                continue;
            }
        };
        let beside = format!("{message}\n{text}");
        let line = match &then {
            Some(Then::Terminal(call)) => {
                let line = printed(call);
                let asks = ASKS.iter().any(|pattern| matches(pattern, &line))
                    || text.contains("let a person unlock the login keychain");
                if index == 0 && !asks {
                    faults.push(format!("the first step is for a person: `{line}`"));
                }
                if line.contains("--yes") {
                    faults.push(format!("a person's step has --yes: `{line}`"));
                }
                if !text.contains("because the") {
                    faults.push(format!("a person's step does not say what goes: `{line}`"));
                }
                line
            }
            Some(Then::Run(call)) => {
                let line = printed(call);
                // The words before a dry run can say what the command
                // without `--dry-run` deletes.
                let does = if line.ends_with(" --dry-run") {
                    text.split("because the").next().unwrap()
                } else {
                    text.as_str()
                };
                faults.extend(self::faults(does));
                faults.extend(unsafe_line(Place::Step, &line, &beside));
                line
            }
            Some(Then::Retry) => {
                faults.extend(self::faults(&text));
                let line = refused.to_owned();
                faults.extend(unsafe_line(Place::Retry, &line, &beside));
                line
            }
            None | Some(_) => {
                faults.extend(self::faults(&text));
                continue;
            }
        };
        if lines.contains(&(line.clone(), text.clone())) {
            faults.push(format!("two steps are `{line}`"));
        }
        lines.push((line, text));
    }
    let code = failure.code();
    faults
        .into_iter()
        .map(|fault| format!("{}::{}: {fault}", code.area(), code.reason()))
        .collect()
}

/// Returns one of each kind of thing that an archive cannot keep, and one
/// for each operation that git can pause.
fn kinds() -> Vec<UnkeptKind> {
    let path = || "file".to_owned();
    let operations = [
        Operation::Merge,
        Operation::Rebase,
        Operation::CherryPick,
        Operation::Revert,
        Operation::Sequence,
        Operation::Bisect,
    ];
    let mut kinds: Vec<UnkeptKind> = operations
        .into_iter()
        .map(|operation| UnkeptKind::Paused {
            at: String::new(),
            operation,
        })
        .collect();
    kinds.extend([
        UnkeptKind::Nested { path: path() },
        UnkeptKind::Submodule {
            path: path(),
            work: path(),
        },
        UnkeptKind::TooLarge {
            path: path(),
            bytes: 2,
            most: 1,
            status: FileStatus::Ignored,
        },
        UnkeptKind::Hidden {
            path: path(),
            skip_worktree: true,
        },
        UnkeptKind::Hidden {
            path: path(),
            skip_worktree: false,
        },
        UnkeptKind::Unlisted { path: path() },
        UnkeptKind::Ignored { path: path() },
        UnkeptKind::Root { entry: path() },
    ]);
    kinds
}

/// Returns the command line of each verb, and of each verb that can delete
/// something with every flag that the caller can give.
fn callers() -> Vec<String> {
    let mut lines: Vec<String> = [
        "mxv new own --repo app",
        "mxv add --workspace own --repo app",
        "mxv add --workspace own --needed",
        "mxv list",
        "mxv show own",
        "mxv cd own",
        "mxv needs --repo app",
        "mxv definition --repo app",
        "mxv preflight --workspace own",
        "mxv up --workspace own api",
        "mxv down --workspace own api",
        "mxv restart --workspace own api",
        "mxv status --workspace own",
        "mxv logs --workspace own api",
        "mxv exec --workspace own api -- env",
        "mxv run --workspace own check --fix",
        "mxv ports reset --workspace own api",
        "mxv pin --workspace own",
        "mxv unpin --workspace own",
        "mxv revoke own --yes",
        "mxv proxy status",
        "mxv proxy start",
        "mxv proxy stop",
        "mxv proxy check",
        "mxv proxy install",
        "mxv proxy trust",
        "mxv proxy forward install",
        "mxv proxy forward remove",
        "mxv grant own",
        "mxv grant --all",
    ]
    .map(str::to_owned)
    .to_vec();
    let mut flagged = |verb: &str, flags: &[&str]| {
        for bits in 0..1_u32 << flags.len() {
            let given = flags.iter().enumerate();
            let given = given.filter(|(at, _)| bits >> at & 1 == 1);
            lines.push(given.fold(verb.to_owned(), |line, (_, flag)| format!("{line} {flag}")));
        }
    };
    flagged(
        "mxv remove own",
        &[
            "--force",
            "--delete-unmerged",
            "--delete-volumes",
            "--yes",
            "--dry-run",
        ],
    );
    flagged(
        "mxv remove --archived own",
        &["--delete-volumes", "--yes", "--dry-run"],
    );
    flagged(
        "mxv archive --workspace own",
        &["--force", "--delete-volumes", "--yes", "--dry-run"],
    );
    flagged(
        "mxv restore own",
        &["--force", "--from-origin", "--yes", "--dry-run"],
    );
    flagged("mxv repair own", &["--yes", "--dry-run"]);
    flagged(
        "mxv repair --orphans",
        &["--delete-aside", "--delete-volumes", "--yes", "--dry-run"],
    );
    for selection in ["own", "--all", "--over-limit"] {
        flagged(
            &format!("mxv clean {selection}"),
            &["--idle 60s", "--disposable", "--yes", "--dry-run"],
        );
    }
    flagged("mxv sweep", &["--yes", "--dry-run"]);
    flagged(
        "mxv reclaim --need disk=1GiB",
        &["--idle 3600s", "--disposable", "--dry-run"],
    );
    lines
}

#[test]
fn an_agent_can_run_only_the_commands_that_lose_nothing() {
    let mut found = Vec::new();
    for bits in 0..32_u8 {
        let given = Given::of_bits(bits);
        let archive = archive_cases(given)
            .into_iter()
            .map(|case| (case, given.for_verb("archive")));
        let restore = restore_cases(given)
            .into_iter()
            .map(|case| (case, given.for_verb("restore")));
        for (case, given) in archive.chain(restore) {
            if arises(&case, given) {
                let refused = refused(&case, given);
                found.extend(step_faults(&case, steps_of(&case), &refused));
            }
        }
    }
    for case in cases() {
        if let ArchiveFailure::Unusable { given, .. } = &case {
            let refused = refused(&case, *given);
            found.extend(step_faults(&case, steps_of(&case), &refused));
        }
    }
    let callers: Vec<(String, Caller)> = callers()
        .into_iter()
        .flat_map(|line| {
            let verb = Cli::try_parse_from(split(&line)).unwrap().verb;
            let dry_run = line.ends_with("--dry-run");
            let of = |services| (line.clone(), Caller::of(&verb, dry_run, || services));
            let (without, with) = (of(false), of(true));
            // A workspace with service data has another caller of a removal.
            let same = without.1 == with.1;
            std::iter::once(without).chain((!same).then_some(with))
        })
        .collect();
    for failure in every() {
        let code = code_of(&*failure);
        if code.starts_with("mxv::archive::") {
            continue;
        }
        let steps = steps_of(&*failure);
        let keychain = code == "mxv::keychain::refused";
        for (line, caller) in &callers {
            // Only a removal deletes secrets from the Keychain.
            if keychain && !line.starts_with("mxv remove") {
                continue;
            }
            let told = caller.steps(failure.code(), steps.clone());
            let changed = told.is_some();
            let told = told.map_or_else(
                || steps.clone(),
                |told| {
                    std::iter::once(told.recovery)
                        .chain(told.alternatives)
                        .collect()
                },
            );
            found.extend(step_faults(&*failure, told, line));
            // A failure that repeats no command has the same steps for all.
            if !changed && !steps.iter().any(repeats) {
                break;
            }
        }
    }
    for kind in kinds() {
        let line = remedy::of(Path::new("/w/app"), &kind);
        let faults = faults(&line).into_iter();
        found.extend(faults.map(|fault| format!("the line of {kind:?}: {fault}")));
    }
    found.sort();
    found.dedup();
    assert!(found.is_empty(), "{found:#?}");
}

#[test]
fn the_check_finds_a_command_that_it_does_not_know_and_words_that_lose_work() {
    let step = |line: &str| unsafe_line(Place::Step, line, "a repair moves it aside").is_some();
    for line in [
        "mxv new own --repo app",
        "mxv restore own",
        "mxv archive --workspace own --force",
        "mxv archive --workspace own --delete-volumes --yes",
        "mxv repair --orphans",
        "mxv remove own",
        "mxv up own",
    ] {
        assert!(step(line), "{line}");
    }
    for line in [
        "mxv new own --repo app --no-sweep",
        "mxv restore own --dry-run",
        "mxv repair own",
    ] {
        assert!(!step(line), "{line}");
    }
    assert!(unsafe_line(Place::Step, "mxv repair own", "it abandons the archive").is_some());
    for text in [
        "free the entry with `git -C /r worktree prune`",
        "run git stash drop",
        "tidy up with git branch -D old",
        "delete the directory",
        "finish it, or abort it",
    ] {
        assert!(!faults(text).is_empty(), "{text}");
    }
    for text in [
        "put the directory back, because git keeps its entry",
        "Finish it. Only a person decides to abort it.",
    ] {
        assert!(faults(text).is_empty(), "{text}: {:?}", faults(text));
    }
}
