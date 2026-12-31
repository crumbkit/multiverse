//! Tells the program that links multiverse which unit [`Runs::up`] has waited
//! long for, and what for.

use std::collections::BTreeMap;
use std::time::Duration;

use phase::{Phase, WaitNotice};

use super::start_problem::waited_for;
use crate::manifest::Manifest;
use crate::record::Workspace;
use crate::runs::{Runs, Waited};

/// What [`Runs::with_wait_notice`] names: how long a wait takes before the
/// call, and what to call with the unit, what `up` waits for, and how long it
/// waits in all.
pub(in crate::runs) type LongWaits = (Duration, fn(&str, &Waited, Duration));

impl Runs {
    /// Returns the phase of these run files, which calls what
    /// [`Runs::with_wait_notice`] named for each unit of `manifest` and each of
    /// mxv's own apps that a start in `workspace` waits long for. The
    /// workspace holds its ports already.
    pub(super) fn telling_phase(&self, workspace: &Workspace, manifest: &Manifest) -> Phase {
        let Some((after, tell)) = self.long_waits else {
            return self.phase.clone();
        };
        let units = manifest.start_order(&[]).unwrap_or_default();
        let waits: BTreeMap<String, Waited> = manifest
            .service_apps()
            .into_iter()
            .chain(units.iter().map(ToString::to_string))
            .map(|unit| {
                let waited = waited_for(workspace, manifest, &unit);
                (unit, waited)
            })
            .collect();
        let notice = WaitNotice::new(after, move |wait| {
            if let Some(waited) = waits.get(wait.app.as_str()) {
                tell(wait.app.as_str(), waited, wait.limit);
            }
        });
        self.phase.clone().with_wait_notice(notice)
    }
}
