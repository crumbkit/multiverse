#![expect(
    clippy::disallowed_methods,
    reason = "the tests build a scratch root folder and read the files that an install wrote"
)]

use std::net::{Ipv4Addr, SocketAddr, TcpListener};
use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
use std::path::{Path, PathBuf};

use super::{InstallError, Layout, Request, install, uninstall};
use crate::forward::{JOBS, Ports, copy_path};

/// A scratch root folder with a stand-in `launchctl` that records its
/// calls and keeps the loaded jobs as files, and a stand-in `lsof`.
struct Scratch {
    _dir: tempfile::TempDir,
    root: PathBuf,
    tools: PathBuf,
    state: PathBuf,
    layout: Layout,
}

const LAUNCHCTL: &str = r#"#!/bin/sh
dir=$(dirname "$0")
echo "$*" >> "$dir/launchctl.log"
case "$1" in
  print) [ -e "$dir/loaded/${2#system/}" ] ;;
  bootstrap) touch "$dir/loaded/$(basename "$3" .plist)" ;;
  bootout) rm -f "$dir/loaded/${2#system/}" ;;
  *) exit 0 ;;
esac
"#;

const LSOF: &str = "#!/bin/sh\nprintf 'p7\\ncOrbStack Helper\\nLsomeone\\n'\n";

fn uid() -> u32 {
    rustix::process::getuid().as_raw()
}

/// Returns two loopback ports that nothing listens on now. It holds the first
/// while it asks for the second, so the two always differ.
fn two_free_ports() -> Ports {
    let held = [(); 2].map(|()| TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap());
    let [http, https] = held.map(|listener| listener.local_addr().unwrap().port());
    Ports { http, https }
}

