//! Every text of the expiry of archives, in one place: the reasons of the
//! rows of `mxv clean --expire`, its question and its notes, the line of `mxv
//! clean --all`, and the reasons in the column `EXPIRES`.

use std::time::Duration;

use multiverse::health::Problem;
use multiverse::{Archive, Held, Unexpired, in_quotes};

use super::Due;
use crate::archive::{and_list, counted};
use crate::calls;
use crate::question::ending::most_of;
use crate::rows::text_of_problem;

/// What goes with each archive, after `with ` or `go `, for the note and for a
/// failure's next step.
pub(crate) const WITH_EACH: &str = "its pins, docker volumes, ignored files and service data, and the secrets saved for its workspace in the login Keychain";

/// The line of an archive that has service data.
const SERVICE_DATA: &str = "service data, such as its local databases";

/// Returns the line of a dry run and of a run with `--yes` that names what
/// goes with each archive. mxv reads no Keychain before it deletes, so no line
/// says whether an archive has saved secrets.
pub(super) fn with_each() -> String {
    format!("With each archive go {WITH_EACH}.")
}

/// Returns the line that counts the `count` secrets that a run deleted.
pub(super) fn secrets(count: usize) -> String {
    format!(
        "mxv deleted {} from the login Keychain.",
        counted(count, "secret", "secrets")
    )
}

/// Returns `length` in days, or in a smaller unit when it is no whole number
/// of days, such as `30d` or `36h`, so two ages near a month differ.
pub(super) fn length(length: Duration) -> String {
    let seconds = length.as_secs();
    let (name, unit) = UNITS
        .iter()
        .find(|(_, unit)| seconds >= *unit && seconds.is_multiple_of(*unit))
        .unwrap_or(&("s", 1));
    format!("{}{name}", seconds / unit)
}

/// The units of a length, each with the seconds it holds.
const UNITS: [(&str, u64); 4] = [("d", 86_400), ("h", 3_600), ("m", 60), ("s", 1)];

/// Returns `age` in its largest whole unit up to a day, such as `34d`.
fn age_text(age: Duration) -> String {
    let seconds = age.as_secs();
    let (name, unit) = UNITS
        .iter()
        .find(|(_, unit)| seconds >= *unit)
        .unwrap_or(&("s", 1));
    format!("{}{name}", seconds / unit)
}

/// Returns `length` as the question writes it: whole days in words, such as
/// `34 days`, and any other length as [`length`] gives it.
fn in_words(whole: Duration) -> String {
    let (seconds, (_, day)) = (whole.as_secs(), UNITS[0]);
    match seconds / day {
        1.. if seconds.is_multiple_of(day) => counted_days(seconds / day),
        _ => length(whole),
    }
}

/// Returns `age` as the question writes it: in days, or below a day as
/// [`age_text`] gives it.
fn age_in_words(age: Duration) -> String {
    match age.as_secs() / UNITS[0].1 {
        0 => age_text(age),
        days => counted_days(days),
    }
}

/// Returns `days` with its unit in words.
fn counted_days(days: u64) -> String {
    format!("{days} {}", if days == 1 { "day" } else { "days" })
}

/// Returns the reason of the row of an archive that is `age` old and that the
/// run deletes.
pub(super) fn expired(age: Duration, retain: Duration) -> String {
    format!(
        "archived {} ago, longer than retain ({})",
        age_text(age),
        length(retain)
    )
}

/// Returns the reason of the row of an archive that is `age` old and stays,
/// because of `why`.
pub(super) fn kept(age: Duration, why: &str) -> String {
    format!("archived {} ago, but {why}", age_text(age))
}

/// Returns the reason of the row of a named archive that is `age` old and not
/// older than `retain`.
pub(super) fn young(age: Duration, retain: Duration) -> String {
    format!(
        "archived {} ago, not longer than retain ({})",
        age_text(age),
        length(retain)
    )
}

/// The reason of the row of a named archive whose time lies ahead of the
/// clock.
pub(super) const AHEAD: &str =
    "its time lies ahead of this machine's clock, so mxv cannot tell how old it is";

/// Returns the reason of the row of a named archive that is `age` old while
/// `retain` is zero.
pub(super) fn off(age: Duration) -> String {
    kept(age, OFF.trim_end_matches('.'))
}

/// The reason of the row of an archive whose record was gone when the run came
/// to delete it.
pub(super) const GONE: &str = "it was no longer there, so this run deleted nothing";

/// Returns the note of `mxv list --archived` when `failure`, such as one of
/// the config file, keeps mxv from knowing when an archive expires.
pub(super) fn unknown(failure: &str) -> String {
    format!("mxv cannot tell when an archive expires: {failure}")
}

