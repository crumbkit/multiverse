//! The warnings of a sandboxed process whose provided variables bind a
//! provider that its sandbox does not let it reach.

use std::collections::BTreeSet;

use phase::AppName;

use crate::needs::{Met, ProvidedVariable};
use crate::runs::ProcessNote;

/// Returns the warnings of the sandboxed process `name`, whose provided
/// variables are `met` and whose `permissions.connect` names `connect`.
///
/// It gives one warning for each host of a deployed provider that a
/// variable binds: the sandbox lets the process reach no host off the
/// machine until phase's allowlist proxy exists, so its calls to the host
/// fail. It gives one warning for each unit of another checkout that a
/// variable binds as `<checkout>/<unit>` and `connect` omits, because the
/// sandbox lets the process connect only to the units that `connect`
/// names. `up` starts the process either way.
pub(in crate::phase_plan) fn unreachable(
    name: &str,
    met: &[ProvidedVariable],
    connect: &BTreeSet<AppName>,
) -> Vec<ProcessNote> {
    let mut hosts = BTreeSet::new();
    let mut units = BTreeSet::new();
    for provided in met {
        match &provided.met {
            Met::Deployed { url, .. } => {
                if let Ok(url) = url.parse::<crate::manifest::deployed::DeployedUrl>() {
                    hosts.insert(url.host().to_owned());
                }
            }
            Met::Port {
                checkout: Some(checkout),
                unit,
                ..
            } if unit != name && !connect.contains(unit.as_str()) => {
                let prefix = format!("{}-", crate::lookup::checkout_prefix(checkout));
                let own = unit.strip_prefix(&prefix).unwrap_or(unit);
                units.insert(format!("{checkout}/{own}"));
            }
            Met::Port { .. } | Met::Unset => {}
        }
    }
    let deployed = hosts.into_iter().map(|host| ProcessNote::DeployedUnreachable {
        message: format!(
            "started `{name}`, which is sandboxed and binds the deployed host {host}, and the sandbox lets it reach no host off the machine until phase's allowlist proxy exists, so its calls to {host} fail"
        ),
        host,
    });
    let unconnected = units.into_iter().map(|unit| ProcessNote::Unconnected {
        message: format!(
            "started `{name}`, which is sandboxed and binds `{unit}`, which its `connect` omits, so its calls there fail; add `\"{unit}\"` to its `depends_on` and `permissions.connect`"
        ),
        unit,
    });
    deployed.chain(unconnected).collect()
}
