use super::DockerId;
use crate::record::docker::DockerKind;

/// Every kind, among them the one that only JSON of a newer phase holds.
const KINDS: [DockerKind; 4] = [
    DockerKind::Container,
    DockerKind::Network,
    DockerKind::Volume,
    DockerKind::Unknown,
];

#[test]
fn a_printed_id_has_the_kind_of_its_object() {
    let hex = "4e".repeat(32);

    let container = DockerId::printed(DockerKind::Container, &hex);
    let network = DockerId::printed(DockerKind::Network, &hex);
    let volume = DockerId::printed(DockerKind::Volume, "phase-0b9f3c8e.data");

    assert!(matches!(&container, DockerId::Container(id) if id.as_str() == hex));
    assert!(matches!(&network, DockerId::Network(id) if id.as_str() == hex));
    assert!(matches!(&volume, DockerId::Volume(name) if name.as_str() == "phase-0b9f3c8e.data"));
    assert_ne!(container, network);
    assert_eq!(container.into_container().unwrap().as_str(), hex);
    assert_eq!(network.into_container(), None);
}

#[test]
fn printed_text_that_is_no_id_keeps_its_kind_and_every_byte_and_is_no_containers_id() {
    let long = "a".repeat(129);
    let odd = [
        "c0ffee",
        "sha256:c0ffee",
        "C0FFEE",
        " c0ffee ",
        "a/b",
        "-f",
        "é",
        long.as_str(),
    ];
    for kind in KINDS {
        for printed in odd {
            let id = DockerId::printed(kind, printed);
            assert_eq!(id.kind(), kind, "{printed}");
            assert_eq!(id.as_str(), printed, "{kind:?}");
            assert_eq!(id.into_container(), None, "{kind:?} {printed}");
        }
    }
}
