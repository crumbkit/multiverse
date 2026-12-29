use super::stale_line;

#[test]
fn only_a_relay_that_is_out_of_date_gives_the_warning_which_names_the_install() {
    let mut synced = multiverse::Synced::default();
    assert_eq!(stale_line(&synced), None);
    synced.forwarder_stale = true;
    assert_eq!(
        stale_line(&synced).as_deref(),
        Some(
            "warning: the installed mxv-forward did not report the relay code of this mxv; to replace it, let a person at a terminal run `mxv proxy forward install`, because the command asks that person for the password of sudo and installs mxv-forward as root, which passes ports 80 and 443 of this machine to mxv's proxy."
        )
    );
}