/// Returns why the archive `name` does not expire.
pub(super) fn unexpired(name: &str, why: &Unexpired) -> String {
    let repair = calls::ticked(&calls::repair(name));
    match why {
        Unexpired::Holds(held) if held.contains(&Held::StoppedRestore) => {
            broken(&text_of_problem(&Problem::RestoreStopped, name))
        }
        Unexpired::Holds(held) => holds(held),
        Unexpired::HalfMoved(other) => format!(
            "mxv stopped while it moved the archive to its dated name, so the record {other} holds it too; {repair} finishes the move"
        ),
        Unexpired::UsedByWorkspace(other) => {
            format!("its docker volumes and its service data belong to the live workspace {other}")
        }
        Unexpired::UsedByArchive(other) => {
            format!("its docker volumes and its service data belong to the archive {other} too")
        }
        Unexpired::Unreadable { reason } => {
            format!("mxv cannot read a record that could name the same data: {reason}")
        }
    }
}

/// Returns why an archive stays when mxv could not find out what it holds.
pub(super) fn unchecked(error: &str) -> String {
    format!("mxv could not check what it holds: {error}")
}

/// Returns why a record with the problem `problem` stays.
pub(super) fn broken(problem: &str) -> String {
    let list = calls::list_archived();
    format!("{problem}; {} gives the next step", calls::ticked(&list))
}

/// What a row says of [`Held::PushedCommits`]. The copy is the mirror, which a
/// sweep does not fetch. The words are true before the mirror fetches the push,
/// and after origin lost the commits.
const LACKED: &str =
    "that mxv's own copy of origin does not hold, so this archive can hold the last copy";

/// What the column `EXPIRES` says of them.
const LACKS: &str = "commits that mxv's own copy of origin lacks";

/// Returns the pushed commits of `held`, when it has some, and the rest.
fn split_pushed(held: &[Held]) -> (Option<Held>, Vec<Held>) {
    let (pushed, rest): (Vec<Held>, Vec<Held>) = held
        .iter()
        .partition(|held| matches!(held, Held::PushedCommits(_)));
    (pushed.first().copied(), rest)
}

/// Returns the reason of an archive that holds `held`, such as `it holds 3
/// commits that exist only on this machine; do not delete it unless you no
/// longer need those commits`.
fn holds(held: &[Held]) -> String {
    let (pushed, here) = split_pushed(held);
    let what: Vec<String> = here.iter().map(counted_held).collect();
    let (exist, need) = match (held, here.as_slice()) {
        ([only], _) => one_need(*only),
        (_, [one]) => (one_need(*one).0, "any of them"),
        _ => ("exist", "any of them"),
    };
    let here = format!("{} that {exist} only on this machine", and_list(&what));
    match pushed.map(|pushed| counted_held(&pushed)) {
        None => format!("it holds {here}; do not delete it unless you no longer need {need}"),
        Some(pushed) if what.is_empty() => format!(
            "it holds {pushed} {LACKED}; mxv updates that copy for the next workspace of the repository; do not delete the archive unless you no longer need {need}"
        ),
        Some(pushed) => format!(
            "it holds {here}, and {pushed} {LACKED}; do not delete it unless you no longer need {need}"
        ),
    }
}

/// Returns the verb and the last words of the reason of an archive that holds
/// only `held`.
const fn one_need(held: Held) -> (&'static str, &'static str) {
    match held {
        Held::StoppedRestore => ("exists", "what the restore made"),
        Held::Commits(1) | Held::PushedCommits(1) => ("exists", "that commit"),
        Held::Commits(_) | Held::PushedCommits(_) => ("exist", "those commits"),
        Held::UncommittedWork => ("exists", "that work"),
        Held::Stashes(1) => ("exists", "that stash"),
        Held::Stashes(_) => ("exist", "those stashes"),
        Held::Branches(1) => ("exists", "that branch"),
        Held::Branches(_) => ("exist", "those branches"),
        Held::Tags(1) => ("exists", "that tag"),
        Held::Tags(_) => ("exist", "those tags"),
        Held::WorktreeReferences(1) => ("exists", "that reference"),
        Held::WorktreeReferences(_) => ("exist", "those references"),
        Held::WorkspaceManifest => ("exists", "that file"),
        Held::HostFiles(1) => ("exists", "that file"),
        Held::LooseFiles | Held::HostFiles(_) => ("exist", "those files"),
    }
}

/// Returns `held` with its number.
fn counted_held(held: &Held) -> String {
    match *held {
        Held::StoppedRestore => "what a stopped restore made".to_owned(),
        Held::Commits(count) | Held::PushedCommits(count) => counted(count, "commit", "commits"),
        Held::UncommittedWork => "uncommitted work".to_owned(),
        Held::Stashes(count) => counted(count, "stash", "stashes"),
        Held::Branches(count) => counted(count, "local branch", "local branches"),
        Held::Tags(count) => counted(count, "local tag", "local tags"),
        Held::WorktreeReferences(count) => counted(
            count,
            "reference of a single worktree",
            "references of a single worktree",
        ),
        Held::LooseFiles => "loose files from the workspace's folder".to_owned(),
        Held::WorkspaceManifest => "the workspace's own mxv.toml".to_owned(),
        Held::HostFiles(count) => counted(
            count,
            "file of the program that made it",
            "files of the program that made it",
        ),
    }
}

