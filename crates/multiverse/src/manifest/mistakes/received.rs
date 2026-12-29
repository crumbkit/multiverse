//! The variables that a process receives, by name.

use std::collections::BTreeMap;
use std::path::Path;

use starmap::Source;

use crate::manifest::{Manifest, Process};
use crate::phase_plan::provided::{PORT_KIND, URL_KIND};
use crate::phase_plan::{PASSED_THROUGH, PHASE_SETS};
use crate::service::Login;
use crate::unit_variables::read_starmap;

/// The starts of the variables that name the proxy's hosts and URLs, which
/// a process receives when the manifest has routes.
const PROXY_PREFIXES: [&str; 3] = ["MXV_DOMAIN", "MXV_HOST", "MXV_URL"];

/// Reports whether `process`, named `unit` in `manifest`, receives the
/// variable `name`: from its `env` and `ports`, from a service that it
/// needs, from mxv's own environment, from the proxy, or as a provided or
/// secret variable of its starmap file below `checkout`. It reads the
/// starmap file last and only when nothing else gives the variable, and
/// takes a file that does not parse for none, because the command that
/// starts the process reports it.
pub(super) fn receives(
    manifest: &Manifest,
    unit: &str,
    process: &Process,
    checkout: Option<&Path>,
    name: &str,
) -> bool {
    sets(manifest, process, name)
        || PASSED_THROUGH.contains(&name)
        || PHASE_SETS.contains(&name)
        || (!manifest.routes.is_empty()
            && PROXY_PREFIXES.iter().any(|prefix| name.starts_with(prefix)))
        || checkout.is_some_and(|checkout| declared(checkout, unit, process, name))
}

/// Reports whether `process` of `manifest` receives the variable `name` from
/// its `env` or `ports` or from a service that it needs, so that its `ports`
/// cannot give the name to another port.
pub(super) fn sets(manifest: &Manifest, process: &Process, name: &str) -> bool {
    process.env.contains_key(name)
        || process.ports.contains_key(name)
        || manifest
            .service_variables(process, &BTreeMap::new(), &Login::listed())
            .contains_key(name)
}

/// Reports whether the starmap file of `process`, named `unit`, gives it
/// the variable `name`. A setting or an inherited variable reaches a
/// process only from the places that [`receives`] reads first.
fn declared(checkout: &Path, unit: &str, process: &Process, name: &str) -> bool {
    let Ok(Some((_, spec))) = read_starmap(checkout, unit, process) else {
        return false;
    };
    spec.variables()
        .filter(|(variable, _)| variable.as_str() == name)
        .any(|(_, variable)| match variable.source() {
            Source::Secret { .. } | Source::Generated { .. } => true,
            Source::Provided(reference) => {
                [PORT_KIND, URL_KIND].contains(&reference.kind().as_str())
            }
            Source::Setting { .. } | Source::Inherited | _ => false,
        })
}
