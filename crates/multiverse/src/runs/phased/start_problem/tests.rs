use std::path::Path;

use super::waited_for;
use crate::manifest::Manifest;
use crate::record::Workspace;
use crate::runs::Waited;

#[test]
fn a_service_waits_for_its_own_check_and_the_provisioning_and_a_oneshot_for_their_exit() {
    let manifest = Manifest::parse(
        "[service.cache]\nkind = \"redis\"\n[processes.seed]\nargv = [\"true\"]\noneshot = true\n",
        Path::new("/w/app/mxv.toml"),
    )
    .unwrap();
    let workspace = Workspace::new("triage".parse().unwrap(), "/w".into(), Vec::new());

    let waited = |unit| waited_for(&workspace, &manifest, unit);

    assert_eq!(waited("mxv-redis"), Waited::Service);
    assert_eq!(waited("mxv-provision"), Waited::Exit);
    assert_eq!(waited("seed"), Waited::Exit);
}
