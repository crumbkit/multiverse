//! The failure of a removal that deleted the workspace's record and then
//! could not delete the rest.

use std::fmt;
use std::path::{Path, PathBuf};

use crumbkit::{Call, Code, Failure, Field, FieldValue, Recovery, Then};
use multiverse::health::same_workspace;
use multiverse::{
    Archive, ArchiveRecords, ArchiveState, Archives, Error, Leftovers, RemovalStep,
    UnfinishedRemoval, Workspace, path_is_free,
};

use super::add::DRY_RUN;
use super::shown;
use super::steps::Steps;
use crate::archive::failure::Finisher;
use crate::question::seen;

#[cfg(test)]
pub(crate) mod tests;

/// The code of a removal that deleted the workspace's record and checkouts
/// and then failed, so what its message names remains.
pub(crate) const REMOVE_UNFINISHED: Code = Code::from_spelling("mxv::remove::unfinished");

/// An archive of the workspace's name that stopped partway, so that
/// `mxv repair --orphans` leaves out something that the removal left. It
/// leaves out the run files of a name whose archive has not finished, and
/// the volumes and the service data of an id that any archive record holds,
/// one that a repair moved aside included.
#[derive(Clone, Copy, Debug)]
struct StoppedArchive {
    /// The command that finishes the archive, or moves it aside, now that no
    /// workspace has its name.
    finisher: Finisher,
    /// Whether the archive is of the removed workspace, so its record holds
    /// the workspace's stable id, and not of an older one of the name.
    same: bool,
}

impl StoppedArchive {
    /// Returns how `archive` holds back what remains of `workspace`, or
    /// `None` when it is an older workspace's and no run files remain.
    fn holding(
        archive: &Archive,
        archives: &ArchiveRecords,
        workspace: &Workspace,
        left: &Leftovers,
    ) -> Option<Self> {
        let same = same_workspace(archive, workspace);
        (same || left.run_files.is_some()).then(|| Self {
            finisher: Finisher::without_workspace(archives, &workspace.name),
            same,
        })
    }
}

/// An archive of the workspace's name that keeps `mxv repair --orphans`
/// from something that the removal left.
#[derive(Clone, Copy, Debug)]
enum HoldingArchive {
    /// The archive stopped partway.
    Stopped(StoppedArchive),
    /// The archive finished, and its record holds the workspace's stable
    /// id, as a restore that stopped before it deleted the archive leaves
    /// it. `mxv remove --archived` deletes it.
    Finished {
        /// Whether the archive's record says that containers had run.
        /// `mxv remove --archived` keeps the docker volumes otherwise.
        containers_ran: bool,
        /// Whether something at the path of the workspace's directory, such
        /// as a file of the person's, keeps a restore from it.
        in_the_way: bool,
    },
}

impl HoldingArchive {
    /// Returns how `archive` holds back what remains of `workspace`, or
    /// `None` when `mxv repair --orphans` deletes all of it. A finished
    /// archive holds only what that repair finds by the stable id, so it
    /// does not hold the directory of the run files.
    fn holding(
        archive: &Archive,
        archives: &ArchiveRecords,
        workspace: &Workspace,
        left: &Leftovers,
    ) -> Option<Self> {
        if archive.state != ArchiveState::Archived {
            return StoppedArchive::holding(archive, archives, workspace, left).map(Self::Stopped);
        }
        let same_id = workspace.id.is_some() && workspace.id == archive.workspace_id;
        let by_id = !left.phase.is_empty() || !left.volumes.is_empty() || left.services.is_some();
        (same_id && by_id).then_some(Self::Finished {
            containers_ran: archive.containers_ran,
            in_the_way: !path_is_free(archive).unwrap_or(false),
        })
    }
}

/// A removal that deleted the workspace's record and checkouts and then
/// failed. `mxv remove` finds no record of the name any more, so
/// `mxv repair --orphans` deletes what remains, once no archive holds it.
#[derive(Debug)]
pub(crate) struct RemoveUnfinished {
    /// The workspace's name.
    name: String,
    /// The step that failed.
    step: RemovalStep,
    /// What the failed step and the steps after it left.
    left: Leftovers,
    /// Why the step failed.
    error: Error,
    /// The archive that keeps `mxv repair --orphans` from what remains, and
    /// the workspace's directory, as the archive's record names it.
    archive: Option<(HoldingArchive, PathBuf)>,
}

