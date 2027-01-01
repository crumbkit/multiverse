//! A fake PostgreSQL 18.6 with pgvector, whose installed version the test
//! chooses, for tests that need no real server and no old pgvector.

#![expect(
    clippy::disallowed_methods,
    reason = "the test helper writes fake postgres scripts and control files"
)]

use std::fs;
use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

/// The manifest of a postgres service that names pgvector.
pub(crate) const VECTOR_DB: &str =
    "[service.db]\nkind = \"postgres\"\nextensions = [\"vector\"]\nenv = { DB_URL = \"{url}\" }\n";

/// Writes `postgres`, `initdb` and `psql` into `bin`. The server makes a
/// cluster, says that it is ready and serves nothing until it is stopped, and
/// `psql` accepts every statement. pgvector's control file, in `share`, names
/// the version `pgvector`.
pub(crate) fn install(bin: &Path, share: &Path, pgvector: &str) {
    let programs = [
        (
            "initdb",
            format!(
                "case \"$*\" in *--show*) echo 'share_path={}' >&2; exit 0;; esac\ncat > /dev/null\nmkdir \"$2\" && echo 18 > \"$2/PG_VERSION\"",
                share.display()
            ),
        ),
        (
            "postgres",
            "case \"$1\" in\n--version) echo 'postgres (PostgreSQL) 18.6'; exit 0;;\n--single) cat > /dev/null; exit 0;;\nesac\necho 'database system is ready to accept connections'\nexec sleep 600"
                .to_owned(),
        ),
        ("psql", "cat > /dev/null".to_owned()),
    ];
    fs::create_dir_all(bin).unwrap();
    for (name, body) in programs {
        let path = bin.join(name);
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    set_pgvector(share, pgvector);
}

/// Makes `pgvector` the version that the control file in `share` names, as an
/// upgrade of pgvector does.
pub(crate) fn set_pgvector(share: &Path, pgvector: &str) {
    fs::create_dir_all(share.join("extension")).unwrap();
    fs::write(
        share.join("extension/vector.control"),
        format!(
            "comment = 'vector data type'\ndefault_version = '{pgvector}'\nmodule_pathname = '$libdir/vector'\n"
        ),
    )
    .unwrap();
}
