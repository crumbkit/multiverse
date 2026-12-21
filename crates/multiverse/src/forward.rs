//! The forwarder, which gives the proxy's browser names no port on a Mac.
//!
//! macOS lets only root listen on a port below 1024 at a loopback address,
//! so mxv's Caddy listens on 8080 and 8443 there. `mxv proxy forward
//! install` runs the helper `mxv-forward install` as root once, which
//! installs four launchd jobs. Each job binds one of 127.0.0.1 and ::1 at
//! port 80 or 443 and, when a connection arrives, starts
//! `mxv-forward relay` as the person who installed it, with the listening
//! socket on standard input. The relay passes each connection to
//! `http.sock` or `https.sock` in the proxy's state directory, where Caddy
//! serves the routes.
//!
//! Root runs only launchd, `mxv-forward install` and `mxv-forward
//! uninstall`. The relay refuses to run as root.
//!
//! This module holds what the helper and mxv share: the jobs, their plist,
//! the paths of the installed files and the reading of launchd's state.
//! [`relay`] holds the relay and [`install`] the install and uninstall.

use std::fmt::Write as _;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};

use sha2::{Digest as _, Sha256};

use crate::store;

pub mod install;
mod launchd;
mod main;
pub mod relay;
#[cfg(test)]
mod tests;

pub use launchd::{Forwarder, Launchd, NoLaunchd, SystemLaunchd, forwarder};
pub use main::run;

/// The name of the helper program, which mxv ships beside itself.
pub const HELPER: &str = "mxv-forward";

/// The name of the socket in the proxy's state directory at which Caddy
/// serves plain HTTP for the forwarder.
pub const HTTP_SOCKET: &str = "http.sock";

/// The name of the socket in the proxy's state directory at which Caddy
/// serves HTTPS for the forwarder.
pub const HTTPS_SOCKET: &str = "https.sock";

/// The directory of the launchd jobs' plists, below the root.
pub const DAEMONS: &str = "Library/LaunchDaemons";

/// The directory of the installed copy of the helper, below the root.
pub const COPY_DIR: &str = "Library/Application Support/mxv/forward";

/// Which socket a job passes its connections to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Scheme {
    /// Port 80, passed to `http.sock`.
    Http,
    /// Port 443, passed to `https.sock`.
    Https,
}

/// Which loopback address a job binds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Family {
    /// 127.0.0.1.
    V4,
    /// ::1.
    V6,
}

/// One of the four launchd jobs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Job {
    /// The job's launchd label.
    pub label: &'static str,
    /// The socket that the job's relay passes connections to.
    pub scheme: Scheme,
    /// The address that the job binds.
    pub family: Family,
}

/// The four jobs, one for each address and port.
pub const JOBS: [Job; 4] = [
    Job {
        label: "dev.crumbkit.mxv.forward-http-v4",
        scheme: Scheme::Http,
        family: Family::V4,
    },
    Job {
        label: "dev.crumbkit.mxv.forward-http-v6",
        scheme: Scheme::Http,
        family: Family::V6,
    },
    Job {
        label: "dev.crumbkit.mxv.forward-https-v4",
        scheme: Scheme::Https,
        family: Family::V4,
    },
    Job {
        label: "dev.crumbkit.mxv.forward-https-v6",
        scheme: Scheme::Https,
        family: Family::V6,
    },
];

/// The ports that the jobs bind: 80 and 443 on a machine, and free ports
/// in a test.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ports {
    /// The port of the plain HTTP jobs.
    pub http: u16,
    /// The port of the HTTPS jobs.
    pub https: u16,
}

impl Ports {
    /// Returns 80 and 443.
    #[must_use]
    pub const fn standard() -> Self {
        Self {
            http: 80,
            https: 443,
        }
    }
}

impl Job {
    /// Returns the address that the job binds with `ports`.
    #[must_use]
    pub const fn address(&self, ports: Ports) -> SocketAddr {
        let ip = match self.family {
            Family::V4 => IpAddr::V4(Ipv4Addr::LOCALHOST),
            Family::V6 => IpAddr::V6(Ipv6Addr::LOCALHOST),
        };
        let port = match self.scheme {
            Scheme::Http => ports.http,
            Scheme::Https => ports.https,
        };
        SocketAddr::new(ip, port)
    }

