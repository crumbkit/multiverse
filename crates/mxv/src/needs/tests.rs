use std::path::{Path, PathBuf};

use super::{NeedsRow, WarningRow, absolute};

#[test]
fn a_relative_directory_is_made_absolute_against_the_current_one_without_dot_names() {
    let current = Path::new("/w/harness");
    assert_eq!(
        absolute(Some(current), Path::new(".")),
        PathBuf::from("/w/harness")
    );
    assert_eq!(
        absolute(Some(current), Path::new("../dispatcher/./")),
        PathBuf::from("/w/dispatcher")
    );
    assert_eq!(
        absolute(Some(current), Path::new("/srv/app")),
        PathBuf::from("/srv/app")
    );
}

#[test]
fn each_warning_prints_as_a_line_with_its_file_line_and_code() {
    let row = NeedsRow {
        dir: "/w/harness".to_owned(),
        origin: "github.com/acme/harness".to_owned(),
        needs: Vec::new(),
        provides: Vec::new(),
        warnings: vec![
            WarningRow {
                code: "mxv::needs::service_keys".to_owned(),
                file: "mxv.toml".to_owned(),
                line: Some(30),
                message: "the need `db` names no provider".to_owned(),
            },
            WarningRow {
                code: "mxv::needs::renamed".to_owned(),
                file: "mxv.toml".to_owned(),
                line: None,
                message: "renamed".to_owned(),
            },
        ],
    };
    assert_eq!(
        row.child_lines(),
        [
            "warning: \"mxv.toml\":30: mxv::needs::service_keys: the need `db` names no provider",
            "warning: \"mxv.toml\": mxv::needs::renamed: renamed",
        ]
    );
}
