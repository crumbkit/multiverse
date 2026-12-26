//! A `[tasks.<name>]` table as TOML holds it.

use schemars::JsonSchema;
use serde::Deserialize;
use toml::Spanned;

/// One task as TOML holds it.
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(in crate::manifest) struct RawTask {
    /// The directory that it runs in, relative to the repository and inside
    /// it. The default is the repository's root.
    #[schemars(with = "Option<String>")]
    pub(in crate::manifest) dir: Option<Spanned<String>>,
    /// The program and its arguments, one string each. No shell reads them.
    #[schemars(with = "Vec<String>", length(min = 1))]
    pub(in crate::manifest) argv: Spanned<Vec<String>>,
    /// The names in `service` whose variables it receives. `mxv run` starts
    /// them first.
    #[serde(default)]
    #[schemars(with = "Vec<String>")]
    pub(in crate::manifest) needs: Vec<Spanned<String>>,
    /// Whether it waits for a place from deadband, the machine's job
    /// limiter. The default is true.
    pub(in crate::manifest) gate: Option<bool>,
    /// The secrets that `mxv run` gives it, each a variable that its starmap
    /// file declares with `source = "secret"` and a bind, or with a `source` in
    /// `secrets.<NAME>`. A person approves them for the task first. It may not
    /// list PATH, HOME, AI_AGENT or a variable that starts with MXV_, LD_ or
    /// DYLD_, and with
    /// `needs`, no variable that starts with AWS_ or that a service sets, nor
    /// with a postgres service one that starts with PG. It may list
    /// AWS_REGION when it needs no dynamodb, s3, sqs, kms, ses or sts
    /// service.
    #[serde(default)]
    #[schemars(with = "Vec<String>")]
    pub(in crate::manifest) secrets: Vec<Spanned<String>>,
    /// The starmap file that declares `secrets`, relative to the repository
    /// whatever `dir` is, a regular file inside it with no '..'. The default is
    /// starmap.toml in `dir`.
    #[schemars(with = "Option<String>")]
    pub(in crate::manifest) starmap: Option<Spanned<String>>,
}
