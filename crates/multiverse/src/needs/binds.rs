//! The provided variables of a manifest's processes whose bind names a
//! need, such as `{ provided = "multiverse/url", need = "dispatcher-http" }`.
//!
//! Each process's starmap file is the one that its `starmap` key names, or
//! `<cwd>/starmap.toml` when the key is absent and that file exists, as
//! the plan of `mxv up` reads it. [`need_variables`] reads only the
//! variables' names and rules, and never a value, a secret reference or a
//! URL.

use std::path::{Path, PathBuf};

use starmap::{Mode, Source, Spec, Unset};

use crate::manifest::{Manifest, StarmapFound};
use crate::phase_plan::lexical;
use crate::phase_plan::provided::{
    NEED, PORT_KIND, URL_KIND, found_reason, read_spec, starmap_file,
};
use crate::phase_plan::{Unrunnable, UnrunnableKind};

/// A provided variable of a process's starmap file whose bind names a
/// need of the process's manifest file.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct NeedVariable {
    /// The need that the bind names.
    pub need: String,
    /// The variable.
    pub variable: String,
    /// The process whose starmap file declares the variable.
    pub unit: String,
    /// The starmap file, relative to the checkout.
    pub file: PathBuf,
    /// Whether the starmap file requires the variable in local mode.
    pub required: bool,
}

/// Returns each provided variable of the starmap files of `manifest`'s
/// processes whose bind names a need, in the order of the processes'
/// names and then of the variables' names. `checkout` is the directory
/// that the manifest's paths are relative to.
///
/// # Errors
///
/// Returns [`Unrunnable`] of [`UnrunnableKind::StarmapInvalid`] for the
/// first starmap file that cannot be read or does not parse, or that is a
/// default `<cwd>/starmap.toml` that is a symbolic link, is not a regular
/// file or reaches outside the checkout. A file that does not parse is
/// named by each problem's line and code, and the message quotes no value
/// of the file, such as a secret's reference or a variable's name.
pub fn need_variables(
    manifest: &Manifest,
    checkout: &Path,
) -> Result<Vec<NeedVariable>, Unrunnable> {
    let mut found = Vec::new();
    for (name, process) in &manifest.processes {
        let (file, named) = starmap_file(checkout, process);
        // A process whose cwd is `.` would name its default file
        // `<checkout>/./starmap.toml`.
        let file = lexical(&file);
        let invalid = |reason: String| Unrunnable {
            kind: UnrunnableKind::StarmapInvalid { file: file.clone() },
            unit: Some(name.clone()),
            message: format!("the starmap file {} of `{name}` {reason}", file.display()),
        };
        if !named {
            match crate::manifest::starmap_file_found(&file, checkout) {
                Ok(()) => {}
                Err(StarmapFound::Missing) => continue,
                Err(other) => return Err(invalid(found_reason(other).to_owned())),
            }
        }
        let spec = read_spec(&file, name)?;
        let relative = file.strip_prefix(checkout).unwrap_or(&file).to_path_buf();
        let mut variables: Vec<NeedVariable> = bound(&spec)
            .map(|(need, variable, required)| NeedVariable {
                need: need.to_owned(),
                variable: variable.to_owned(),
                unit: name.clone(),
                file: relative.clone(),
                required,
            })
            .collect();
        variables.sort_by(|left, right| left.variable.cmp(&right.variable));
        found.extend(variables);
    }
    Ok(found)
}

/// Returns the need, the name and whether local mode requires it, of each
/// provided variable of `spec` whose bind is one of multiverse's kinds and
/// names a need.
fn bound(spec: &Spec) -> impl Iterator<Item = (&str, &str, bool)> {
    spec.variables().filter_map(|(name, variable)| {
        let Source::Provided(reference) = variable.source() else {
            return None;
        };
        if ![PORT_KIND, URL_KIND].contains(&reference.kind().as_str()) {
            return None;
        }
        let need = reference.qualifier(NEED)?;
        let required = matches!(variable.unset().in_mode(Mode::Local), Unset::Required);
        Some((need, name.as_str(), required))
    })
}
