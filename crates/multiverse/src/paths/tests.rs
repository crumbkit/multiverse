use std::path::Path;

use super::lexical;

#[test]
fn a_path_resolves_by_its_text_and_never_climbs_above_its_start() {
    let table = [
        // Absolute paths.
        ("/", "/"),
        ("/srv/app", "/srv/app"),
        ("/srv/../app", "/app"),
        ("/srv/app/..", "/srv"),
        ("/srv/app/../../mail", "/mail"),
        // `..` at the root stays at the root.
        ("/..", "/"),
        ("/../..", "/"),
        ("/../srv", "/srv"),
        ("/srv/../../../app", "/app"),
        // Repeated and trailing slashes.
        ("//", "/"),
        ("//srv///app//", "/srv/app"),
        ("/srv/app/", "/srv/app"),
        ("/srv//../app/", "/app"),
        ("srv//app/", "srv/app"),
        // `.` components.
        (".", ""),
        ("./", ""),
        ("/.", "/"),
        ("./srv/./app/.", "srv/app"),
        ("/srv/./../app", "/app"),
        // Empty and relative paths.
        ("", ""),
        ("srv", "srv"),
        ("srv/..", ""),
        ("srv/../app", "app"),
        ("..", ""),
        ("../srv", "srv"),
        ("srv/../../app", "app"),
        // Names that only look like `.` or `..`.
        ("/srv/...", "/srv/..."),
        ("/srv/..app/.git", "/srv/..app/.git"),
    ];

    for (path, expected) in table {
        // The texts are compared, because two `Path`s that differ in a
        // trailing slash or a `.` are equal.
        assert_eq!(
            lexical(Path::new(path)).as_os_str(),
            expected,
            "the path {path:?}"
        );
    }
}
