//! The environment of a program that mxv finds on the caller's `PATH` to
//! read or check a secret source.

use std::ffi::OsString;

use secrecy::ExposeSecret;

use super::CallerEnvironment;

impl CallerEnvironment {
    /// Returns the environment of a program that mxv found on the caller's
    /// `PATH` to read or check a secret source, such as `gh` or `aws`:
    /// every variable of the caller but those of `withheld`, with `PATH`
    /// holding only its absolute directories, as
    /// [`crate::host_binary::absolute_path`] returns them.
    pub(crate) fn for_source_program(&self, withheld: &[&str]) -> Vec<(String, OsString)> {
        let path = crate::host_binary::absolute_path(&self.path_dirs());
        self.vars
            .iter()
            .filter(|(name, _)| name.as_str() != "PATH" && !withheld.contains(&name.as_str()))
            .map(|(name, value)| (name.clone(), OsString::from(value.expose_secret())))
            .chain(std::iter::once(("PATH".to_owned(), path)))
            .collect()
    }
}