/// Returns the reason that the column `EXPIRES` gives after `never: ` for
/// `why`.
pub(super) fn never(why: &Unexpired) -> String {
    match why {
        Unexpired::Holds(held) if held.contains(&Held::StoppedRestore) => {
            "a restore of it stopped".to_owned()
        }
        Unexpired::Holds(held) => {
            let (pushed, here) = split_pushed(held);
            let what: Vec<String> = here
                .iter()
                .map(|held| {
                    match held {
                        Held::StoppedRestore => "what a stopped restore made",
                        Held::Commits(_) => "local commits",
                        Held::PushedCommits(_) => "commits",
                        Held::UncommittedWork => "uncommitted work",
                        Held::Stashes(_) => "stashes",
                        Held::Branches(_) => "local branches",
                        Held::Tags(_) => "local tags",
                        Held::WorktreeReferences(_) => "references of a single worktree",
                        Held::LooseFiles => "loose files",
                        Held::WorkspaceManifest => "the workspace's own mxv.toml",
                        Held::HostFiles(_) => "files of the program that made it",
                    }
                    .to_owned()
                })
                .collect();
            match (pushed, what.is_empty()) {
                (None, _) => format!("it holds {}", and_list(&what)),
                (Some(_), true) => format!("it holds {LACKS}"),
                (Some(_), false) => format!("it holds {}, and {LACKS}", and_list(&what)),
            }
        }
        Unexpired::HalfMoved(_) => "its move to a dated name stopped".to_owned(),
        Unexpired::UsedByWorkspace(_) => "a live workspace uses its data".to_owned(),
        Unexpired::UsedByArchive(_) => "another archive uses its data".to_owned(),
        Unexpired::Unreadable { .. } => "mxv cannot read a record".to_owned(),
    }
}

/// The reason in the column `EXPIRES` when a lookup failed.
pub(super) const NEVER_UNCHECKED: &str = "mxv could not check what it holds";

/// The reason in the column `EXPIRES` when `retain` is zero.
pub(super) const NEVER_OFF: &str = "retain is \"0\"";

/// The note of `mxv clean --expire` when `retain` is zero.
pub(super) const OFF: &str = "retain is \"0\" in the config file, so no archive expires.";

/// Returns the note of `mxv clean --expire` when it deletes and keeps
/// nothing.
pub(super) fn nothing(retain: Duration) -> String {
    format!("No archive is older than retain ({}).", length(retain))
}

/// Returns the line of `mxv clean --all` about the `count` archives that `mxv
/// clean --expire` would delete.
pub(super) fn due(count: usize, retain: Duration) -> String {
    let retain = length(retain);
    if count == 1 {
        format!("1 archive is older than retain ({retain}); mxv clean --expire --dry-run lists it")
    } else {
        format!(
            "{count} archives are older than retain ({retain}); mxv clean --expire --dry-run lists them"
        )
    }
}

/// Returns the ignored files of `archive` that its deletion deletes.
pub(super) fn ignored(archive: &Archive) -> Vec<String> {
    archive
        .ignored
        .iter()
        .map(|entry| entry.path.clone())
        .collect()
}

/// Returns a line for each thing that goes with `one`: each docker volume, its
/// service data when it has some, and the ignored files. Of many ignored files
/// it names the first few and counts the others.
fn goes_with(one: &Due) -> Vec<String> {
    let ignored = ignored(&one.archive);
    let mut lines: Vec<String> = one
        .volumes
        .iter()
        .map(|volume| format!("docker volume {}", in_quotes(volume)))
        .collect();
    if one.services.is_some() {
        lines.push(SERVICE_DATA.to_owned());
    }
    let shown = most_of(ignored.len());
    lines.extend(
        ignored
            .iter()
            .take(shown)
            .map(|path| format!("ignored file {}", in_quotes(path))),
    );
    if ignored.len() > shown {
        lines.push(format!("and {} more ignored files", ignored.len() - shown));
    }
    lines
}

/// Returns a line for each archive of `due`, and below it what goes with it,
/// for a dry run and for a run with `--yes`.
pub(super) fn details(due: &[&Due], retain: Duration) -> Vec<String> {
    let mut lines = Vec::new();
    for one in due {
        lines.push(format!(
            "{}: {}",
            one.archive.name,
            expired(one.age, retain)
        ));
        lines.extend(goes_with(one).iter().map(|line| format!("  {line}")));
    }
    lines
}

/// Returns the question that `mxv clean --expire` asks before it deletes
/// `due`: a block for each archive with what goes with it, and last the short
/// line that asks.
pub(super) fn question(due: &[&Due], retain: Duration) -> String {
    let mut lines = vec![
        format!(
            "Archived more than {} ago, to be deleted for good:",
            in_words(retain)
        ),
        String::new(),
    ];
    for one in due {
        lines.push(format!(
            "  {}, archived {} ago",
            one.archive.name,
            age_in_words(one.age)
        ));
        lines.extend(goes_with(one).iter().map(|line| format!("    {line}")));
        lines.push(String::new());
    }
    lines.push("Secrets saved for these workspaces in the login Keychain are deleted too. `mxv restore` cannot bring them back.".to_owned());
    lines.push(String::new());
    lines.push(format!(
        "Delete {}?",
        counted(due.len(), "archive", "archives")
    ));
    lines.join("\n")
}