    /// Returns the socket in `dir` that the job's relay passes connections
    /// to.
    #[must_use]
    pub fn socket(&self, dir: &Path) -> PathBuf {
        dir.join(match self.scheme {
            Scheme::Http => HTTP_SOCKET,
            Scheme::Https => HTTPS_SOCKET,
        })
    }

    /// Returns the path of the job's plist below `root`.
    #[must_use]
    pub fn plist_path(&self, root: &Path) -> PathBuf {
        root.join(DAEMONS).join(format!("{}.plist", self.label))
    }

    /// Returns the job's plist: launchd binds the job's address with
    /// `ports`, and on each connection runs `program relay --socket
    /// <socket>` as `user`, with the listening socket on standard input.
    /// The plist sets no environment and no output file.
    #[must_use]
    pub fn plist(&self, program: &Path, dir: &Path, user: &str, ports: Ports) -> String {
        let address = self.address(ports);
        let (node, family) = match self.family {
            Family::V4 => ("127.0.0.1", "IPv4"),
            Family::V6 => ("::1", "IPv6"),
        };
        let mut text = String::from(concat!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n",
            "<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n",
            "<plist version=\"1.0\">\n",
            "<dict>\n",
        ));
        let _ = write!(
            text,
            concat!(
                "\t<key>Label</key>\n\t<string>{label}</string>\n",
                "\t<key>ProgramArguments</key>\n\t<array>\n",
                "\t\t<string>{program}</string>\n",
                "\t\t<string>relay</string>\n",
                "\t\t<string>--socket</string>\n",
                "\t\t<string>{socket}</string>\n",
                "\t</array>\n",
                "\t<key>UserName</key>\n\t<string>{user}</string>\n",
                "\t<key>inetdCompatibility</key>\n\t<dict>\n\t\t<key>Wait</key>\n\t\t<true/>\n\t</dict>\n",
                "\t<key>Sockets</key>\n\t<dict>\n\t\t<key>Listener</key>\n\t\t<dict>\n",
                "\t\t\t<key>SockNodeName</key>\n\t\t\t<string>{node}</string>\n",
                "\t\t\t<key>SockServiceName</key>\n\t\t\t<string>{port}</string>\n",
                "\t\t\t<key>SockType</key>\n\t\t\t<string>stream</string>\n",
                "\t\t\t<key>SockFamily</key>\n\t\t\t<string>{family}</string>\n",
                "\t\t</dict>\n\t</dict>\n",
            ),
            label = self.label,
            program = escape(&program.display().to_string()),
            socket = escape(&self.socket(dir).display().to_string()),
            user = escape(user),
            node = node,
            port = address.port(),
            family = family,
        );
        text.push_str("</dict>\n</plist>\n");
        text
    }
}

/// Returns the path of the installed copy of the helper below `root`.
#[must_use]
pub fn copy_path(root: &Path) -> PathBuf {
    root.join(COPY_DIR).join(HELPER)
}

/// Returns `text` with the characters that XML gives a meaning replaced by
/// their entities.
fn escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => escaped.push_str("&amp;"),
            '<' => escaped.push_str("&lt;"),
            '>' => escaped.push_str("&gt;"),
            '"' => escaped.push_str("&quot;"),
            '\'' => escaped.push_str("&apos;"),
            other => escaped.push(other),
        }
    }
    escaped
}

/// Returns the SHA-256 of `bytes` as 64 lowercase hex digits.
#[must_use]
pub fn digest_of(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        let _ = write!(text, "{byte:02x}");
    }
    text
}

/// Returns the SHA-256 of the file at `path`, or `None` when it cannot be
/// read.
#[must_use]
pub fn digest_file(path: &Path) -> Option<String> {
    store::read(path).ok().map(|bytes| digest_of(&bytes))
}
