//! An object whose id docker prints in another form than its kind's is
//! found, looked at and removed as any other object.

use std::time::Duration;

use super::{Fake, WORKSPACE_ID, name, object, workspace};
use crate::engine::container::ContainerState;
use crate::record::docker::{Docker, DockerId, DockerKind};

/// A container id that is not 64 lowercase hexadecimal digits.
const ODD: &str = "sha256:c0ffee";

#[test]
fn an_object_whose_printed_id_is_no_id_of_its_kind_is_found_and_removed_by_what_docker_printed() {
    for (kind, command) in [
        (DockerKind::Container, "rm"),
        (DockerKind::Network, "network rm"),
        (DockerKind::Volume, "volume rm"),
    ] {
        let fake = Fake::new();
        fake.object(&["db", ODD], [ODD, WORKSPACE_ID]);
        let workspace = workspace();
        let db = name("db");
        let docker = fake.docker();

        let found = docker
            .find(&object(&workspace, kind, &db, None))
            .unwrap()
            .unwrap();
        docker.remove(&found, Duration::ZERO).unwrap();

        assert_eq!(found, DockerId::printed(kind, ODD));
        assert_eq!(found.as_str(), ODD);
        assert!(!fake.has(ODD), "{kind:?}");
        let calls = fake.calls();
        let removal = calls.lines().last().unwrap();
        assert!(removal.starts_with(command), "{calls}");
        assert!(removal.ends_with(&format!("-- {ODD}")), "{calls}");
        assert_eq!(
            docker
                .find(&object(&workspace, kind, &db, Some(&found)))
                .unwrap(),
            None,
            "{kind:?}"
        );
    }
}

#[test]
fn the_state_of_a_container_whose_printed_id_is_no_container_id_is_seen() {
    let fake = Fake::new();
    let labels = serde_json::json!({
        "mxv.workspace-id": WORKSPACE_ID,
        "mxv.run-record": super::RUN_RECORD,
    });
    fake.labelled(&["db"], ODD, &format!("{labels}\nrunning 0\n0 "));
    let workspace = workspace();

    let seen = fake
        .docker()
        .container_seen(&object(
            &workspace,
            DockerKind::Container,
            &name("db"),
            None,
        ))
        .unwrap()
        .unwrap();

    assert_eq!(seen.state, ContainerState::Running);
}
