//! The app `mxv-mysql`, which phase starts as
//! `mxv phase mysql <mysqld> <service data> <port>`, with the admin's
//! password in the variable that [`multiverse::MYSQL_PASSWORD_VARIABLE`]
//! names. It prepares the workspace's server and then becomes the host's
//! `mysqld`, so phase's keeper supervises and signals the server itself.

use std::ffi::OsString;
use std::path::PathBuf;

use multiverse::{MysqlServer, Redacted, ServiceData, in_quotes};

use crate::postgres::StartFailure;

#[cfg(test)]
mod tests;

/// The code of a command line that is not one phase writes.
const USAGE: &str = "mxv::mysql::usage";

/// Returns the server that `words`, the arguments after `mxv phase mysql`,
/// name.
///
/// # Errors
///
/// Returns a [`StartFailure`] when they are not three or the port is not a
/// port number.
pub(crate) fn parse(words: &[OsString]) -> Result<MysqlServer, StartFailure> {
    let usage = |what: &str| StartFailure {
        code: USAGE,
        message: format!(
            "the command takes the mysqld program, the service data's directory and the port, and {what}"
        ),
    };
    let [program, data, port] = words else {
        return Err(usage(&format!("it got {} arguments", words.len())));
    };
    let port = port
        .to_str()
        .and_then(|port| port.parse::<u16>().ok())
        .filter(|port| *port != 0)
        .ok_or_else(|| usage("the port is not a port number"))?;
    Ok(MysqlServer {
        program: PathBuf::from(program),
        data: ServiceData::at(PathBuf::from(data)),
        port,
    })
}

/// Returns the admin's password from `vars`, the environment that `main`
/// read.
///
/// # Errors
///
/// Returns a [`StartFailure`] when the variable is missing or empty.
pub(crate) fn password(vars: &[(OsString, OsString)]) -> Result<Redacted, StartFailure> {
    vars.iter()
        .find(|(name, _)| name == multiverse::MYSQL_PASSWORD_VARIABLE)
        .and_then(|(_, value)| value.to_str())
        .filter(|value| !value.is_empty())
        .map(|value| Redacted::from(value.to_owned()))
        .ok_or_else(|| StartFailure {
            code: USAGE,
            message: format!(
                "the environment holds no {}, the admin's password, which only phase gives",
                multiverse::MYSQL_PASSWORD_VARIABLE
            ),
        })
}

/// Prepares the server that `words` name with the password of `vars`, and
/// replaces this process with it. It returns only on a failure.
pub(crate) fn start(words: &[OsString], vars: &[(OsString, OsString)]) -> StartFailure {
    let prepared = parse(words).and_then(|server| {
        let password = password(vars)?;
        multiverse::prepare_mysql(&server, &password).map_err(|error| StartFailure {
            code: error.code(),
            message: error.to_string(),
        })?;
        Ok(server)
    });
    match prepared {
        Ok(server) => StartFailure {
            code: "mxv::mysql::init",
            message: format!(
                "{} could not be started: {}",
                in_quotes(&server.program.display()),
                multiverse::serve_mysql(&server)
            ),
        },
        Err(failure) => failure,
    }
}
