//! The next steps of a removal that did not finish.

use crumbkit::{Call, Recovery, Then};

use super::super::add::DRY_RUN;
use super::super::steps::Steps;
use super::{HoldingArchive, RemoveUnfinished, StoppedArchive};
use crate::archive::failure::Finisher;

impl RemoveUnfinished {
    /// Returns `mxv repair --orphans`.
    fn sweep(&self) -> Call {
        Call::new(&["repair"]).flag("orphans")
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

    /// Returns `mxv remove --archived` of the name.
    fn remove_archive(&self) -> Then {
        Then::Terminal(
            Call::new(&["remove"])
                .flag("archived")
                .value("name", &self.name),
        )
    }

    /// Returns the steps that delete what remains, in order, after the first
    /// one, which deletes nothing that a person made.
    pub(super) fn steps(&self) -> Steps {
        match self.archive.as_ref().map(|(archive, _)| *archive) {
            Some(HoldingArchive::Stopped(archive)) => self.stopped_steps(archive),
            Some(HoldingArchive::Finished { in_the_way }) => self.finished_steps(in_the_way),
            None => {
                Steps::from(self.listing()).or(self.swept(check_rest("after the dry run", true)))
            }
        }
    }

    /// Returns the check of a finished archive that a person keeps, and then
    /// the commands that delete the archive and what remains.
    /// `mxv remove --archived` deletes no run files, so `mxv repair --orphans`
    /// deletes those once the archive is gone.
    fn finished_steps(&self, in_the_way: bool) -> Steps {
        let name = &self.name;
        let services = self.left.services.is_some();
        let deleted = if services {
            "the archive and the service data"
        } else {
            "the archive"
        };
        let stay = if services {
            "the service data stays"
        } else {
            // Only phase's run record or logs, which the message counts as
            // run files.
            "what it holds stays"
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
            self.remove_archive(),
        ));
        if self.left.run_files.is_none() {
            return steps;
        }
        steps.or(Recovery::after(
            check_rest("once the archive is deleted", true),
            Then::Terminal(Call::new(&["repair"]).flag("orphans")),
        ))
    }

    /// Returns the commands that delete what remains beside `archive`, in
    /// order.
    fn stopped_steps(&self, archive: StoppedArchive) -> Steps {
        let name = &self.name;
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
            } => first.or(Recovery::after(
                format!(
                    "once the archive is finished, check that you need nothing that it holds, because the command deletes it and what remains, and no restore can bring {name} back"
                ),
                self.remove_archive(),
            )),
            // A sweep keeps the service data of an id that an archive held
            // when the sweep started, one that is aside included, so the
            // sweep that deletes the archive keeps it.
            StoppedArchive {
                same: true,
                finisher: Finisher::Repair | Finisher::Abandon,
            } => first
                .or(Recovery::after(
                    "once the archive is aside, check that you need no archive that a repair moved aside and nothing else that no record names, because the command deletes each such archive with the only copies of its files, and all else that no record names, service data and what other removed workspaces left included",
                    Then::Terminal(
                        Call::new(&["repair"])
                            .flag("orphans")
                            .flag("delete_aside"),
                    ),
                ))
                .or(sweep(check_rest("once those archives are deleted", false))),
            StoppedArchive { same: false, .. } => first.or(sweep(check_rest("after that", true))),
        }
    }
}

/// Returns the check, `when` it is time for it, before a run of `mxv repair
/// --orphans`, which says what the run deletes, service data included, and
/// the archives that a repair moved aside unless `keeps_aside`.
fn check_rest(when: &str, keeps_aside: bool) -> String {
    let kept = if keeps_aside {
        ", and keeps each archive that a repair moved aside"
    } else {
        ""
    };
    format!(
        "{when}, check that you need nothing that no record names, because the command deletes all of it, service data and what other removed workspaces left included{kept}"
    )
}
