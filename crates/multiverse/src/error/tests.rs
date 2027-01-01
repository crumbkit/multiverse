use crate::error::Error;

#[test]
fn an_ssh_refusal_prints_the_host_and_the_line_ssh_gave() {
    let error = Error::SshRefused {
        remote: Box::new(crate::RepoUrl::parse("ssh://git@example.invalid/acme/app.git").unwrap()),
        login: "git@example.invalid".to_owned(),
        port: None,
        refusal: crate::error::SshRefusal::HostKeyUnverified,
        message: "Host key verification failed.".to_owned(),
    };
    assert_eq!(
        error.to_string(),
        "ssh refused to fetch \"ssh://git@example.invalid/acme/app.git\", because \"example.invalid\" has a key that the known hosts file does not hold: Host key verification failed."
    );
}

#[test]
fn a_wrong_lock_names_both_workspaces_and_says_mxv_did_nothing() {
    let error = Error::WrongLock {
        locked: "other".parse().unwrap(),
        acted_on: "triage".parse().unwrap(),
    };
    assert_eq!(
        error.to_string(),
        "the lock held is the lock of the workspace other, not of triage, so mxv did nothing to triage"
    );
}
