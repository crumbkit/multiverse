//! The run of the provisioning's SQL by the host's `psql`.

use std::time::{Duration, Instant};

use secrecy::ExposeSecret;

use super::PostgresSpec;
use crate::clock;
use crate::disk::service_data::ServiceSecret;
use crate::printable::in_quotes;
use crate::process::{self, Ran};
use crate::provision::ProvisionError;
use crate::service::HOST;
use crate::service::native::postgres::{SECRET_VARIABLE, SUPERUSER};

/// How long `psql` may wait to connect.
const CONNECT_SECONDS: &str = "10";

/// Creates the databases and roles of `spec` with `psql`, whose output
/// lands in the log of `mxv-provision`, and logs one line.
///
/// # Errors
///
/// Returns [`ProvisionError::NoBackend`] when the spec has no port,
/// [`ProvisionError::NoSecret`] without a secret, and
/// [`ProvisionError::Postgres`] when `psql` fails or the deadline passes.
pub(crate) fn provision(
    spec: &PostgresSpec,
    secret: Option<&ServiceSecret>,
    deadline: Instant,
    log: &mut dyn FnMut(&str),
) -> Result<(), ProvisionError> {
    let resource = "postgres databases and roles".to_owned();
    let port = spec.port.ok_or_else(|| ProvisionError::NoBackend {
        resource: resource.clone(),
    })?;
    let secret = secret.ok_or(ProvisionError::NoSecret)?;
    let words: Vec<String> = [
        spec.psql.display().to_string().as_str(),
        "-X",
        "-q",
        "-v",
        "ON_ERROR_STOP=1",
        "-f",
        "-",
    ]
    .map(str::to_owned)
    .to_vec();
    let (port, password) = (port.to_string(), secret.password(SUPERUSER));
    let set = [
        ("PGHOST", HOST),
        ("PGPORT", port.as_str()),
        ("PGUSER", SUPERUSER),
        ("PGDATABASE", "postgres"),
        ("PGPASSWORD", password.expose_secret()),
        ("PGCONNECT_TIMEOUT", CONNECT_SECONDS),
    ];
    let wait = deadline
        .saturating_duration_since(clock::now())
        .max(Duration::from_secs(1));
    let ran = process::run_logged(
        &words,
        &set,
        &[SECRET_VARIABLE],
        spec.sql(secret).into_bytes(),
        wait,
    );
    let failed = match ran {
        Ran::Exited { success: true, .. } => {
            log(&format!(
                "databases {} and their roles exist",
                spec.databases
                    .iter()
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
            return Ok(());
        }
        Ran::Exited { .. } => "exited with an error, which it wrote above",
        Ran::Unstartable => "could not be started",
        Ran::TimedOut => "did not finish before the deadline",
    };
    Err(ProvisionError::Postgres {
        message: format!("{} {failed}", in_quotes(&spec.psql.display())),
    })
}
