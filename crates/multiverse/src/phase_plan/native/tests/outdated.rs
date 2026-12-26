//! The warning of a plan whose PostgreSQL has an extension older than the
//! first version without a known fault, from control files that the tests
//! write.

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use super::{APP, Host, shown, vector_app};
use crate::runs::ProcessNote;

impl Host {
    /// Returns this host with a fake PostgreSQL 18.6, and the path of its
    /// control file of pgvector, whose directory exists.
    fn with_control() -> (Self, PathBuf) {
        let host = Self::new();
        let share = host.path("share");
        host.postgres_with(&shown(&share));
        fs::create_dir_all(share.join("extension")).unwrap();
        (host, share.join("extension/vector.control"))
    }

    /// Returns the warnings of the plan of `text` about its extensions, after
    /// checking that the plan looked once.
    fn warnings(&self, text: &str) -> Vec<String> {
        let _ = fs::remove_file(self.path("initdb.txt"));
        let built = self.planned(text).unwrap();
        assert_eq!(self.initdb_runs().len(), 1);
        assert!(built.extension_notes.iter().all(ProcessNote::is_warning));
        built
            .extension_notes
            .iter()
            .map(|note| note.message().to_owned())
            .collect()
    }
}

/// Returns a control file whose installed version is `version`.
fn control(version: &str) -> String {
    format!(
        "comment = 'vector data type'\ndefault_version = '{version}'\nmodule_pathname = '$libdir/vector'\nrelocatable = true\n"
    )
}

#[test]
fn a_pgvector_older_than_0_8_7_warns_with_both_versions_the_fault_and_what_to_do() {
    let (host, file) = Host::with_control();
    fs::write(&file, control("0.8.6")).unwrap();

    let expected = format!(
        "pgvector \"0.8.6\" of the PostgreSQL \"18.6\" at \"{}\" has a known fault, CVE-2026-103484, that a hostile app could use to run code outside the sandbox. pgvector 0.8.7 fixes it: upgrade pgvector for that PostgreSQL, and then run `mxv down` and `mxv up`, because an open connection keeps the old library",
        host.path("bin/postgres").display()
    );
    assert_eq!(host.warnings(&vector_app()), [expected]);
}

#[test]
fn versions_of_pgvector_compare_as_numbers() {
    let (host, file) = Host::with_control();
    for (version, warned) in [
        ("0.8.6", 1),
        ("0.8", 1),
        ("0.6.0", 1),
        ("0.8.6.9", 1),
        ("0.8.7", 0),
        ("0.8.10", 0),
        ("0.10.0", 0),
        ("1.0.0", 0),
        ("1", 0),
    ] {
        fs::write(&file, control(version)).unwrap();
        assert_eq!(host.warnings(&vector_app()).len(), warned, "{version}");
    }
}

#[test]
fn a_control_file_whose_version_cannot_be_read_or_compared_warns_of_nothing() {
    let (host, file) = Host::with_control();
    let long = format!("{}{}", control("0.8.6"), "# more\n".repeat(20_000));
    for text in [
        control("unknown"),
        control(""),
        control("0.8.6-dev"),
        control("0..6"),
        control("0.8.99999999999"),
        control("0.8.6\u{1b}[2J"),
        String::new(),
        "comment = 'default_version'\n".to_owned(),
        "# default_version = '0.8.6'\n".to_owned(),
        "default_versions = '0.8.6'\n".to_owned(),
        "default_version = '0.8.6\n".to_owned(),
        "default_version = '0.8.6''7'\n".to_owned(),
        "default_version =\n".to_owned(),
        long,
    ] {
        fs::write(&file, &text).unwrap();
        let shown: String = text.chars().take(60).collect();
        assert_eq!(host.warnings(&vector_app()), [""; 0], "{shown:?}");
    }
}

#[test]
fn the_version_line_reads_as_postgresql_reads_it() {
    let (host, file) = Host::with_control();
    for text in [
        "default_version='0.8.6'",
        "  default_version  =  '0.8.6'  # installed\r\n",
        "default_version '0.8.6'\n",
        // PostgreSQL takes the last of two.
        "default_version = '0.8.7'\ndefault_version = '0.8.6'\n",
    ] {
        fs::write(&file, text).unwrap();
        assert_eq!(host.warnings(&vector_app()).len(), 1, "{text:?}");
    }
    fs::write(&file, b"comment = '\xff'\ndefault_version = '0.8.6'\n").unwrap();
    assert_eq!(host.warnings(&vector_app()).len(), 1);
}

#[test]
fn a_control_file_that_is_no_regular_file_warns_of_nothing_and_does_not_hang() {
    let (host, file) = Host::with_control();
    fs::create_dir(&file).unwrap();
    assert_eq!(host.warnings(&vector_app()), [""; 0]);
    fs::remove_dir(&file).unwrap();

    // Nothing writes to the FIFO, so a plain open of it would wait for ever.
    let made = Command::new("mkfifo").arg(&file).status().unwrap();
    assert!(made.success());
    assert_eq!(host.warnings(&vector_app()), [""; 0]);
}

#[test]
fn several_services_that_name_pgvector_get_one_warning() {
    let (host, file) = Host::with_control();
    fs::write(&file, control("0.8.6")).unwrap();
    let text = format!(
        "{}[service.audit]\nkind = \"postgres\"\nextensions = [\"vector\"]\n",
        vector_app()
    );
    assert_eq!(host.warnings(&text).len(), 1);
}

#[test]
fn a_service_without_the_key_gets_no_warning_of_an_old_pgvector() {
    let (host, file) = Host::with_control();
    fs::write(&file, control("0.8.6")).unwrap();
    let built = host.planned(APP).unwrap();
    assert!(built.extension_notes.is_empty());
    assert_eq!(host.initdb_runs(), [""; 0]);
}

#[test]
fn the_version_of_pgvector_changes_no_part_of_the_plan() {
    let (host, file) = Host::with_control();
    host.data().ensure_secret().unwrap();
    fs::write(&file, control("0.8.6")).unwrap();
    let old = host.planned(&vector_app()).unwrap();
    fs::write(&file, control("0.8.7")).unwrap();
    let new = host.planned(&vector_app()).unwrap();
    // phase restarts a process whose part of the plan changed.
    assert_eq!(old.plan, new.plan);
}
