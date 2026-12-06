//! The failure of a removal that deleted the workspace's record and then
//! could not delete the rest.

use std::fmt;

use crumbkit::{Call, Code, Failure, Field, FieldValue, Recovery};
use multiverse::health::same_workspace;
use multiverse::{
    Archive, ArchiveState, Archives, Error, Leftovers, RemovalStep, UnfinishedRemoval, Workspace,
};

use super::shown;

#[cfg(test)]
mod tests;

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
    /// Whether the archive retired every checkout, so `mxv archive -w`
    /// finishes it. `mxv repair NAME` moves any other aside.
    retired: bool,
    /// Whether the archive is of the removed workspace, so its record holds
    /// the workspace's stable id, and not of an older one of the name.
    same: bool,
}

impl StoppedArchive {
    /// Returns how `archive` holds back what remains of `workspace`, or
    /// `None` when it is an older workspace's and no run files remain.
    fn holding(archive: &Archive, workspace: &Workspace, left: &Leftovers) -> Option<Self> {
        let same = same_workspace(archive, workspace);
        (same || left.run_files.is_some()).then(|| Self {
            retired: archive.counts_as_retired(),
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
    },
}

impl HoldingArchive {
    /// Returns how `archive` holds back what remains of `workspace`, or
    /// `None` when `mxv repair --orphans` deletes all of it. A finished
    /// archive holds only what that repair finds by the stable id, so it
    /// does not hold the directory of the run files.
    fn holding(archive: &Archive, workspace: &Workspace, left: &Leftovers) -> Option<Self> {
        if archive.state != ArchiveState::Archived {
            return StoppedArchive::holding(archive, workspace, left).map(Self::Stopped);
        }
        let same_id = workspace.id.is_some() && workspace.id == archive.workspace_id;
        let by_id = !left.phase.is_empty() || !left.volumes.is_empty() || left.services.is_some();
        (same_id && by_id).then_some(Self::Finished {
            containers_ran: archive.containers_ran,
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
    /// The archive that keeps `mxv repair --orphans` from what remains.
    archive: Option<HoldingArchive>,
}

impl RemoveUnfinished {
    /// Returns the failure of `unfinished`, with the archive of `archives`
    /// that holds back what remains. An archive record that mxv cannot read
    /// counts as none, and `mxv repair --orphans` then names that record.
    pub(crate) fn new(unfinished: UnfinishedRemoval, archives: &Archives) -> Self {
        let workspace = &unfinished.removal.workspace;
        let archive = archives.read(&workspace.name).ok().flatten();
        Self {
            archive: archive
                .and_then(|archive| HoldingArchive::holding(&archive, workspace, &unfinished.left)),
            name: workspace.name.to_string(),
            step: unfinished.step,
            left: unfinished.left,
            error: unfinished.error,
        }
    }

    /// Returns ` --delete-volumes` when docker volumes remain, which
    /// `mxv repair --orphans` and `mxv remove --archived` keep without the
    /// flag.
    const fn volumes_flag(&self) -> &'static str {
        if self.left.volumes.is_empty() {
            ""
        } else {
            " --delete-volumes"
        }
    }

    /// Returns the sentences that name a finished archive, the commands
    /// that delete everything, the first of which is the recovery, and what
    /// it means to keep the archive. `mxv remove --archived` deletes no run
    /// files, and no docker volumes unless `containers_ran`, so
    /// `mxv repair --orphans` deletes those once the archive is gone.
    fn finished_steps(&self, containers_ran: bool) -> String {
        let name = &self.name;
        let volumes = self.volumes_flag();
        let (archived, swept) = if containers_ran {
            (volumes, "")
        } else {
            ("", volumes)
        };
        let deleted = match (!archived.is_empty(), self.left.services.is_some()) {
            (true, true) => "the archive, the docker volumes and the service data",
            (true, false) => "the archive and the docker volumes",
            (false, true) => "the archive and the service data",
            (false, false) => "the archive",
        };
        let remove = format!(
            "`mxv remove --archived {name}{archived}`, which after you confirm deletes {deleted}, so `mxv restore` cannot bring {name} back"
        );
        let commands = if self.left.run_files.is_some() || !swept.is_empty() {
            format!(
                "in order: (1) {remove}; (2) `mxv repair --orphans{swept}`. {}",
                sweeps("The `--orphans` repair", !swept.is_empty())
            )
        } else {
            remove
        };
        let stay = match (!volumes.is_empty(), self.left.services.is_some()) {
            (true, true) => "the docker volumes and the service data stay",
            (true, false) => "the docker volumes stay",
            (false, true) => "the service data stays",
            // Only phase's run record or logs, which the message counts as
            // run files.
            (false, false) => "what it holds stays",
        };
        format!(
            "An archive of {name} also remains, and `mxv repair --orphans` skips what it holds. To delete everything, run {commands}. If you keep the archive, {stay}, and `mxv restore {name} --dry-run` checks whether the commits that a restore needs are still there"
        )
    }

    /// Returns the sentences that name `archive` and the commands that
    /// delete everything, in order. The first is the recovery.
    fn stopped_steps(&self, archive: StoppedArchive) -> String {
        let name = &self.name;
        let flag = self.volumes_flag();
        let first = if archive.retired {
            format!("`mxv archive --workspace {name}`, which finishes the archive")
        } else {
            format!("`mxv repair {name}`, which moves the archive aside")
        };
        let rest = match archive {
            StoppedArchive {
                same: true,
                retired: true,
            } => format!(
                "(2) `mxv remove --archived {name}{flag}`, which after you confirm deletes the archive and what remains, so `mxv restore` cannot bring {name} back"
            ),
            // A sweep keeps the volumes and the service data of an id that
            // an archive held when the sweep started, one that is aside
            // included, so the sweep that deletes the archive keeps them.
            StoppedArchive {
                same: true,
                retired: false,
            } => format!(
                "(2) `mxv repair --orphans --delete-aside`, which deletes every archive that a repair moved aside, with the only copies of its files; (3) `mxv repair --orphans{flag}`. {}",
                if flag.is_empty() {
                    sweeps("Each `--orphans` repair", false)
                } else {
                    sweeps(
                        "Except that (2) keeps docker data volumes, each `--orphans` repair",
                        true,
                    )
                }
            ),
            StoppedArchive { same: false, .. } => format!(
                "(2) `mxv repair --orphans{flag}`. {}",
                sweeps("The `--orphans` repair", !flag.is_empty())
            ),
        };
        format!(
            "An archive of {name} stopped partway, and `mxv repair --orphans` skips what it holds. To delete everything, run in order: (1) {first}; {rest}"
        )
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
            words.push(format!(
                "service data at {}, which holds the PostgreSQL cluster and its secret,",
                shown(dir)
            ));
        }
        words
    }
}

/// Returns the sentence that says what `repair`, the sentence's subject and
/// a run of `mxv repair --orphans`, covers. Without `--delete-volumes`, so
/// when `volumes` is false, that run neither lists nor deletes the docker
/// volumes that hold the data of a workspace. With it, its question and the
/// text of its dry run leave out some of them, which the JSON document
/// names.
fn sweeps(repair: &str, volumes: bool) -> String {
    let covers = if volumes {
        "covers everything"
    } else {
        "keeps docker data volumes and covers everything else"
    };
    format!(
        "{repair} {covers} that no record names, including what other removed workspaces left, and asks before it deletes; with `--dry-run --json` it lists all of that and deletes nothing"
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
        match self.archive {
            Some(HoldingArchive::Stopped(archive)) => write!(
                formatter,
                " Its {list} {remain}. {}",
                self.stopped_steps(archive)
            ),
            Some(HoldingArchive::Finished { containers_ran }) => write!(
                formatter,
                " Its {list} {remain}. {}",
                self.finished_steps(containers_ran)
            ),
            None => write!(
                formatter,
                " Its {list} {remain} until a repair deletes {them}. {}",
                sweeps("That repair", !self.left.volumes.is_empty())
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
        Recovery::Run(match self.archive {
            Some(HoldingArchive::Stopped(StoppedArchive { retired: true, .. })) => {
                Call::new(&["archive"]).value("workspace", &self.name)
            }
            Some(HoldingArchive::Stopped(StoppedArchive { retired: false, .. })) => {
                Call::new(&["repair"]).value("name", &self.name)
            }
            Some(HoldingArchive::Finished { containers_ran }) => {
                let remove = Call::new(&["remove"])
                    .flag("archived")
                    .value("name", &self.name);
                if containers_ran && !self.left.volumes.is_empty() {
                    remove.flag("delete_volumes")
                } else {
                    remove
                }
            }
            None => {
                let sweep = Call::new(&["repair"]).flag("orphans");
                // `mxv repair --orphans` keeps docker volumes without it.
                if self.left.volumes.is_empty() {
                    sweep
                } else {
                    sweep.flag("delete_volumes")
                }
            }
        })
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
