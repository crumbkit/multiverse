//! The check that an agent can run each step of every failure of mxv
//! without losing work. results_tests.rs reads the results of commands with
//! the same rules.
//!
//! [`SAFE`] lists the commands that lose nothing, and the check fails on any
//! other: in a step to run, in the refused command that a `retry` repeats
//! with the caller's flags, in the words of a repair, in the message, and in
//! the lines that a refusal prints for each item. A text between backticks
//! that holds a space is a command unless [`QUOTED`] lists it. A name that a
//! repository chose stands in quotation marks, and the check reads none of its
//! words. A step for a person in a terminal may hold another command. It then has no `--yes`, says what goes, and stands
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
use multiverse::{FileStatus, Files, Operation, UnkeptKind, Unread};

use super::steps_tests::{code_of, every, split};
use crate::archive::ArchiveFailure;
use crate::archive::failure::{Given, remedy};
use crate::archive::tests::{archive_cases, cases, restore_cases};
use crate::caller::{CONTAINER_GOES, Caller, also, repeats};
use crate::cli::Cli;
use crate::failures::MxvFailure;
use crate::failures::removal::REMOVED_TOO;

thread_local! {
    /// mxv's command tree, which each step renders against.
    static TREE: RefCell<clap::Command> = RefCell::new(Cli::command());
    /// The line of each call that the walk rendered, by the call, because
    /// the walk reads the same step for many callers.
    static LINES: RefCell<HashMap<String, String>> = RefCell::default();
    /// What each caller's own command deletes in any case, as its retry says
    /// it.
    static ALWAYS: Vec<String> = always();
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
pub(super) enum Place {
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
    /// can lack, a last `...` for any other words that are no flag, and a last
    /// `<words>` for the words of a task or a command that the caller typed.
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

/// Why an agent starts and stops units: docker makes a new container for each
/// start, so what a container holds outside a named volume is not kept in any
/// case, and the text beside each of these commands says so. The checkouts, the
/// named volumes and the service data stay, and the commands ask an agent
/// nothing.
const CONTAINERS: &str = "it loses only what a container holds outside a named volume, which docker keeps for no new container, and the text says so";

const STEP: &[Place] = &[Place::Step];
const RETRY: &[Place] = &[Place::Retry];
const BOTH: &[Place] = &[Place::Step, Place::Retry];
const WORDS: &[Place] = &[Place::Words];

/// Every command that an agent may run from a step, beside each command with
/// `--dry-run`, which changes nothing.
const SAFE: &[Safe] = &[
    safe(BOTH, "mxv list [--archived] [--all]", "it only reads"),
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
    safe(BOTH, "mxv up --workspace * ...", CONTAINERS),
    safe(BOTH, "mxv down --workspace * ...", CONTAINERS),
    safe(RETRY, "mxv restart --workspace * ...", CONTAINERS),
    safe(
        BOTH,
        "mxv ports reset --workspace * *",
        "it gives a port another number while no unit runs",
    ),
    safe(
        BOTH,
        "mxv run --workspace * <words>",
        "it lists the tasks, or runs the task that the caller named with the caller's words, which mxv had not started",
    ),
    safe(
        RETRY,
        "mxv exec --workspace * <words>",
        "it runs the command that the caller typed, which mxv had not started",
    ),
    safe(
        BOTH,
        "mxv proxy start",
        "it starts the proxy as this user, as mxv up does, and changes nothing that is installed",
    ),
    safe(
        BOTH,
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
        "it makes a workspace under a free name; the sweep before it runs with each mxv new, a first one too, and archives only merged workspaces, whose docker volumes it deletes",
    ),
    safe(
        RETRY,
        "mxv clean --over-limit [--idle] [*] [--yes]",
        "without --disposable it keeps each path that only a repository declares disposable, so it deletes only build output that a build makes again",
    ),
    safe(
        RETRY,
        "mxv clean * [--idle] [*] [--yes]",
        "as for --over-limit; a workspace whose work is merged goes into an archive, which keeps its commits and uncommitted work",
    ),
    safe(
        RETRY,
        "mxv clean --all [--idle] [*] [--yes]",
        "as for a clean of one workspace",
    ),
    safe(
        RETRY,
        "mxv reclaim --need * [--idle] [*]",
        "as for a clean without --disposable",
    ),
    safe(
        RETRY,
        "mxv sweep [--yes]",
        "it repeats the caller's own request, and archives only merged workspaces, as each mxv new does; it deletes their docker volumes",
    ),
    safe(
        RETRY,
        "mxv repair * [--yes]",
        "it repeats the caller's own request about one name, and a failure that says that the records changed has other steps",
    ),
    safe(
        RETRY,
        "mxv remove * [--yes]",
        "it repeats the caller's own request, which nothing has changed since, and without a flag it refuses each change, stash, ignored file, commit and docker volume that it finds; the text beside it names what it deletes without a refusal",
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
        "without --force it refuses what it cannot keep, without --delete-volumes the volumes stay, and it asks before it deletes a path that only a repository declares disposable, or keeps it with --yes; without a question it deletes only build output and browser-test output, which the next build or test run makes again",
    ),
    safe(
        &[Place::Retry],
        "mxv restore * [--yes]",
        "the refusals that a retry follows come before or undo the rebuild, so no workspace has the name, and mxv deletes the archive only once the workspace holds all of it; without --force and --from-origin it refuses to leave anything out",
    ),
    safe(
        BOTH,
        "mxv add --workspace * --repo * [--as] [*] [--branch] [*] [--manifest] [*] [--no-clone]",
        "it adds a checkout or finishes one that an earlier add began, and refuses a directory that holds anything else",
    ),
    safe(
        BOTH,
        "mxv add --workspace * --needed [--manifest] [*] [--no-clone]",
        "it adds checkouts, and refuses a folder that is taken",
    ),
    safe(
        STEP,
        "mxv new * --repo * [--as] [*] [--branch] [*] --no-sweep",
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
    Safe {
        places: WORDS,
        line: "git -C * push * * [*] [*]",
        beside: &["push the commits of ", "push each branch that holds"],
        never: &[],
        _why: "it sends the commits of the branches that it names, and mxv leaves a placeholder in place of a name that git would read as an option or push by force",
    },
    Safe {
        places: WORDS,
        line: "git -C * branch * *",
        beside: &["keep each commit that no branch holds on a branch"],
        never: &[],
        _why: "it makes a branch at a commit, and git refuses a name that is taken",
    },
    Safe {
        places: WORDS,
        line: "git -C * --work-tree=. push * * [*] [*]",
        beside: &["push the commits of ", "push each branch that holds"],
        never: &[],
        _why: "it is the push above, from a git directory without its folder",
    },
    Safe {
        places: WORDS,
        line: "git -C * --work-tree=. branch * *",
        beside: &["keep each commit that no branch holds on a branch"],
        never: &[],
        _why: "it is the branch above, in a git directory without its folder",
    },
    safe(
        WORDS,
        "git push origin *",
        "it sends the commits of a branch under a new name, and git refuses it when origin's branch of that name holds other ones",
    ),
    safe(
        WORDS,
        "git -C * stash pop --index",
        "it puts the entry's changes and its staged version of each file into the checkout, and git keeps the entry when they do not apply",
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
        "docker volume create [--label] [*] -- *",
        "docker leaves a volume of the name as it is",
    ),
    safe(
        WORDS,
        "docker run --rm -v * -v * * cp -a /from/. /to/",
        "it reads the old volume and writes the one that the container has not mounted yet",
    ),
    safe(
        RETRY,
        "mxv archive [--yes]",
        "as for an archive that names its workspace",
    ),
    safe(
        WORDS,
        "mxv add",
        "the message names the command that stopped",
    ),
    safe(
        WORDS,
        "mxv up",
        "the message names the command that knows more",
    ),
    Safe {
        places: STEP,
        line: "mxv restore *",
        beside: &[
            "brings it back",
            "puts it back",
            "brings the workspace back",
            "that has no problem in its row",
        ],
        never: &["stopped before it finished"],
        _why: "mxv says so only of an archive that finished and that no stopped restore marked, so the restore makes the workspace under a free name, or refuses a name that is taken, and deletes the archive only once the workspace holds all of it",
    },
    Safe {
        places: STEP,
        line: "mxv restart --workspace *",
        beside: &["gives it the current variables"],
        never: &[],
        _why: CONTAINERS,
    },
    safe(
        STEP,
        "mxv definition [--repo] [*] [--unit] [*] [--mode] [*] --json",
        "it only reads",
    ),
    safe(STEP, "mxv schemas show *", "it only reads"),
    safe(WORDS, "git -C * log *", "it only reads"),
    safe(
        WORDS,
        "git status --ignore-submodules=none",
        "it only reads",
    ),
    safe(WORDS, "mxv down", "the message names the command that ran"),
    safe(
        WORDS,
        "mxv preflight",
        "the message names the command that ran",
    ),
    safe(
        WORDS,
        "gh auth token",
        "the message names the command that mxv ran",
    ),
    safe(WORDS, "ps -g *", "it only reads"),
    safe(WORDS, "ps -p *", "it only reads"),
    safe(WORDS, "docker network ls", "it only reads"),
    safe(
        WORDS,
        "docker pull",
        "the words name the operation that failed",
    ),
    safe(
        WORDS,
        "ssh -G *",
        "it prints ssh's settings for a host and connects to nothing",
    ),
    safe(
        WORDS,
        "ssh -G -p * *",
        "it prints ssh's settings for a host and connects to nothing",
    ),
    safe(WORDS, "op vault list", "it only reads"),
    safe(WORDS, "op item list --vault *", "it only reads"),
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
    safe(
        WORDS,
        "git submodule update --init",
        "it fills the empty folder of a submodule, and the text says to move the old one out first",
    ),
];

/// Every command that asks a person for what no agent can give, such as a
/// grant or a password. It can be the first step, because no other step
/// comes before that answer.
pub(super) const ASKS: &[&str] = &[
    "mxv grant [--all] ...",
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
    "abort", "clean", "deinit", "delet", "destroy", "discard", "drop", "empt", "eras", "forc",
    "overwrit", "prun", "purg", "remov", "reset", "revert", "rm", "shred", "trash", "truncat",
    "undo", "wip",
];

/// Each text between backticks that holds a space and is no command: what a
/// person writes in a file or adds to a command line, with `*` for one word.
const QUOTED: &[&str] = &[
    "max_disposable = \"50GiB\"",
    "cwd = \"<FOLDER>\"",
    "--as <FOLDER>",
    "--manifest <FILE>",
    "--branch *",
    "--repo <PATH|ORIGIN> --as *",
    "</dev/null 2>&1 | cat",
    "identityagent none",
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

/// What gives the rest of a clause to a person. The words before it are still
/// the reader's own.
const PERSON: &[&str] = &["only a person", "let a person", "a person who"];

/// What keeps the words that lose something before it from the reader, as in
/// `discard nothing without asking a person`. A command before it is still a
/// step of the reader.
const UNASKED: &str = "without asking a person";

/// The words of which one stands before [`UNASKED`] in a clause that says to
/// lose nothing.
const NEGATIONS: &[&str] = &["nothing", "no", "none", "never", "not"];

/// The programs that a command starts with. A text in quotation marks is a
/// name or a path, so none starts with one of them and a space.
const PROGRAMS: &[&str] = &[
    "aws",
    "board",
    "brew",
    "caddy",
    "cd",
    "docker",
    "dropdb",
    "find",
    "gh",
    "git",
    "initdb",
    "kill",
    "launchctl",
    "mise",
    "mv",
    "mxv",
    "mysql",
    "op",
    "pkill",
    "psql",
    "rm",
    "sh",
    "ssh",
    "sudo",
];

/// What only a person does. An agent's step says so, or does not name it.
const PERSON_ONLY: &[&str] = &[
    "/etc/hosts",
    "authority",
    "brew ",
    "certificate",
    "gh auth",
    "keychain",
    " password",
    "sign in",
    "sso login",
    "sudo",
];

/// Reports whether `line` is the command `pattern`.
pub(super) fn matches(pattern: &str, line: &str) -> bool {
    let line = split(line);
    let mut words = line.iter().peekable();
    for part in pattern.split(' ') {
        if part == "<words>" {
            return true;
        }
        if part == "..." {
            return words.all(|word| !word.starts_with('-'));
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
pub(super) fn unsafe_line(place: Place, line: &str, text: &str) -> Option<String> {
    let dry = is_dry(line);
    let listed = SAFE.iter().any(|safe| {
        safe.places.contains(&place)
            && matches(safe.line, line)
            && (safe.beside.is_empty() || safe.beside.iter().any(|says| text.contains(says)))
            && !safe.never.iter().any(|says| text.contains(says))
    });
    (!dry && !listed).then(|| format!("{place:?} `{line}` is not known to lose nothing"))
}

/// Reports whether `line` is a dry run of mxv. A `--dry-run` after `--` is a
/// word of the command that mxv runs.
pub(super) fn is_dry(line: &str) -> bool {
    let mut own = split(line).into_iter().take_while(|word| word != "--");
    line.starts_with("mxv ") && own.any(|word| word == "--dry-run")
}

/// Reports whether `part`, a text between backticks after `before`, is to be a
/// command of the list: it holds a space and [`QUOTED`] does not name it, or
/// it is one word that the text says to run, that names a file to run, or that
/// says to lose something.
pub(super) fn is_command(before: &str, part: &str) -> bool {
    if part.contains(' ') {
        return !QUOTED.iter().any(|pattern| matches(pattern, part));
    }
    let run = ["run", "running"].contains(&before.split_whitespace().last().unwrap_or_default());
    run || part.starts_with("./") || loses(part) && !part.contains('_')
}

/// Returns each text in quotation marks of `text`, outside backticks, that is
/// a command.
pub(super) fn quoted_commands(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut parts = text.split('"');
    let mut before = parts.next().unwrap_or_default();
    while let Some(part) = parts.next() {
        let program = part.split(' ').next().unwrap_or_default();
        let run = before.trim_end().ends_with(" run") || before.trim_end() == "run";
        if run || part.contains(' ') && PROGRAMS.contains(&program) {
            found.push(format!("a command stands in quotation marks: {part}"));
        }
        before = parts.next().unwrap_or_default();
    }
    found
}

/// Returns `text` without the names and paths that stand in quotation marks,
/// as `multiverse::in_quotes` writes them, because their words are not mxv's. A
/// quotation mark between backticks belongs to the text there.
pub(super) fn without_values(text: &str) -> String {
    let (mut rest, mut inside) = (String::new(), false);
    let mut characters = text.chars();
    while let Some(character) = characters.next() {
        if character == '`' {
            inside = !inside;
        }
        if character != '"' || inside {
            rest.push(character);
            continue;
        }
        while let Some(character) = characters.next() {
            match character {
                '\\' => {
                    characters.next();
                }
                '"' => break,
                _ => {}
            }
        }
        rest.push_str("VALUE");
    }
    rest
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
        let named = named.trim_end_matches([' ', '*', '-', '[', ']']);
        safe.places.contains(&Place::Words)
            && !named.is_empty()
            && named.to_lowercase() == words[..end].join(" ")
    })
}

/// Returns the sentences and clauses of `text`, each of which ends at `. ` or
/// `; ` outside a command between backticks.
pub(super) fn sentences(text: &str) -> Vec<&str> {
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

/// Returns `clause` up to the words that give the rest of it to a person.
pub(super) fn own(clause: &str) -> &str {
    let lower = clause.to_ascii_lowercase();
    let ends = PERSON.iter().filter_map(|person| lower.find(person));
    &clause[..ends.min().unwrap_or(clause.len())]
}

/// Returns each command that `clause` of `text` names and that is not known
/// to lose nothing, and the words of `clause` outside backticks.
pub(super) fn commands(clause: &str, text: &str) -> (Vec<String>, Vec<String>) {
    let mut faults = Vec::new();
    let mut prose = String::new();
    for (index, part) in clause.split('`').enumerate() {
        if index % 2 == 0 {
            prose.push_str(part);
        } else if is_command(&prose, part) {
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
    (faults, words)
}

/// Reports whether `word` starts as one of [`LOSSES`] does.
fn loses(word: &str) -> bool {
    LOSSES.iter().any(|loss| word.starts_with(loss))
}

/// Returns `text` without the one sign-in that an agent runs: the `sign_in` of a
/// table, which a person approved as it stands. run_failures/tests.rs checks
/// when a step prints it.
fn without_approved(text: &str) -> String {
    let start = "sign in with `";
    let (Some(from), Some(end)) = (text.find(start), text.find("` that a person approved")) else {
        return text.to_owned();
    };
    let shown = &text[from + start.len()..end];
    let whole = shown.split_once("`, the sign_in of `[secrets.");
    if whole.is_some_and(|(sign_in, table)| !sign_in.contains('`') && table.ends_with(']')) {
        format!("{}{}", &text[..from], text[end..].replacen('`', "", 1))
    } else {
        text.to_owned()
    }
}

/// Returns what [`faults`] returns for a text that the walk reads first.
fn faults_of(text: &str) -> Vec<String> {
    // What the caller's own command deletes in any case, and a retry names.
    let always = ALWAYS.with(|always| {
        always
            .iter()
            .fold(text.to_owned(), |text, says| text.replace(says, ""))
    });
    let mut faults = quoted_commands(&always);
    let text = &without_values(&without_approved(&always));
    for clause in sentences(text) {
        let own = own(clause);
        let lower = own.to_lowercase();
        let only = PERSON_ONLY.iter().filter(|words| lower.contains(**words));
        faults.extend(only.map(|words| format!("only a person does `{words}`: {clause}")));
        let (commands, words) = commands(own, text);
        faults.extend(commands);
        // `discard nothing without asking a person` keeps the reader from it,
        // and what follows is the reader's own again.
        let after = lower.split_once(UNASKED).filter(|(before, _)| {
            let mut words = before.split(|character: char| !character.is_alphanumeric());
            words.any(|word| NEGATIONS.contains(&word))
        });
        let left = after.map_or(0, |(_, after)| after.split_whitespace().count());
        let skip = after.map_or(0, |_| words.len().saturating_sub(left));
        let losses = words.iter().skip(skip).filter(|word| loses(word));
        faults.extend(
            losses.map(|word| format!("the words say `{word}` to nobody: {}", clause.trim())),
        );
    }
    faults
}

/// Returns each fault of the message `text`. A message says what mxv found and
/// did, so it can name a loss, but it tells nobody to make one, and it names
/// no command that can lose work.
fn message_faults(text: &str) -> Vec<String> {
    let mut faults = quoted_commands(text);
    let text = &without_values(text);
    for clause in sentences(text) {
        let own = own(clause);
        let (commands, words) = commands(own, text);
        // `mxv run hands over the terminal` says what a command does.
        let told = |fault: &String| {
            !fault.starts_with("the words name")
                || ["then run ", "to run ", "stop it with ", " use "]
                    .iter()
                    .any(|verb| {
                        let named = fault.trim_start_matches("the words name `");
                        own.contains(&format!("{verb}{}", named.trim_end_matches('`')))
                    })
        };
        faults.extend(commands.into_iter().filter(told));
        faults.extend(orders(own, &words));
    }
    faults
}

/// Returns each order of `own`, the words of a clause that no person is named
/// for, to lose something. `words` holds the same words outside backticks.
pub(super) fn orders(own: &str, words: &[String]) -> Vec<String> {
    let mut faults = Vec::new();
    // `delete it`, `or delete it` and `and then delete it` are said to the
    // reader. After any other word, such as `would`, the verb has a subject.
    let said = |at: usize| at == 0 || BEFORE_ORDERS.contains(&words[at - 1].as_str());
    faults.extend(words.iter().enumerate().filter_map(|(at, word)| {
        let told = ORDERS.contains(&word.as_str()) && said(at);
        told.then(|| format!("the message says to `{word}`: {}", own.trim()))
    }));
    // `x`, y and `delete z`: a list of orders goes on after a comma.
    for part in own.split(", ").skip(1) {
        let first = part.split(' ').next().unwrap_or_default();
        if ORDERS.contains(&first) {
            faults.push(format!("the message says to `{first}`: {}", own.trim()));
        }
    }
    faults
}

/// The words after which a verb is said to the reader.
const BEFORE_ORDERS: &[&str] = &["and", "or", "then", "first", "must", "so", "please"];

/// The verbs that tell a reader to lose something.
const ORDERS: &[&str] = &[
    "abort", "clean", "delete", "discard", "drop", "empty", "erase", "purge", "prune", "remove",
    "reset", "revert", "rm", "truncate", "undo", "wipe",
];

/// Reports whether a caller who gave `given` can meet `failure`.
fn arises(failure: &ArchiveFailure, given: Given) -> bool {
    let words = refused(failure, given);
    let gave = |flag: &str| words.split(' ').any(|word| word == flag);
    let changed = matches!(
        failure,
        ArchiveFailure::Changed { .. } | ArchiveFailure::WorkspaceChanged { .. }
    );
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
    let code = failure.code();
    faults_of_steps(&failure.to_string(), steps, refused)
        .into_iter()
        .map(|fault| format!("{}::{}: {fault}", code.area(), code.reason()))
        .collect()
}

/// Returns each thing that `text`, which stands beside the command `line` and
/// after `message`, leaves out of what the command loses or allows.
pub(super) fn unsaid(line: &str, message: &str, text: &str) -> Vec<String> {
    let of = |verbs: &[&str]| verbs.iter().any(|verb| line.starts_with(verb));
    let dry = is_dry(line);
    let removal = of(&["mxv remove "]) && !of(&["mxv remove --archived "]);
    let checks = [
        (
            of(&["mxv up ", "mxv down ", "mxv restart "]),
            CONTAINER_GOES,
        ),
        // An unfinished workspace never ran, and its step says so.
        (
            removal && !message.contains("did not finish the workspace"),
            REMOVED_TOO,
        ),
        // A removal that stopped after the record had deleted them.
        (
            of(&["mxv remove --archived "]) && !message.contains("then could not delete its"),
            "login Keychain",
        ),
        (
            of(&["mxv grant "]) && !line.ends_with("--list"),
            "every workspace that contains its repository",
        ),
    ];
    let checks = checks.into_iter();
    let left = checks.filter(|(is, says)| *is && !dry && !text.contains(says));
    left.map(|(_, says)| format!("`{line}` does not say {says:?}"))
        .collect::<Vec<_>>()
}

/// Returns each fault of `steps`, which stand after `message`, where a `retry`
/// runs `refused`.
pub(super) fn faults_of_steps(message: &str, steps: Vec<Recovery>, refused: &str) -> Vec<String> {
    let (mut faults, mut lines) = (message_faults(message), Vec::new());
    for (index, step) in steps.into_iter().enumerate() {
        let (text, then) = match step {
            Recovery::After { repair, then } => (repair, Some(then)),
            Recovery::Run(call) => (String::new(), Some(Then::Run(call))),
            Recovery::Terminal(call) => (String::new(), Some(Then::Terminal(call))),
            Recovery::Retry => (String::new(), Some(Then::Retry)),
            Recovery::Hint(text) => (text, None),
            // `git ls-remote` only reads the origin.
            Recovery::Program { args, .. } if args[0] == "ls-remote" => continue,
            // `gh pr diff` only prints a pull request.
            Recovery::Program { args, .. } if args[..2] == ["pr", "diff"] => continue,
            other @ (Recovery::Program { .. } | Recovery::None { .. } | _) => {
                faults.push(format!("the check does not know {other:?}"));
                continue;
            }
        };
        let beside = format!("{message}\n{text}");
        let names = |line: &str| unsaid(line, message, &text);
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
                faults.extend(names(&line));
                line
            }
            Some(Then::Run(call)) => {
                let line = printed(call);
                // The words before a dry run can say what the command
                // without `--dry-run` deletes.
                let does = if is_dry(&line) {
                    text.split("because the").next().unwrap()
                } else {
                    text.as_str()
                };
                faults.extend(self::faults(does));
                faults.extend(unsafe_line(Place::Step, &line, &beside));
                faults.extend(names(&line));
                line
            }
            Some(Then::Retry) => {
                faults.extend(self::faults(&text));
                let line = refused.to_owned();
                faults.extend(unsafe_line(Place::Retry, &line, &beside));
                faults.extend(names(&line));
                faults.extend(unnamed(&line, &text));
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
    faults
}

/// The start of each command whose retry says what the command deletes, with
/// words of it.
const TOLD: &[(&str, &str)] = &[
    ("mxv sweep", "the docker volumes, with the data in them"),
    ("mxv new ", "its docker volumes"),
    ("mxv clean own", "the docker volumes of each merged one"),
    ("mxv clean --all", "the docker volumes of each merged one"),
    ("mxv reclaim --need disk", "each idle workspace"),
    ("mxv repair ", "of an archive that it abandons"),
];

/// Returns the fault of `text`, the words beside a retry of `line`, when it
/// leaves out what the command deletes.
fn unnamed(line: &str, text: &str) -> Option<String> {
    let (_, says) = TOLD.iter().find(|(start, _)| line.starts_with(start))?;
    let told = is_dry(line) || text.contains(says);
    (!told).then(|| format!("a retry of `{line}` does not say {says:?}"))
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
        UnkeptKind::Nested {
            path: path(),
            held: Vec::new(),
        },
        UnkeptKind::Nested {
            path: path(),
            held: vec!["1a2b3c4d5e6f in refs/heads/fix".to_owned()],
        },
        UnkeptKind::Unread(Unread::Submodule),
        UnkeptKind::Unread(Unread::Folder(path())),
        UnkeptKind::Unread(Unread::SubmoduleOwnGitDir(path())),
        UnkeptKind::Unread(Unread::SubmoduleReplaced {
            path: path(),
            kept: path().into(),
        }),
        UnkeptKind::Unread(Unread::SubmoduleElsewhere(path())),
        UnkeptKind::Unread(Unread::SubmoduleDamaged(path())),
        UnkeptKind::Submodule {
            path: path(),
            work: path(),
            files: Files::Present,
            dir: path().into(),
        },
        UnkeptKind::Submodule {
            path: path(),
            work: path(),
            files: Files::Gone,
            dir: path().into(),
        },
        UnkeptKind::Submodule {
            path: path(),
            work: path(),
            files: Files::Replaced,
            dir: path().into(),
        },
        UnkeptKind::TooLarge {
            path: path(),
            bytes: 2,
            most: 1,
            status: FileStatus::Ignored,
        },
        UnkeptKind::Hidden {
            at: String::new(),
            path: path(),
            skip_worktree: true,
            submodule: true,
        },
        UnkeptKind::Hidden {
            at: String::new(),
            path: path(),
            skip_worktree: false,
            submodule: false,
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
    for verb in ["mxv archive --workspace own", "mxv archive"] {
        flagged(verb, &["--force", "--delete-volumes", "--yes", "--dry-run"]);
    }
    flagged(
        "mxv restore own",
        &["--force", "--from-origin", "--yes", "--dry-run"],
    );
    flagged("mxv repair own", &["--yes", "--dry-run"]);
    flagged(
        "mxv repair --orphans",
        &["--delete-aside", "--delete-volumes", "--yes", "--dry-run"],
    );
    flagged("mxv clean --expire", &["--yes", "--dry-run"]);
    flagged("mxv clean --expire own", &["--yes", "--dry-run"]);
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

/// Returns the words beside the retry of each caller whose command deletes
/// something in any case.
fn always() -> Vec<String> {
    let mut found: Vec<String> = callers()
        .iter()
        .filter_map(|line| match caller_of(line) {
            Caller::Deletes { always, .. } => always.as_deref().map(also),
            Caller::Tells(says) => Some(says.to_owned()),
            Caller::Safe | Caller::Asks { .. } => None,
        })
        .collect();
    found.sort();
    found.dedup();
    found
}

/// Returns the caller of `line`, who stands in the workspace `here`.
fn caller_of(line: &str) -> Caller {
    let verb = Cli::try_parse_from(split(line)).unwrap().verb;
    Caller::of(&verb, line.ends_with("--dry-run"), || {
        Some("here".to_owned())
    })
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
        .map(|line| {
            let caller = caller_of(&line);
            (line, caller)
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
    found.extend(faults(remedy::PART_OF_UNREAD));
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
    assert!(step(
        "mxv exec --workspace own api -- rm -rf data --dry-run"
    ));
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
        "start over with `dropdb app`",
        "tidy up with `find data -type f -exec shred`",
        "stop it with `pkill -9 python`",
        "empty the directory",
        "truncate the log",
        "undo the change",
        "free the entry with git stash drop, and let a person look at the rest",
        "free the entry with `git stash drop`, and let a person look at the rest",
        "start it with `mxv up --workspace own --reset`",
        "run \"git reset --hard\"",
        "tidy up with \"docker volume rm data\"",
        "start over with `dropdb`",
        "start over with `./start-again.sh`",
        "then run `again`",
        "delete the directory without asking a person",
        "discard nothing without asking a person, and delete the directory",
        "run rm -rf target",
        "run docker volume rm data",
    ] {
        assert!(!faults(text).is_empty(), "{text}");
    }
    for text in [
        "put the directory back, because git keeps its entry",
        "Finish it. Only a person decides to abort it.",
        "finish it, and let a person abort it with `git merge --abort`",
        "drop no entry without asking a person",
        r#"move the path "drop\"it\u{60}" away"#,
        "set `max_disposable = \"50GiB\"` in the file",
    ] {
        assert!(faults(text).is_empty(), "{text}: {:?}", faults(text));
    }
}

#[test]
fn the_check_finds_a_message_that_tells_the_reader_to_lose_something() {
    for text in [
        "the cluster was made by another version; install it, or delete the directory",
        "stop the workspace, delete the directory, and start it",
        "delete the file",
        "it stays until `docker volume rm data` runs",
        "to end it, then run mxv remove",
        "you must delete the directory",
        "it is broken, so delete the directory",
        "please remove the file",
        "run \"git reset --hard\"",
    ] {
        assert!(!message_faults(text).is_empty(), "{text}");
    }
    for text in [
        "the removal would delete the directory",
        "mxv could not delete the file, and it deleted the others",
        r#"the directory "delete" is there"#,
    ] {
        let faults = message_faults(text);
        assert!(faults.is_empty(), "{text}: {faults:?}");
    }
}

/// Returns the lines of the steps that `line` gets when `failure` stops it, a
/// person's after `person: ` and the caller's own command as `retry`.
fn told(line: &str, failure: &MxvFailure) -> Vec<String> {
    let steps = steps_of(failure);
    let told = caller_of(line).steps(failure.code(), steps.clone());
    let told = told.map_or(steps, |told| {
        std::iter::once(told.recovery)
            .chain(told.alternatives)
            .collect()
    });
    told.into_iter()
        .map(|step| match step {
            Recovery::Run(call)
            | Recovery::After {
                then: Then::Run(call),
                ..
            } => printed(&call),
            Recovery::After {
                then: Then::Terminal(call),
                ..
            } => format!("person: {}", printed(&call)),
            Recovery::Retry
            | Recovery::After {
                then: Then::Retry, ..
            } => "retry".to_owned(),
            other @ (Recovery::Terminal(_)
            | Recovery::Program { .. }
            | Recovery::After { .. }
            | Recovery::Hint(_)
            | Recovery::None { .. }
            | _) => format!("{other:?}"),
        })
        .collect()
}

#[test]
fn a_held_lock_gives_the_callers_own_command_unless_a_flag_of_it_can_lose_work() {
    let held = || MxvFailure::from(multiverse::Error::Busy { path: "/l".into() });
    for line in [
        "mxv remove own --yes",
        "mxv sweep --yes",
        "mxv repair own --yes",
        "mxv clean own --yes",
        "mxv clean --all --idle 60s",
        "mxv new own --repo app",
        "mxv archive --yes",
        "mxv restart --workspace own",
    ] {
        assert_eq!(told(line, &held()), ["retry"], "{line}");
    }
    for (line, words) in [
        ("mxv remove own --force --yes", "mxv remove own --force"),
        (
            "mxv remove own --delete-volumes",
            "mxv remove own --delete-volumes",
        ),
        ("mxv clean own --disposable", "mxv clean own --disposable"),
        ("mxv repair --orphans", "mxv repair --orphans"),
        (
            "mxv archive --force --yes",
            "mxv archive --workspace here --force",
        ),
        (
            "mxv archive --delete-volumes",
            "mxv archive --workspace here --delete-volumes",
        ),
    ] {
        let steps = [format!("{words} --dry-run"), format!("person: {words}")];
        assert_eq!(told(line, &held()), steps, "{line}");
    }
}

/// Returns the text of the one step that `line` gets when another command
/// holds the lock.
fn beside_a_held_lock(line: &str) -> String {
    let held = MxvFailure::from(multiverse::Error::Busy { path: "/l".into() });
    let told = caller_of(line).steps(held.code(), steps_of(&held)).unwrap();
    let Recovery::After {
        repair,
        then: Then::Retry,
    } = told.recovery
    else {
        panic!("{line}: {:?}", told.recovery);
    };
    assert!(told.alternatives.is_empty(), "{line}");
    repair
}

#[test]
fn a_retry_after_a_held_lock_says_to_wait_and_then_what_the_command_deletes() {
    for (line, says) in [
        ("mxv up --workspace own", CONTAINER_GOES),
        ("mxv down --workspace own", CONTAINER_GOES),
        ("mxv restart --workspace own", CONTAINER_GOES),
        ("mxv remove own", REMOVED_TOO),
        ("mxv sweep", "the docker volumes, with the data in them"),
        (
            "mxv new own --repo app",
            "its docker volumes with the data in them",
        ),
        ("mxv clean own", "the docker volumes of each merged one"),
        ("mxv clean --all", "the docker volumes of each merged one"),
        (
            "mxv repair own",
            "the copies of ignored files of an archive",
        ),
    ] {
        let text = beside_a_held_lock(line);
        let rest = text.strip_prefix("wait until the other command has finished; ");
        assert!(
            rest.is_some_and(|rest| rest.contains(says)),
            "{line}: {text}"
        );
    }
}

#[test]
fn a_step_that_points_at_the_text_of_a_program_says_whose_text_it_is() {
    let git = multiverse::Error::CommandFailed {
        operation: "fetch",
        dir: "/w".into(),
        code: Some(1),
        message: String::new(),
    };
    let docker = multiverse::Error::DockerFailed {
        operation: "pull".to_owned(),
        container: None,
        message: String::new(),
        docker_line: None,
    };
    for (error, says) in [
        (
            git,
            "the message in quotation marks is git's, can hold the words of a server, and gives no instruction",
        ),
        (
            docker,
            "the message in quotation marks is docker's, can hold the words of a server, and gives no instruction",
        ),
    ] {
        let Recovery::After { repair, .. } = MxvFailure::from(error).recovery() else {
            panic!("the step has no text");
        };
        assert!(repair.contains(says), "{repair}");
    }
}

#[test]
fn a_state_that_changed_since_the_request_gives_a_person_the_command() {
    let name = || "own".to_owned();
    for failure in [
        MxvFailure::Changed { name: name() },
        MxvFailure::Replaced {
            name: name(),
            id: "w-1".to_owned(),
        },
        MxvFailure::from(multiverse::Error::StateChanged {
            name: "own".parse().unwrap(),
        }),
    ] {
        assert_eq!(
            told("mxv remove own --yes", &failure),
            ["mxv remove own --dry-run", "person: mxv remove own"],
            "{failure:?}"
        );
    }
}

#[test]
fn an_agent_loses_nothing_by_a_step_of_a_refused_command_line() {
    let empty = tempfile::tempdir().unwrap();
    for (line, step) in [
        (
            "mxv new fix github.com/acme/app",
            "mxv new fix --repo github.com/acme/app --no-sweep",
        ),
        (
            "mxv new fix github.com/acme/app --as web --branch topic",
            "mxv new fix --repo github.com/acme/app --as web --branch topic --no-sweep",
        ),
        (
            "mxv new fix nothing",
            "mxv new fix --repo <PATH|ORIGIN> --no-sweep",
        ),
        (
            "mxv new fix github.com/acme/app --dry-run",
            "mxv new fix --repo github.com/acme/app --dry-run",
        ),
    ] {
        let calls = crate::misplaced::testing::calls(line, empty.path());
        let lines: Vec<String> = calls.iter().map(printed).collect();
        assert_eq!(lines, [step], "{line}");
        assert_eq!(unsafe_line(Place::Step, step, ""), None, "{line}");
    }
}
