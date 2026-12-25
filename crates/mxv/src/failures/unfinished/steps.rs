//! The next steps of a removal that did not finish.

use crumbkit::{Call, Recovery, Then};

use super::super::add::DRY_RUN;
use super::super::steps::Steps;
use super::{HoldingArchive, RemoveUnfinished, StoppedArchive};
use crate::archive::failure::Finisher;

impl RemoveUnfinished {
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
    pub(super) fn steps(&self) -> Steps {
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
}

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
