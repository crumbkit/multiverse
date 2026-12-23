//! The docker hygiene of the tests that start real containers, shared by
//! phase's runner and exec tests and by mxv's `containers.rs` and
//! `services.rs`, which include this file with a `#[path]` attribute. It
//! uses only the standard library and `serde_json`, so it compiles in
//! either crate.
//!
//! Each harness removes its own objects when it drops, but a test process
//! that is killed, such as by nextest after a timeout or by a person's
//! Ctrl-C, never runs its drop. So each harness also holds an
//! [`OwnerLock`] on its temp root for as long as it lives, and sweeps once
//! when it starts with [`sweep_left_behind`]. The operating system
//! releases the lock when the process ends, even on `SIGKILL`.
//!
//! A temp root is the directory that `tempfile` made for one harness, a
//! directory whose name starts with `.tmp` directly below the temp
//! directory, below a base that the harness names, or below a path's
//! `target/tmp`. The sweep removes an object whose run-record label lies
//! in a temp root only when that test run has ended: the root no longer
//! exists, or its owner file exists and no process holds its lock, or it
//! has no owner file and was last modified more than
//! [`MOST_UNOWNED_AGE`] ago. A root without an owner file was made by a
//! harness from before the owner lock, which may still run in another
//! checkout. The sweep never touches an object whose run record lies
//! outside a temp root.
//!
//! One sweep runs at a time on a machine, because each one holds an
//! exclusive lock on [`SWEEP_LOCK`] from its first listing to its last
//! check. Docker answers a second removal of one object at once, while the
//! first is still under way, so a sweep beside another would return while
//! the object still exists.

#![expect(
    clippy::disallowed_methods,
    reason = "no limit: a docker that hangs holds up only the test run, and the tests read the real clock and the files and directories that they and the code under test write"
)]
#![expect(
    clippy::disallowed_macros,
    reason = "the sweep prints on standard output what it removed, which the test runner shows"
)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, OpenOptions};
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, SystemTime};

/// The name of the owner file in a temp root.
pub(crate) const OWNER_FILE: &str = ".mxv-test-owner.lock";

/// How long the sweep keeps the objects of a temp root without an owner
/// file, counted from the root's last modification. After this, the sweep
/// removes them.
pub(crate) const MOST_UNOWNED_AGE: Duration = Duration::from_secs(24 * 60 * 60);

/// What a sweep locks while it runs: the directory `/tmp` itself.
///
/// The path is the same for every checkout, every user and every `TMPDIR`
/// of the machine, as the docker daemon is. Every user may open the
/// directory for reading, which is all that a lock needs, so no user makes
/// a lock file that another one cannot open, and none is left behind.
const SWEEP_LOCK: &str = "/tmp";

/// Waits until no other sweep runs, and returns the lock that keeps others
/// waiting until it drops.
///
/// The operating system releases the lock when the process ends, even on
/// `SIGKILL`, and the docker commands that a sweep starts do not inherit
/// it. A removal that a killed sweep asked for may still be under way in
/// the daemon, and then the next sweep fails with docker's answer when the
/// object still exists after its own removals.
///
/// Only [`sweep_left_behind`] takes the lock, once, and nothing that it
/// calls sweeps, so no sweep waits for a lock that it holds itself. Two
/// threads of one process lock two open files, so one waits for the other
/// as two processes do.
fn lock_sweeps() -> File {
    let directory = File::open(SWEEP_LOCK).unwrap();
    #[expect(
        clippy::disallowed_methods,
        reason = "the test fixture waits for the sweep of another test process"
    )]
    directory.lock().unwrap();
    directory
}

/// The exclusive lock on a temp root's owner file, which says that the
/// root's test is still running.
#[derive(Debug)]
pub(crate) struct OwnerLock {
    /// The locked owner file.
    file: File,
}

impl OwnerLock {
    /// Creates the owner file in `root` and locks it until the value drops
    /// or the process ends.
    pub(crate) fn take(root: &Path) -> Self {
        #[expect(
            clippy::disallowed_methods,
            reason = "the test fixture creates the owner file of its own temp root"
        )]
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(root.join(OWNER_FILE))
            .unwrap();
        #[expect(
            clippy::disallowed_methods,
            reason = "the test fixture locks its owner file for the test's lifetime"
        )]
        file.lock().unwrap();
        Self { file }
    }

    /// Unlocks the owner file and keeps it open, as a killed process
    /// leaves it.
    pub(crate) fn release(&self) {
        self.file.unlock().unwrap();
    }
}

/// Runs `docker <args>` and returns what it printed and how it ended, or
/// `None` when there is no `docker` to run.
fn docker(args: &[&str]) -> Option<Output> {
    #[expect(
        clippy::disallowed_methods,
        reason = "no limit: the test fixture lists and removes objects in a real docker daemon, and a docker that hangs holds up only the test run"
    )]
    Command::new("docker").args(args).output().ok()
}