impl RemoveUnfinished {
    /// Returns the failure of `unfinished`, with the archive of `archives`
    /// that holds back what remains. An archive record that mxv cannot read
    /// counts as none, and `mxv repair --orphans` then names that record.
    pub(crate) fn new(unfinished: UnfinishedRemoval, archives: &Archives) -> Self {
        let workspace = &unfinished.removal.workspace;
        let found = archives.list().ok().and_then(|records| {
            let archive = records
                .archives
                .iter()
                .find(|archive| archive.name == workspace.name)?;
            let holding = HoldingArchive::holding(archive, &records, workspace, &unfinished.left)?;
            Some((holding, archive.path.clone()))
        });
        Self {
            archive: found,
            name: workspace.name.to_string(),
            step: unfinished.step,
            left: unfinished.left,
            error: unfinished.error,
        }
    }

    /// Returns the sentences that say that `archive` keeps what remains, and
    /// what its removal and its restore can do to `directory`, the
    /// workspace's directory.
    ///
    /// An archive that still has the mark of a stopped restore makes
    /// `mxv remove --archived` and `mxv restore` delete the directory, with
    /// the root files that the person edited. The sentence about it is the
    /// same for every archive, so it does not depend on that mark.
    fn archive_message(&self, archive: HoldingArchive, directory: &Path) -> String {
        let name = &self.name;
        let (state, order) = match archive {
            HoldingArchive::Stopped(StoppedArchive {
                finisher: Finisher::Repair | Finisher::Abandon,
                ..
            }) => (
                "stopped partway, a repair moves it aside or finishes it,",
                ". To delete what remains, take each next step in order",
            ),
            HoldingArchive::Stopped(_) => (
                "stopped partway",
                ". To delete what remains, take each next step in order",
            ),
            HoldingArchive::Finished { .. } => ("also remains", ""),
        };
        format!(
            "An archive of {name} {state}, and a repair of what no record names skips what it holds. The removal of that archive and a restore of {name} can also delete the workspace's directory {}, so first move the files that you want to keep out of it{order}",
            seen(directory)
        )
    }

    /// Returns `mxv repair --orphans`, with `--delete-volumes` when docker
    /// volumes remain, which it keeps without the flag.
    fn sweep(&self) -> Call {
        let sweep = Call::new(&["repair"]).flag("orphans");
        if self.left.volumes.is_empty() {
            sweep
        } else {
            sweep.flag("delete_volumes")
        }
    }

    /// Returns the dry run of [`RemoveUnfinished::sweep`], which lists what
    /// that would delete.
    fn listing(&self) -> Recovery {
        Recovery::Run(self.sweep().flag(DRY_RUN))
    }

    /// Returns the sweep for a person, after `check`, because it deletes
    /// what other removed workspaces left too.
    fn swept(&self, check: String) -> Recovery {
        Recovery::after(check, Then::Terminal(self.sweep()))
    }

    /// Returns `mxv remove --archived` of the name, with `--delete-volumes`
    /// when `volumes`.
    fn remove_archive(&self, volumes: bool) -> Then {
        let remove = Call::new(&["remove"])
            .flag("archived")
            .value("name", &self.name);
        Then::Terminal(if volumes {
            remove.flag("delete_volumes")
        } else {
            remove
        })
    }

    /// Returns the steps that delete what remains, in order, after the first
    /// one, which deletes nothing that a person made.
    fn steps(&self) -> Steps {
        match self.archive.as_ref().map(|(archive, _)| *archive) {
            Some(HoldingArchive::Stopped(archive)) => self.stopped_steps(archive),
            Some(HoldingArchive::Finished {
                containers_ran,
                in_the_way,
            }) => self.finished_steps(containers_ran, in_the_way),
            None => Steps::from(self.listing()).or(self.swept(check_rest(
                "after the dry run",
                !self.left.volumes.is_empty(),
                true,
            ))),
        }
    }

