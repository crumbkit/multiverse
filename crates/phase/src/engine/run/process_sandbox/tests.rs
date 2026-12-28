//! The tests of an app that would run without the sandbox.

use super::unsandboxed;
use crate::plan::{AppPlan, OwnServer, RunnerKind};
use crate::sandbox::SandboxError;
use crate::source::Source;

#[test]
fn an_own_server_is_refused_where_it_would_run_unsandboxed_and_every_other_app_is_not() {
    let reason = "the kernel offers no Landlock";
    let mut api = AppPlan::new(
        "api".parse().unwrap(),
        RunnerKind::Host,
        Source::checkout("/work/api".into(), None),
    );
    assert_eq!(unsandboxed(&api, reason), Ok(None));

    api.own_server = Some(OwnServer::new(false));

    let refused = unsandboxed(&api, reason);
    assert_eq!(refused, Err(SandboxError::Required(reason.to_owned())));
    assert!(refused.unwrap_err().to_string().contains(reason));
}