/// A kind of docker object that phase labels.
#[derive(Clone, Copy, Debug)]
enum Kind {
    Container,
    Volume,
    Network,
}

impl Kind {
    /// All kinds, containers first, so a swept container no longer holds a
    /// volume or a network when the sweep reaches them.
    const ALL: [Self; 3] = [Self::Container, Self::Volume, Self::Network];

    /// The `docker` command of the kind.
    const fn command(self) -> &'static str {
        match self {
            Self::Container => "container",
            Self::Volume => "volume",
            Self::Network => "network",
        }
    }

    /// The arguments that list the id of every object of the kind. A
    /// volume's id is its name.
    fn list(self) -> Vec<&'static str> {
        match self {
            Self::Container => vec!["container", "ls", "--all", "--quiet", "--no-trunc"],
            Self::Volume => vec!["volume", "ls", "--quiet"],
            Self::Network => vec!["network", "ls", "--quiet", "--no-trunc"],
        }
    }

    /// The `docker inspect` template that prints an object's id, its name
    /// and its labels as JSON.
    const fn template(self) -> &'static str {
        match self {
            Self::Container => "{{json .Id}}\t{{json .Name}}\t{{json .Config.Labels}}",
            Self::Volume => "{{json .Name}}\t{{json .Name}}\t{{json .Labels}}",
            Self::Network => "{{json .Id}}\t{{json .Name}}\t{{json .Labels}}",
        }
    }

    /// Asks docker to remove the object `id`, and returns what docker
    /// answered when it did not.
    fn remove(self, id: &str) -> Result<(), String> {
        let args: Vec<&str> = match self {
            Self::Container => vec!["rm", "--force", "--volumes", "--", id],
            Self::Volume | Self::Network => vec![self.command(), "rm", "--", id],
        };
        succeeded(docker(&args)).map(|_| ())
    }

    /// Returns the ids of the objects of the kind that docker has now, or
    /// what docker answered when it listed none.
    fn ids(self) -> Result<BTreeSet<String>, String> {
        let listed = succeeded(docker(&self.list()))?;
        Ok(listed.split_whitespace().map(str::to_owned).collect())
    }
}

