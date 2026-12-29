use std::path::Path;

use super::{JOBS, Ports, copy_path, digest_of, run};

#[test]
fn the_plist_pins_every_socket_inetd_user_and_program_field_and_sets_nothing_else() {
    let text = JOBS[3].plist(
        &copy_path(Path::new("/")),
        Path::new("/Users/someone/.local/state/mxv/proxy"),
        "someone",
        Ports::standard(),
    );
    assert_eq!(
        text,
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>Label</key>
	<string>dev.crumbkit.mxv.forward-https-v6</string>
	<key>ProgramArguments</key>
	<array>
		<string>/Library/Application Support/mxv/forward/mxv-forward</string>
		<string>relay</string>
		<string>--socket</string>
		<string>/Users/someone/.local/state/mxv/proxy/https.sock</string>
	</array>
	<key>UserName</key>
	<string>someone</string>
	<key>inetdCompatibility</key>
	<dict>
		<key>Wait</key>
		<true/>
	</dict>
	<key>Sockets</key>
	<dict>
		<key>Listener</key>
		<dict>
			<key>SockNodeName</key>
			<string>::1</string>
			<key>SockServiceName</key>
			<string>443</string>
			<key>SockType</key>
			<string>stream</string>
			<key>SockFamily</key>
			<string>IPv6</string>
		</dict>
	</dict>
</dict>
</plist>
"#
    );
    assert!(!text.contains("EnvironmentVariables"));
    assert!(!text.contains("StandardOutPath"));
    assert!(!text.contains("StandardErrorPath"));
}

#[test]
fn each_job_binds_its_own_loopback_address_and_port() {
    let addresses: Vec<String> = JOBS
        .iter()
        .map(|job| job.address(Ports::standard()).to_string())
        .collect();
    assert_eq!(
        addresses,
        ["127.0.0.1:80", "[::1]:80", "127.0.0.1:443", "[::1]:443"]
    );
}

#[test]
fn the_plist_escapes_the_characters_that_xml_reads() {
    let text = JOBS[0].plist(
        Path::new("/x"),
        Path::new("/Users/a&b/<state>"),
        "a\"b",
        Ports::standard(),
    );
    assert!(text.contains("<string>/Users/a&amp;b/&lt;state&gt;/http.sock</string>"));
    assert!(text.contains("<string>a&quot;b</string>"));
}

#[test]
fn the_digest_is_the_sha256_in_lowercase_hex() {
    assert_eq!(
        digest_of(b""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
}

/// Refuses each write, as a pipe whose reader is gone does.
struct Closed;

impl std::io::Write for Closed {
    fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
        Err(std::io::ErrorKind::BrokenPipe.into())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[test]
fn the_code_word_fails_when_its_answer_cannot_be_written() {
    let mut errors = Vec::<u8>::new();
    assert_eq!(run(&["code".into()], None, &mut Closed, &mut errors), 1);
    assert!(errors.starts_with(b"mxv-forward: "), "{errors:?}");
}
