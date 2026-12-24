use std::path::PathBuf;

use crate::engine::container::names::{Identity, Label, LabelPrefix, Scope, VolumeKey};
use crate::engine::container::volumes::app_volume_labels;
use crate::name::WorkspaceId;
use crate::phase::Phase;

fn scope() -> Scope {
    let identity = Identity {
        id: "ws-1".parse().unwrap(),
        run_record: PathBuf::from("/state/a=b $HOME/ws-1.json"),
        labels: LabelPrefix::mxv(),
    };
    Scope::app(identity, &"db".parse().unwrap())
}

#[test]
fn the_labels_of_a_container_and_of_a_volume_start_with_the_objects_own_and_keep_their_order() {
    let container: Vec<String> = scope().labels(Label::Container, "server").pairs().collect();
    let volume: Vec<String> = scope().labels(Label::Volume, "data").pairs().collect();

    assert_eq!(
        container,
        [
            "mxv.container=server",
            "mxv.workspace-id=ws-1",
            "mxv.run-record=/state/a=b $HOME/ws-1.json",
            "mxv.app=db",
        ]
    );
    assert_eq!(
        volume,
        [
            "mxv.volume=data",
            "mxv.workspace-id=ws-1",
            "mxv.run-record=/state/a=b $HOME/ws-1.json",
        ]
    );
    assert_eq!(
        scope().labels(Label::Volume, "data").arguments(),
        [
            "--label",
            "mxv.volume=data",
            "--label",
            "mxv.workspace-id=ws-1",
            "--label",
            "mxv.run-record=/state/a=b $HOME/ws-1.json",
        ]
    );
}

#[test]
fn the_labels_that_a_host_program_gives_a_data_volume_are_those_of_its_scope_in_the_same_order() {
    let phase = Phase::new("/state/phase".into());
    let id = WorkspaceId::try_from("ws-1".to_owned()).unwrap();
    let volume = VolumeKey::new("data").unwrap();

    let labels = app_volume_labels(&phase, &id, &volume);

    let keys: Vec<&str> = labels
        .iter()
        .filter_map(|label| label.split_once('='))
        .map(|(key, _)| key)
        .collect();
    assert_eq!(keys, ["mxv.volume", "mxv.workspace-id", "mxv.run-record"]);
}