/// Returns the standard output of a docker command that succeeded, and
/// what docker answered on standard error for one that failed.
fn succeeded(output: Option<Output>) -> Result<String, String> {
    let output = output.ok_or("there is no docker to run")?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        Err(format!(
            "{}, {}",
            output.status,
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

/// A docker object and its labels.
struct Labelled {
    /// The id by which docker finds the object.
    id: String,
    /// The object's name.
    name: String,
    /// The object's labels.
    labels: BTreeMap<String, String>,
}

/// Returns each object of `kind` that has labels, and none when no docker
/// daemon answers.
fn labelled(kind: Kind) -> Vec<Labelled> {
    let Ok(ids) = kind.ids() else {
        return Vec::new();
    };
    if ids.is_empty() {
        return Vec::new();
    }
    let mut args = vec![kind.command(), "inspect", "--format", kind.template(), "--"];
    args.extend(ids.iter().map(String::as_str));
    // Docker fails for an object that went away meanwhile, and still prints
    // the others.
    let Some(output) = docker(&args) else {
        return Vec::new();
    };
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .filter_map(|line| {
            let mut fields = line.splitn(3, '\t');
            let id: String = serde_json::from_str(fields.next()?).ok()?;
            let name: String = serde_json::from_str(fields.next()?).ok()?;
            let labels: Option<BTreeMap<String, String>> =
                serde_json::from_str(fields.next()?).ok()?;
            Some(Labelled {
                id,
                name: name.trim_start_matches('/').to_owned(),
                labels: labels?,
            })
        })
        .collect()
}

/// Returns the path of the run-record label among `labels`, under any
/// prefix that phase accepts.
pub(crate) fn run_record(labels: &BTreeMap<String, String>) -> Option<&Path> {
    labels.iter().find_map(|(key, value)| {
        let prefix = key.strip_suffix(".run-record")?;
        let valid = prefix
            .chars()
            .next()
            .is_some_and(|first| first.is_ascii_lowercase())
            && prefix.chars().all(|character| {
                character.is_ascii_lowercase() || character.is_ascii_digit() || character == '-'
            });
        let path = Path::new(value);
        (valid && path.is_absolute()).then_some(path)
    })
}

/// Returns the directories below which a temp root lies: the temp
/// directory as the process sees it and with its links resolved, and each
/// of `extra` the same two ways.
pub(crate) fn temp_bases(extra: &[&Path]) -> Vec<PathBuf> {
    let mut bases = Vec::new();
    for base in
        std::iter::once(std::env::temp_dir()).chain(extra.iter().map(|path| path.to_path_buf()))
    {
        if let Ok(resolved) = base.canonicalize() {
            bases.push(resolved);
        }
        bases.push(base);
    }
    bases
}

/// Returns the temp root that holds `run_record`, or `None` when the run
/// record lies in no temp root.
pub(crate) fn temp_root_of(run_record: &Path, bases: &[PathBuf]) -> Option<PathBuf> {
    let root = bases
        .iter()
        .find_map(|base| {
            let mut below = run_record.strip_prefix(base).ok()?.components();
            let first = below.next()?;
            below.next()?;
            Some(base.join(first))
        })
        .or_else(|| below_target_tmp(run_record))?;
    root.file_name()?
        .to_str()?
        .starts_with(".tmp")
        .then_some(root)
}

/// Returns the directory directly below the first `target/tmp` of `path`,
/// when `path` lies below it.
fn below_target_tmp(path: &Path) -> Option<PathBuf> {
    let parts: Vec<Component<'_>> = path.components().collect();
    let at = parts.windows(2).position(|pair| {
        matches!(pair, [Component::Normal(target), Component::Normal(tmp)]
            if *target == "target" && *tmp == "tmp")
    })?;
    let end = at + 3;
    (parts.len() > end).then(|| parts.iter().take(end).collect())
}

/// Reports whether the test run of the temp root `root` has ended, as of
/// `now`.
pub(crate) fn has_ended(root: &Path, now: SystemTime) -> bool {
    let metadata = match std::fs::metadata(root) {
        Ok(metadata) => metadata,
        Err(error) => return error.kind() == ErrorKind::NotFound,
    };
    match File::open(root.join(OWNER_FILE)) {
        #[expect(
            clippy::disallowed_methods,
            reason = "the sweep asks whether a test still holds its owner file"
        )]
        Ok(file) => file.try_lock().is_ok(),
        Err(error) if error.kind() == ErrorKind::NotFound => metadata
            .modified()
            .ok()
            .and_then(|modified| now.duration_since(modified).ok())
            .is_some_and(|age| age > MOST_UNOWNED_AGE),
        Err(_) => false,
    }
}

/// Removes each container, volume and network whose run-record label lies
/// in a temp root whose test run has ended. A temp root lies below the temp
/// directory, below one of `extra`, or below a `target/tmp`. The sweep
/// prints one line for each object it removes, which the test's captured
/// output holds.
///
/// When the sweep returns, docker no longer has any of the objects that it
/// found. An object counts as gone only when docker no longer lists it, so
/// a removal that failed because the object was already gone is fine. The
/// sweep panics with docker's answers when an object still exists or when
/// docker does not say. Without a docker daemon it finds and does nothing.
pub(crate) fn sweep_left_behind(extra: &[&Path]) {
    let _alone = lock_sweeps();
    let bases = temp_bases(extra);
    let now = SystemTime::now();
    let mut ended: BTreeMap<PathBuf, bool> = BTreeMap::new();
    let mut problems = Vec::new();
    for kind in Kind::ALL {
        let mut asked = Vec::new();
        for object in labelled(kind) {
            let Some(root) = run_record(&object.labels).and_then(|path| temp_root_of(path, &bases))
            else {
                continue;
            };
            let over = *ended
                .entry(root.clone())
                .or_insert_with(|| has_ended(&root, now));
            if over {
                let answer = kind.remove(&object.id);
                asked.push((object, root, answer));
            }
        }
        if asked.is_empty() {
            continue;
        }
        let command = kind.command();
        let left = match kind.ids() {
            Ok(left) => left,
            Err(answer) => {
                problems.push(format!("docker did not list its {command}s: {answer}"));
                continue;
            }
        };
        for (Labelled { id, name, .. }, root, answer) in asked {
            match answer {
                Ok(()) if !left.contains(&id) => {
                    println!("swept {name}: its test run at {} ended", root.display());
                }
                Err(_) if !left.contains(&id) => {}
                Ok(()) => problems.push(format!(
                    "the {command} {name} still exists, and docker said that it removed it"
                )),
                Err(answer) => {
                    problems.push(format!("the {command} {name} still exists: {answer}"));
                }
            }
        }
    }
    assert!(
        problems.is_empty(),
        "the sweep of ended test runs left objects behind:\n{}",
        problems.join("\n")
    );
}

/// Removes each container, volume and network that carries the label
/// `label`, such as `mxv.workspace-id=<id>`, and with each container its
/// anonymous volumes.
pub(crate) fn remove_labelled(label: &str) {
    let filter = format!("label={label}");
    for kind in Kind::ALL {
        let mut args = kind.list();
        args.extend(["--filter", &filter]);
        let Some(listed) = docker(&args) else {
            continue;
        };
        for object in String::from_utf8_lossy(&listed.stdout).split_whitespace() {
            // A drop cannot fail the test. The next sweep finds what is left.
            let _ = kind.remove(object);
        }
    }
}
