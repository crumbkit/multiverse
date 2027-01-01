//! The tests of `mxv-aws` on Rustack.

use std::path::Path;

use super::super::tests::{
    APP, CACHE_AND_MAIL, Host, OBJECTS, SHOP, app, main_of, plan_of, resolved, resolved_process,
};
use crate::host_binary::HostServer;
use crate::manifest::Manifest;
use crate::phase_plan::{Built, PHASE_SETS};

#[test]
fn mxv_aws_runs_rustack() {
    let host = Host::new();
    host.rustack("0.12.2");
    let native = host.native_of(OBJECTS);
    assert!(
        matches!(&native.aws, Some(Ok(found)) if found.server == HostServer::Rustack),
        "{:?}",
        native.aws
    );
    let built = plan_of(OBJECTS, native).unwrap();
    let program = host.path("bin/rustack").display().to_string();
    assert_eq!(main_of(&built, "mxv-aws").run, [program.as_str()]);
    assert!(
        resolved(&built, "mxv-aws").contains_key("GATEWAY_LISTEN"),
        "{:?}",
        resolved(&built, "mxv-aws")
    );
    assert!(built.plan.app(&app("mxv-aws")).is_some());
}

#[test]
fn a_declared_role_leaves_mxv_provision_and_mxv_aws_unchanged() {
    let with_role = format!("{OBJECTS}\n[service.identity]\nkind = \"sts\"\nroles.orders = {{}}\n");
    let without_role = with_role.replace("roles.orders = {}\n", "");
    let argument = |built: &Built| main_of(built, "mxv-provision").run.last().unwrap().clone();

    let host = Host::new();
    host.rustack("0.12.2");
    let rustack = plan_of(&with_role, host.native_of(&with_role)).unwrap();
    let rustack_without = plan_of(&without_role, host.native_of(&without_role)).unwrap();
    assert_eq!(argument(&rustack), argument(&rustack_without));
    assert!(!argument(&rustack).contains("orders"));
}

/// Returns each variable, as its app and name, that `built` resolves for a
/// process of one of mxv's own apps and that phase sets itself.
fn phase_sets_in(built: &Built) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for plan in built.plan.apps() {
        let name = plan.name.as_str();
        if !name.starts_with("mxv-") {
            continue;
        }
        for process in &plan.processes {
            let names = resolved_process(built, name, &process.name).into_keys();
            found.extend(
                names
                    .filter(|variable| PHASE_SETS.contains(&variable.as_str()))
                    .map(|variable| (name.to_owned(), variable)),
            );
        }
    }
    found
}

#[test]
fn no_native_service_resolves_a_variable_that_phase_sets_itself() {
    let host = Host::new();
    host.postgres("18.6");
    host.redis("8.10.3");
    host.mailpit("1.27.6");
    host.mysql("9.7.4");
    host.rustack("0.12.2");
    host.data().ensure_secret().unwrap();
    let mut checked = Vec::new();
    for text in [APP, CACHE_AND_MAIL, SHOP, OBJECTS] {
        let built = plan_of(text, host.native_of(text)).unwrap();
        checked.extend(built.plan.apps().iter().map(|plan| plan.name.to_string()));
        assert_eq!(phase_sets_in(&built), [], "{text}");
    }
    for own in [
        "mxv-postgres",
        "mxv-redis",
        "mxv-smtp",
        "mxv-mysql",
        "mxv-aws",
        "mxv-provision",
    ] {
        assert!(
            checked.iter().any(|name| name == own),
            "{own} in {checked:?}"
        );
    }
}

/// The plan of `mxv-aws` on Rustack, with `{program}` in place of the path
/// of `rustack`.
const RUSTACK_PLAN: &str = r#"{"name":"mxv-aws","runner":"host","source":{"checkout":{"dir":"/work/triage/app","build":null}},"ports":{"mxv-aws":41006},"processes":[{"name":"main","kind":"long-running","run":["{program}"],"depends":[],"cwd":null,"env":["GATEWAY_LISTEN","SERVICES"],"inputs":{"services":"dynamodb,s3,sqs,kms,ses,sts","version":"0.12.2"},"port":"mxv-aws","publish":{},"volumes":{},"ready":{"check":{"http":{"path":"/_localstack/health"}},"period_ms":10000,"timeout_ms":1000,"success_threshold":1,"failure_threshold":3},"ready_timeout_ms":180000,"restart":{"policy":"no"},"stop":{"signal":"TERM","grace_ms":5000}}],"depends":[],"permissions":null,"overrides":[],"container":{"mounts":[],"caches":{},"user":null}}"#;

#[test]
fn the_plan_of_rustack_stays_byte_for_byte_as_it_was_and_runs_outside_the_sandbox() {
    let host = Host::new();
    host.rustack("0.12.2");
    let built = plan_of(OBJECTS, host.native_of(OBJECTS)).unwrap();
    let program = host.path("bin/rustack").display().to_string();
    assert_eq!(
        serde_json::to_string(built.plan.app(&app("mxv-aws")).unwrap()).unwrap(),
        RUSTACK_PLAN.replace("{program}", &program)
    );
}

#[test]
fn no_manifest_can_ask_for_what_the_sandbox_allows_mxvs_own_server() {
    let parsed = |permissions: &str, key: &str| {
        let text = format!(
            "[processes.web]\nargv = [\"web\"]\n{key}\n[processes.web.permissions]\n{permissions}\n"
        );
        Manifest::parse(&text, Path::new("/repo/mxv.toml"))
    };
    assert!(parsed("", "").is_ok());
    for key in ["own_server = true", "graalvm_signals = true"] {
        assert!(parsed(key, "").is_err(), "{key}");
        assert!(parsed("", key).is_err(), "{key}");
    }
}