    /// Returns the check of a finished archive that a person keeps, and then
    /// the commands that delete the archive and what remains.
    /// `mxv remove --archived` deletes no run files, and no docker volumes
    /// unless `containers_ran`, so `mxv repair --orphans` deletes those once
    /// the archive is gone.
    fn finished_steps(&self, containers_ran: bool, in_the_way: bool) -> Steps {
        let name = &self.name;
        let volumes = !self.left.volumes.is_empty();
        let archived = volumes && containers_ran;
        let swept = volumes && !containers_ran;
        let services = self.left.services.is_some();
        let deleted = match (archived, services) {
            (true, true) => "the archive, the docker volumes and the service data",
            (true, false) => "the archive and the docker volumes",
            (false, true) => "the archive and the service data",
            (false, false) => "the archive",
        };
        let stay = match (volumes, services) {
            (true, true) => "the docker volumes and the service data stay",
            (true, false) => "the docker volumes stay",
            (false, true) => "the service data stays",
            // Only phase's run record or logs, which the message counts as
            // run files.
            (false, false) => "what it holds stays",
        };
        let check = Call::typed(vec![
            "restore".to_owned(),
            name.clone(),
            "--dry-run".to_owned(),
        ]);
        let first = if in_the_way {
            "move the workspace's directory out of the way, "
        } else {
            ""
        };
        let steps = Steps::from(Recovery::after(
            format!(
                "{first}keep the archive, with which {stay}, and check that the commits that a restore needs are still there"
            ),
            Then::Run(check),
        ))
        .or(Recovery::after(
            format!(
                "to delete what remains in place of keeping it, check that you need nothing that the archive holds, because the command deletes {deleted}, and no restore can bring {name} back"
            ),
            self.remove_archive(archived),
        ));
        if self.left.run_files.is_none() && !swept {
            return steps;
        }
        let sweep = Call::new(&["repair"]).flag("orphans");
        steps.or(Recovery::after(
            check_rest("once the archive is deleted", swept, true),
            Then::Terminal(if swept {
                sweep.flag("delete_volumes")
            } else {
                sweep
            }),
        ))
    }

    /// Returns the commands that delete what remains beside `archive`, in
    /// order.
    fn stopped_steps(&self, archive: StoppedArchive) -> Steps {
        let name = &self.name;
        let volumes = !self.left.volumes.is_empty();
        let first = Recovery::Run(match archive.finisher {
            Finisher::Archive => Call::new(&["archive"]).value("workspace", name),
            Finisher::Repair | Finisher::Abandon => Call::new(&["repair"]).value("name", name),
        });
        let first = Steps::from(first);
        let sweep = |check: String| self.swept(check);
        match archive {
            StoppedArchive {
                same: true,
                finisher: Finisher::Archive,
            } => {
                let steps = first.or(Recovery::after(
                    format!(
                        "once the archive is finished, check that you need nothing that it holds, because the command deletes it and what remains, and no restore can bring {name} back"
                    ),
                    self.remove_archive(volumes),
                ));
                if !volumes {
                    return steps;
                }
                // `mxv remove --archived` keeps the docker volumes of an
                // archive whose record does not say that containers ran.
                steps.or(sweep(check_rest(
                    "when docker volumes are left once the archive is deleted, as after an archive that was made before any container ran",
                    true,
                    true,
                )))
            }
            // A sweep keeps the volumes and the service data of an id that
            // an archive held when the sweep started, one that is aside
            // included, so the sweep that deletes the archive keeps them.
            StoppedArchive {
                same: true,
                finisher: Finisher::Repair | Finisher::Abandon,
            } => first
                .or(Recovery::after(
                    "once the archive is aside, check that you need no archive that a repair moved aside and nothing else that no record names, because the command deletes each such archive with the only copies of its files, and all else that no record names, service data and what other removed workspaces left included, and keeps docker data volumes",
                    Then::Terminal(
                        Call::new(&["repair"])
                            .flag("orphans")
                            .flag("delete_aside"),
                    ),
                ))
                .or(sweep(check_rest("once those archives are deleted", volumes, false))),
            StoppedArchive { same: false, .. } => first.or(sweep(check_rest("after that", volumes, true))),
        }
    }

