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
use crate::paths::lexical;
use crate::phase_plan::Unrunnable;
use crate::phase_plan::provided::{
    NEED, PORT_KIND, URL_KIND, found_reason, read_spec, starmap_file, starmap_invalid,
};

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
    /// Whether the bind gives the variable a URL, `multiverse/url`, and
    /// not a port number, `multiverse/port`.
    pub url: bool,
}

/// Returns each provided variable of the starmap files of `manifest`'s
/// processes whose bind names a need, in the order of the processes'
/// names and then of the variables' names. `checkout` is the directory
/// that the manifest's paths are relative to.
///
/// # Errors
///
/// Returns [`Unrunnable`] of [`crate::UnrunnableKind::StarmapInvalid`] for the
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
        if !named {
            match crate::manifest::starmap_file_found(&file, checkout) {
                Ok(()) => {}
                Err(StarmapFound::Missing) => continue,
                Err(other) => {
                    return Err(starmap_invalid(
                        &file,
                        checkout,
                        name.as_str(),
                        found_reason(other),
                    ));
                }
            }
        }
        let spec = read_spec(&file, checkout, name.as_str())?;
        let relative = file.strip_prefix(checkout).unwrap_or(&file).to_path_buf();
        let mut variables: Vec<NeedVariable> = bound(&spec)
            .map(|(need, variable, required, url)| NeedVariable {
                need: need.to_owned(),
                variable: variable.to_owned(),
                unit: name.to_string(),
                file: relative.clone(),
                required,
                url,
            })
            .collect();
        variables.sort_by(|left, right| left.variable.cmp(&right.variable));
        found.extend(variables);
    }
    Ok(found)
}

/// Returns the need, the name, whether local mode requires it and whether
/// its bind gives a URL, of each provided variable of `spec` whose bind is
/// one of multiverse's kinds and names a need.
fn bound(spec: &Spec) -> impl Iterator<Item = (&str, &str, bool, bool)> {
    spec.variables().filter_map(|(name, variable)| {
        let Source::Provided(reference) = variable.source() else {
            return None;
        };
        if ![PORT_KIND, URL_KIND].contains(&reference.kind().as_str()) {
            return None;
        }
        let need = reference.qualifier(NEED)?;
        let required = matches!(variable.unset().in_mode(Mode::Local), Unset::Required);
        Some((
            need,
            name.as_str(),
            required,
            reference.kind().as_str() == URL_KIND,
        ))
    })
}

/// Returns each provided variable whose bind names a need, as
/// [`need_variables`] does, from the starmap files that `read` returns by
/// their path relative to the checkout, such as files of a branch of a
/// mirror that no checkout holds yet. A file that `read` does not return,
/// or that does not parse, gives no variable.
pub(crate) fn need_variables_read(
    manifest: &Manifest,
    read: &dyn Fn(&Path) -> Option<String>,
) -> Vec<NeedVariable> {
    let mut found = Vec::new();
    for (name, process) in &manifest.processes {
        let (file, _) = starmap_file(Path::new(""), process);
        let file = lexical(&file);
        let Some(spec) = read(&file).and_then(|text| Spec::parse(&text).ok()) else {
            continue;
        };
        let mut variables: Vec<NeedVariable> = bound(&spec)
            .map(|(need, variable, required, url)| NeedVariable {
                need: need.to_owned(),
                variable: variable.to_owned(),
                unit: name.to_string(),
                file: file.clone(),
                required,
                url,
            })
            .collect();
        variables.sort_by(|left, right| left.variable.cmp(&right.variable));
        found.extend(variables);
    }
    found
}
