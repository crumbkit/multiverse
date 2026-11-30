//! The facts of the `smtp` kind: the name of its host app and the two URLs
//! that a process receives.
//!
//! Every smtp service of a workspace shares one inbox, which the host app
//! [`SMTP_APP`] runs with the host's Mailpit on 127.0.0.1 alone. Mailpit
//! receives SMTP on the ledger port `mxv-smtp` and serves the inbox's web
//! interface and its API, such as `GET /api/v1/messages`, on
//! `mxv-smtp-http`. It accepts any login, so a client that sends
//! credentials is not refused. It keeps the messages in a temporary
//! database that it deletes when it stops.

use crate::service::HOST;

/// The host app that runs the workspace's Mailpit.
pub const SMTP_APP: &str = "mxv-smtp";

/// The path that Mailpit answers with 200 once it serves, which the
/// readiness check of [`SMTP_APP`] requests.
pub(crate) const READY_PATH: &str = "/readyz";

/// The variable that names the server's version in the plan of
/// [`SMTP_APP`], so a new version of the host's Mailpit restarts it.
pub(crate) const VERSION_VARIABLE: &str = "MXV_MAILPIT_VERSION";

/// The flags that every start of Mailpit passes after its two addresses:
/// accept any SMTP login, also without TLS, and never ask GitHub for a
/// newer release.
pub(crate) const SETTINGS: [&str; 3] = [
    "--smtp-auth-accept-any",
    "--smtp-auth-allow-insecure",
    "--disable-version-check",
];

/// Returns the URL that a process sends mail to, on the host port `port`.
#[must_use]
pub(crate) fn url(port: &str) -> String {
    format!("smtp://{HOST}:{port}")
}

/// Returns the URL of the inbox's web interface and API, on the host port
/// `port`.
#[must_use]
pub(crate) fn inbox_url(port: &str) -> String {
    format!("http://{HOST}:{port}")
}