fn script(path: &Path, text: &str) {
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

impl Scratch {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("root");
        for path in ["Library/LaunchDaemons", "Library/Application Support"] {
            std::fs::create_dir_all(root.join(path)).unwrap();
        }
        for path in [
            "Library",
            "Library/LaunchDaemons",
            "Library/Application Support",
        ] {
            std::fs::set_permissions(root.join(path), std::fs::Permissions::from_mode(0o755))
                .unwrap();
        }
        let tools = dir.path().join("tools");
        std::fs::create_dir_all(tools.join("loaded")).unwrap();
        script(&tools.join("launchctl"), LAUNCHCTL);
        script(&tools.join("lsof"), LSOF);
        let state = dir.path().join("state");
        std::fs::create_dir(&state).unwrap();
        std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o700)).unwrap();
        let layout = Layout {
            root: root.clone(),
            launchctl: tools.join("launchctl"),
            id: PathBuf::from("/usr/bin/id"),
            lsof: tools.join("lsof"),
            owner: uid(),
            ports: two_free_ports(),
            probe: |_| true,
        };
        Self {
            _dir: dir,
            root,
            tools,
            state,
            layout,
        }
    }

    fn request(&self, program: &[u8]) -> Request {
        Request {
            euid: uid(),
            sudo_uid: Some(uid().to_string()),
            state: self.state.clone(),
            program: program.to_vec(),
        }
    }

    fn calls(&self) -> Vec<String> {
        std::fs::read_to_string(self.tools.join("launchctl.log"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    fn forget_calls(&self) {
        let _ = std::fs::remove_file(self.tools.join("launchctl.log"));
    }
}

#[test]
fn a_first_install_writes_the_copy_and_four_plists_and_bootstraps_each_job() {
    let scratch = Scratch::new();
    let done = install(&scratch.layout, &scratch.request(b"relay bytes")).unwrap();
    assert_eq!((done.loaded, done.restarted), (4, 0));
    let copy = copy_path(&scratch.root);
    assert_eq!(std::fs::read(&copy).unwrap(), b"relay bytes");
    assert_eq!(std::fs::metadata(&copy).unwrap().mode() & 0o7777, 0o755);
    for job in &JOBS {
        let plist = job.plist_path(&scratch.root);
        assert_eq!(std::fs::metadata(&plist).unwrap().mode() & 0o7777, 0o644);
        let text = std::fs::read_to_string(&plist).unwrap();
        assert!(text.contains(&job.socket(&scratch.state).display().to_string()));
        assert!(
            text.contains("<string>/Library/Application Support/mxv/forward/mxv-forward</string>")
        );
    }
    let calls = scratch.calls();
    for job in &JOBS {
        assert!(
            calls.contains(&format!("enable system/{}", job.label)),
            "{calls:?}"
        );
        assert!(
            calls.contains(&format!(
                "bootstrap system {}",
                job.plist_path(&scratch.root).display()
            )),
            "{calls:?}"
        );
    }
    assert!(
        !calls.iter().any(|call| call.starts_with("bootout")),
        "{calls:?}"
    );
}

#[test]
fn a_reinstall_over_a_working_forwarder_restarts_each_job_and_keeps_its_socket() {
    let scratch = Scratch::new();
    install(&scratch.layout, &scratch.request(b"old")).unwrap();
    scratch.forget_calls();
    let done = install(&scratch.layout, &scratch.request(b"new")).unwrap();
    assert_eq!((done.loaded, done.restarted), (0, 4));
    assert_eq!(std::fs::read(copy_path(&scratch.root)).unwrap(), b"new");
    let calls = scratch.calls();
    for job in &JOBS {
        assert!(
            calls.contains(&format!("kickstart -k system/{}", job.label)),
            "{calls:?}"
        );
    }
    assert!(
        !calls
            .iter()
            .any(|call| call.starts_with("bootout") || call.starts_with("bootstrap")),
        "{calls:?}"
    );
}

#[test]
fn a_reinstall_for_another_state_directory_replaces_each_job() {
    let mut scratch = Scratch::new();
    install(&scratch.layout, &scratch.request(b"old")).unwrap();
    let moved = scratch.state.with_file_name("moved");
    std::fs::create_dir(&moved).unwrap();
    std::fs::set_permissions(&moved, std::fs::Permissions::from_mode(0o700)).unwrap();
    scratch.state = moved;
    scratch.forget_calls();
    let done = install(&scratch.layout, &scratch.request(b"old")).unwrap();
    assert_eq!(done.loaded, 4);
    let calls = scratch.calls();
    let first = &JOBS[0];
    let bootout = calls
        .iter()
        .position(|call| *call == format!("bootout system/{}", first.label))
        .unwrap();
    let bootstrap = calls
        .iter()
        .position(|call| call.starts_with("bootstrap") && call.contains(first.label))
        .unwrap();
    assert!(bootout < bootstrap, "{calls:?}");
}

fn refusal(scratch: &Scratch, request: &Request) -> InstallError {
    let error = install(&scratch.layout, request).unwrap_err();
    assert!(!copy_path(&scratch.root).exists(), "{error}");
    error
}

#[test]
fn install_refuses_a_user_other_than_root() {
    let scratch = Scratch::new();
    let mut request = scratch.request(b"x");
    request.euid = uid() + 1;
    assert!(matches!(refusal(&scratch, &request), InstallError::NotRoot));
}

#[test]
fn install_refuses_a_missing_root_or_unparseable_sudo_uid() {
    let scratch = Scratch::new();
    let mut request = scratch.request(b"x");
    request.sudo_uid = None;
    assert!(matches!(
        refusal(&scratch, &request),
        InstallError::NoSudoUid
    ));
    for value in ["0", "", "501x", "-1"] {
        request.sudo_uid = Some(value.to_owned());
        assert!(
            matches!(refusal(&scratch, &request), InstallError::BadSudoUid(_)),
            "{value}"
        );
    }
}

#[test]
fn install_refuses_a_uid_that_no_account_has() {
    let scratch = Scratch::new();
    let mut request = scratch.request(b"x");
    request.sudo_uid = Some("3999999999".to_owned());
    assert!(matches!(
        refusal(&scratch, &request),
        InstallError::UnknownAccount(3_999_999_999)
    ));
}

#[test]
fn install_refuses_a_state_directory_that_others_can_read_or_that_is_a_link() {
    let scratch = Scratch::new();
    std::fs::set_permissions(&scratch.state, std::fs::Permissions::from_mode(0o755)).unwrap();
    let request = scratch.request(b"x");
    assert!(matches!(
        refusal(&scratch, &request),
        InstallError::BadState(_)
    ));
    std::fs::set_permissions(&scratch.state, std::fs::Permissions::from_mode(0o700)).unwrap();
    let link = scratch.state.with_file_name("link");
    std::os::unix::fs::symlink(&scratch.state, &link).unwrap();
    let mut request = scratch.request(b"x");
    request.state = link;
    assert!(matches!(
        refusal(&scratch, &request),
        InstallError::BadState(_)
    ));
}

#[test]
fn install_refuses_a_daemons_directory_that_is_a_link_or_that_others_can_write() {
    let scratch = Scratch::new();
    let daemons = scratch.root.join("Library/LaunchDaemons");
    std::fs::set_permissions(&daemons, std::fs::Permissions::from_mode(0o777)).unwrap();
    let request = scratch.request(b"x");
    assert!(matches!(
        refusal(&scratch, &request),
        InstallError::UnsafePath(_)
    ));
    std::fs::remove_dir(&daemons).unwrap();
    let real = scratch.root.join("elsewhere");
    std::fs::create_dir(&real).unwrap();
    std::os::unix::fs::symlink(&real, &daemons).unwrap();
    assert!(matches!(
        refusal(&scratch, &request),
        InstallError::UnsafePath(_)
    ));
}

#[test]
fn install_refuses_a_link_in_place_of_the_installed_copy() {
    let scratch = Scratch::new();
    let copies = scratch.root.join("Library/Application Support/mxv/forward");
    std::fs::create_dir_all(&copies).unwrap();
    std::fs::set_permissions(
        copies.parent().unwrap(),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    std::fs::set_permissions(&copies, std::fs::Permissions::from_mode(0o755)).unwrap();
    std::os::unix::fs::symlink("/etc/hosts", copies.join("mxv-forward")).unwrap();
    let error = install(&scratch.layout, &scratch.request(b"x")).unwrap_err();
    assert!(matches!(error, InstallError::UnsafePath(_)), "{error}");
}

#[test]
fn install_refuses_an_address_that_another_program_holds_and_names_the_holder() {
    let mut scratch = Scratch::new();
    let held = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    scratch.layout.ports.http = held.local_addr().unwrap().port();
    let error = refusal(&scratch, &scratch.request(b"x"));
    let InstallError::Held { address, holder } = error else {
        panic!("{error}");
    };
    assert_eq!(
        address,
        SocketAddr::from((Ipv4Addr::LOCALHOST, scratch.layout.ports.http))
    );
    assert_eq!(holder, "\"OrbStack Helper\" of the account \"someone\"");
}

#[test]
fn install_refuses_a_holder_on_every_interface() {
    let mut scratch = Scratch::new();
    let held = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).unwrap();
    scratch.layout.ports.https = held.local_addr().unwrap().port();
    assert!(matches!(
        refusal(&scratch, &scratch.request(b"x")),
        InstallError::Held { .. }
    ));
}

#[test]
fn install_refuses_jobs_that_another_account_installed() {
    let scratch = Scratch::new();
    let plist = JOBS[1].plist_path(&scratch.root);
    std::fs::write(
        &plist,
        JOBS[1].plist(
            Path::new("/x"),
            &scratch.state,
            "someone-else",
            scratch.layout.ports,
        ),
    )
    .unwrap();
    let error = refusal(&scratch, &scratch.request(b"x"));
    assert!(
        matches!(&error, InstallError::OtherAccount(user) if user == "someone-else"),
        "{error}"
    );
}

#[test]
fn an_install_whose_addresses_do_not_answer_says_which() {
    let mut scratch = Scratch::new();
    scratch.layout.probe = |_| false;
    let error = install(&scratch.layout, &scratch.request(b"x")).unwrap_err();
    assert!(
        matches!(&error, InstallError::NotAnswering(silent) if silent.len() == 4),
        "{error}"
    );
}

#[test]
fn uninstall_clears_the_overrides_boots_out_the_jobs_and_deletes_every_file() {
    let scratch = Scratch::new();
    install(&scratch.layout, &scratch.request(b"x")).unwrap();
    scratch.forget_calls();
    uninstall(&scratch.layout, uid()).unwrap();
    let calls = scratch.calls();
    for job in &JOBS {
        assert!(
            calls.contains(&format!("enable system/{}", job.label)),
            "{calls:?}"
        );
        assert!(
            calls.contains(&format!("bootout system/{}", job.label)),
            "{calls:?}"
        );
        assert!(!job.plist_path(&scratch.root).exists());
    }
    assert!(
        !scratch
            .root
            .join("Library/Application Support/mxv")
            .exists()
    );
    assert!(scratch.root.join("Library/LaunchDaemons").exists());
    uninstall(&scratch.layout, uid()).unwrap();
    assert!(matches!(
        uninstall(&scratch.layout, uid() + 1),
        Err(InstallError::NotRoot)
    ));
}
