//! The app `mxv-postgres`, which phase starts as
//! `mxv phase postgres <postgres> <service data> <port> <major>`, with the
//! superuser's password in the variable that
//! [`multiverse::POSTGRES_PASSWORD_VARIABLE`] names. It prepares the
//! workspace's cluster and then becomes the host's `postgres`, so phase's
//! keeper supervises and signals the server itself.

use std::ffi::OsString;
use std::path::PathBuf;

use multiverse::{PostgresCluster, Redacted, ServiceData, in_quotes};

#[cfg(test)]
mod tests;

/// Why `mxv phase postgres` did not start the server, with its code.
#[derive(Debug)]
pub(crate) struct StartFailure {
    /// The code, such as `mxv::postgres::init`.
    pub(crate) code: &'static str,
    /// What went wrong, in a sentence.
    pub(crate) message: String,
}

/// The code of a command line that is not one phase writes.
const USAGE: &str = "mxv::postgres::usage";

/// Returns the cluster that `words`, the arguments after
/// `mxv phase postgres`, name.
///
/// # Errors
///
/// Returns a [`StartFailure`] when they are not four, the port is not a
/// port number or the major version is not a number.
pub(crate) fn parse(words: &[OsString]) -> Result<PostgresCluster, StartFailure> {
    let usage = |what: &str| StartFailure {
        code: USAGE,
        message: format!(
            "the command takes the postgres program, the service data's directory, the port and the major version, and {what}"
        ),
    };
    let [program, data, port, major] = words else {
        return Err(usage(&format!("it got {} arguments", words.len())));
    };
    let port = port
        .to_str()
        .and_then(|port| port.parse::<u16>().ok())
        .filter(|port| *port != 0)
        .ok_or_else(|| usage("the port is not a port number"))?;
    let major = major
        .to_str()
        .and_then(|major| major.parse::<u32>().ok())
        .ok_or_else(|| usage("the major version is not a number"))?;
    Ok(PostgresCluster {
        program: PathBuf::from(program),
        major,
        data: ServiceData::at(PathBuf::from(data)),
        port,
    })
}

/// Returns the superuser's password from `vars`, the environment that
/// `main` read.
///
/// # Errors
///
/// Returns a [`StartFailure`] when the variable is missing or empty.
pub(crate) fn password(vars: &[(OsString, OsString)]) -> Result<Redacted, StartFailure> {
    vars.iter()
        .find(|(name, _)| name == multiverse::POSTGRES_PASSWORD_VARIABLE)
        .and_then(|(_, value)| value.to_str())
        .filter(|value| !value.is_empty())
        .map(|value| Redacted::from(value.to_owned()))
        .ok_or_else(|| StartFailure {
            code: USAGE,
            message: format!(
                "the environment holds no {}, the superuser's password, which only phase gives",
                multiverse::POSTGRES_PASSWORD_VARIABLE
            ),
        })
}

/// Prepares the cluster that `words` name with the password of `vars`, and
/// replaces this process with the server.
///
/// # Errors
///
/// Returns the [`StartFailure`] of the step that failed, and returns only
/// on a failure.
pub(crate) fn start(words: &[OsString], vars: &[(OsString, OsString)]) -> StartFailure {
    let prepared = parse(words).and_then(|cluster| {
        let password = password(vars)?;
        multiverse::prepare_postgres(&cluster, &password).map_err(|error| StartFailure {
            code: error.code(),
            message: error.to_string(),
        })?;
        Ok(cluster)
    });
    match prepared {
        Ok(cluster) => StartFailure {
            code: "mxv::postgres::init",
            message: format!(
                "{} could not be started: {}",
                in_quotes(&cluster.program.display()),
                multiverse::serve_postgres(&cluster)
            ),
        },
        Err(failure) => failure,
    }
}