    /// Returns what the failed step deletes, as the message names it.
    const fn target(&self) -> &'static str {
        match self.step {
            RemovalStep::RunFiles => "run files",
            RemovalStep::Volumes => "docker volumes",
            RemovalStep::ServiceData => "service data",
        }
    }

    /// Returns the words that name each thing that remains, without `its`,
    /// in the order of the removal's steps.
    fn remaining(&self) -> Vec<String> {
        let mut words = Vec::new();
        if self.left.run_files.is_some() {
            words.push("run files".to_owned());
        }
        if !self.left.volumes.is_empty() {
            words.push("docker volumes".to_owned());
        }
        if let Some(dir) = &self.left.services {
            let data = multiverse::ServiceData::at(dir.clone());
            let held = match (data.holds_postgres(), data.holds_mysql()) {
                (_, false) => "the PostgreSQL cluster and its secret",
                (false, true) => "the MySQL databases and their secret",
                (true, true) => "the PostgreSQL cluster, the MySQL databases and their secret",
            };
            words.push(format!(
                "service data at {}, which holds {held},",
                seen(dir)
            ));
        }
        words
    }
}

/// What a run of `mxv repair --orphans` without `--delete-aside` keeps, for
/// [`sweeps`].
const KEEPS_ASIDE: &str =
    ", except that it keeps each archive that a repair moved aside and what that archive holds";

/// Returns the check, `when` it is time for it, before a run of `mxv repair
/// --orphans`, which says what the run deletes, service data included: the docker volumes that hold
/// the data of a workspace too when `volumes`, and the archives that a repair
/// moved aside unless `keeps_aside`.
fn check_rest(when: &str, volumes: bool, keeps_aside: bool) -> String {
    let kept = match (volumes, keeps_aside) {
        (true, true) => ", and keeps each archive that a repair moved aside",
        (false, true) => {
            ", and keeps docker data volumes and each archive that a repair moved aside"
        }
        (false, false) => ", and keeps docker data volumes",
        (true, false) => "",
    };
    format!(
        "{when}, check that you need nothing that no record names, because the command deletes all of it, service data and what other removed workspaces left included{kept}"
    )
}

/// Returns the sentence that says what `repair`, the sentence's subject and
/// a run of `mxv repair --orphans`, lists and deletes, with `except` after
/// it. Without `--delete-volumes`, so when `volumes` is false, that run
/// neither lists nor deletes the docker volumes that hold the data of a
/// workspace.
fn sweeps(repair: &str, volumes: bool, except: &str) -> String {
    let lists = if volumes {
        "lists everything"
    } else {
        "keeps docker data volumes, lists everything else"
    };
    format!(
        "{repair} {lists} that no record names, including what other removed workspaces left, and deletes it after you confirm{except}; with `--dry-run` it only lists"
    )
}

impl fmt::Display for RemoveUnfinished {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let cause = self.error.to_string();
        let stop = if cause.ends_with(['.', '?', '!']) {
            ""
        } else {
            "."
        };
        write!(
            formatter,
            "mxv removed the workspace {}'s record and checkouts, then could not delete its {}: {cause}{stop}",
            self.name,
            self.target()
        )?;
        let words = self.remaining();
        let Some((last, rest)) = words.split_last() else {
            return Ok(());
        };
        let list = if rest.is_empty() {
            last.clone()
        } else {
            format!("{} and its {last}", rest.join(", its "))
        };
        // Service data alone is the one item that takes a singular verb.
        let (remain, them) = if rest.is_empty() && self.left.services.is_some() {
            ("remains", "it")
        } else {
            ("remain", "them")
        };
        match &self.archive {
            Some((archive, directory)) => write!(
                formatter,
                " Its {list} {remain}. {}",
                self.archive_message(*archive, directory)
            ),
            None => write!(
                formatter,
                " Its {list} {remain} until a repair deletes {them}. {}",
                sweeps("That repair", !self.left.volumes.is_empty(), KEEPS_ASIDE)
            ),
        }
    }
}

impl std::error::Error for RemoveUnfinished {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        // The message holds the error's own text.
        self.error.source()
    }
}

impl Failure for RemoveUnfinished {
    fn code(&self) -> Code<'_> {
        REMOVE_UNFINISHED
    }

    fn recovery(&self) -> Recovery {
        self.steps().recovery
    }

    fn alternatives(&self) -> Vec<Recovery> {
        self.steps().alternatives
    }

    fn fields(&self) -> Vec<Field<'_>> {
        vec![
            Field::new("name", &self.name),
            Field::new("run_files", self.left.run_files.as_deref().map(shown)),
            Field::new("volumes", FieldValue::list(&self.left.volumes)),
            Field::new("services", self.left.services.as_deref().map(shown)),
        ]
    }
}
