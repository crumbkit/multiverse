//! The check that an agent can run each step of an archive, a restore and
//! an unfinished removal without losing work.
//!
//! [`SAFE`] lists the commands that lose nothing, and the check fails on any
//! other: in a step to run, in the refused command that a `retry` repeats
//! with the caller's flags, in the words of a repair, and in the lines that
//! a refusal prints for each item. A step for a person in a terminal may
//! hold another command. It then has no `--yes`, says what goes, and stands
//! after a step that loses nothing.

use std::path::Path;

use clap::CommandFactory as _;
use crumbkit::{Call, Failure, Recovery, RenderCall as _, Then};
use multiverse::{FileStatus, Operation, UnkeptKind};

use super::{ArchiveFailure, archive_cases, cases, restore_cases};
use crate::archive::failure::{Given, remedy};
use crate::cli::Cli;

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
    /// The command, with `*` for one word and `[...]` around a word that it
    /// can lack.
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
const WORDS: &[Place] = &[Place::Words];

/// Every command that an agent may run from a step, beside each command with
/// `--dry-run`, which changes nothing.
const SAFE: &[Safe] = &[
    safe(STEP, "mxv list", "it only reads"),
    safe(
        &[Place::Step, Place::Retry],
        "mxv archive --workspace * [--yes]",
        "without --force it refuses what it cannot keep, without --delete-volumes the volumes stay, and with --yes it refuses the paths that only a repository declares disposable; it deletes only build output that a build makes again",
    ),
    safe(
        &[Place::Retry],
        "mxv restore * [--yes]",
        "the refusals that a retry follows come before or undo the rebuild, so no workspace has the name, and mxv deletes the archive only once the workspace holds all of it; without --force and --from-origin it refuses to leave anything out",
    ),
    safe(
        STEP,
        "mxv add --workspace * --repo * --as * [--manifest] [*]",
        "it finishes a checkout that an earlier add began, and refuses a directory that holds anything else",
    ),
    safe(
        STEP,
        "mxv new * --repo * --no-sweep",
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

/// The start of each word that says to lose something. A sentence of a
/// repair may hold one only when it leaves the choice to a person.
const LOSSES: &[&str] = &[
    "abort", "clean", "deinit", "delet", "discard", "drop", "erase", "forc", "overwrit", "prun",
    "purg", "remov", "reset", "revert", "wip",
];

/// The words that follow `git` in a sentence that names no git command.
const PROSE: &[&str] = &[
    "and", "back", "cannot", "does", "file", "hook", "ignores", "keeps", "kept", "knows", "lists",
    "of", "reads", "which",
];

/// What leaves a choice to a person.
const PERSON: &[&str] = &["only a person decides", "without asking a person"];

/// Reports whether `line` is the command `pattern`.
fn matches(pattern: &str, line: &str) -> bool {
    let mut words = line.split(' ').peekable();
    for part in pattern.split(' ') {
        let optional = part
            .strip_prefix('[')
            .and_then(|part| part.strip_suffix(']'));
        let wanted = optional.unwrap_or(part);
        let fits = words
            .peek()
            .is_some_and(|word| (wanted == "*" && !word.starts_with("--")) || *word == wanted);
        if fits {
            words.next();
        } else if optional.is_none() {
            return false;
        }
    }
    words.next().is_none()
}

/// Returns why `line`, which stands at `place` beside `text`, is no command
/// that loses nothing, or `None` when it is one.
fn unsafe_line(place: Place, line: &str, text: &str) -> Option<String> {
    let dry = line.starts_with("mxv ") && line.split(' ').any(|word| word == "--dry-run");
    let listed = SAFE.iter().any(|safe| {
        safe.places.contains(&place)
            && matches(safe.line, line)
            && (safe.beside.is_empty() || safe.beside.iter().any(|says| text.contains(says)))
            && !safe.never.iter().any(|says| text.contains(says))
    });
    (!dry && !listed).then(|| format!("{place:?} `{line}` is not known to lose nothing"))
}

/// Returns each fault of `text`, the words that an agent follows: a command
/// that is not in [`SAFE`], between backticks or not, and a sentence that
/// says to lose something and leaves the choice to nobody.
fn faults(text: &str) -> Vec<String> {
    let mut faults = Vec::new();
    for sentence in text.split(". ").flat_map(|part| part.split("; ")) {
        let lower = sentence.to_lowercase();
        if PERSON.iter().any(|person| lower.contains(person)) {
            continue;
        }
        let mut prose = String::new();
        for (index, part) in sentence.split('`').enumerate() {
            if index % 2 == 0 {
                prose.push_str(part);
            } else if part.starts_with("git ") || part.starts_with("mxv ") {
                faults.extend(unsafe_line(Place::Words, part, text));
            }
        }
        let words: Vec<String> = prose
            .split(|character: char| !(character.is_alphanumeric() || "/._-".contains(character)))
            .filter(|word| !word.is_empty())
            .map(str::to_lowercase)
            .collect();
        faults.extend(words.windows(2).filter_map(|pair| {
            let command = match pair[0].as_str() {
                "mxv" => pair[1] != "then",
                "git" => !PROSE.contains(&pair[1].as_str()),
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
    } else if code.area() == "restore" || matches!(failure, ArchiveFailure::OriginRefused { .. }) {
        &["restore", "triage"]
    } else {
        &["archive", "--workspace", "triage"]
    };
    given
        .call_for_test(words)
        .render(&mut Cli::command())
        .unwrap()
}

/// Returns each fault of the steps of `failure`, where a `retry` runs
/// `refused`.
fn step_faults(failure: &dyn Failure, refused: Option<&str>) -> Vec<String> {
    let printed = |call: &Call| call.render(&mut Cli::command()).unwrap();
    let mut steps = vec![failure.recovery()];
    steps.extend(failure.alternatives());
    let message = failure.to_string();
    let (mut faults, mut lines) = (Vec::new(), Vec::new());
    for (index, step) in steps.into_iter().enumerate() {
        let (text, then) = match step {
            Recovery::After { repair, then } => (repair, Some(then)),
            Recovery::Run(call) => (String::new(), Some(Then::Run(call))),
            Recovery::Terminal(call) => (String::new(), Some(Then::Terminal(call))),
            Recovery::Retry => (String::new(), Some(Then::Retry)),
            Recovery::Hint(text) => (text, None),
            other @ (Recovery::Program { .. } | Recovery::None { .. } | _) => {
                faults.push(format!("the check does not know {other:?}"));
                continue;
            }
        };
        let beside = format!("{message}\n{text}");
        let line = match &then {
            Some(Then::Terminal(call)) => {
                let line = printed(call);
                if index == 0 {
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
                let line = refused.unwrap_or("the refused command").to_owned();
                faults.extend(unsafe_line(Place::Retry, &line, &beside));
                line
            }
            None | Some(_) => {
                faults.extend(self::faults(&text));
                continue;
            }
        };
        if lines.contains(&line) {
            faults.push(format!("two steps are `{line}`"));
        }
        lines.push(line);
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
                found.extend(step_faults(&case, Some(&refused)));
            }
        }
    }
    for case in cases() {
        if let ArchiveFailure::Unusable { given, .. } = &case {
            let refused = refused(&case, *given);
            found.extend(step_faults(&case, Some(&refused)));
        }
    }
    for case in crate::failures::unfinished::tests::cases() {
        found.extend(step_faults(&case, None));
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
