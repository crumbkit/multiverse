//! The data of a workspace's native services, in the directory
//! `$XDG_DATA_HOME/mxv/services/<workspace id>/`, which only its owner can
//! read:
//!
//! - `secret`, mode 0600, holds 32 random bytes as 64 hex digits. Each
//!   PostgreSQL role's password is the hex HMAC-SHA256 of these bytes and
//!   the role's name, so a password stays the same from one `up` to the
//!   next and no password is written anywhere.
//! - `postgres/` holds the cluster of every postgres service, which
//!   `mxv-postgres` makes with `initdb` in `postgres.init/` and renames to
//!   `postgres/` once `initdb` exits with 0.
//! - `redis/` is the working directory of `mxv-redis`, mode 0500, so Redis
//!   can write no file there: a client's `SAVE` or `BGSAVE` fails, no
//!   snapshot lands in the checkout, and none is loaded when Redis starts
//!   again, which therefore starts empty.
//! - `aws/` is the folder in which `mxv-aws` starts Floci, mode 0700, with
//!   Floci's `state/` and `tmp/`. `up` makes it only when a `floci-aws` is
//!   on PATH. Floci keeps its resources in memory and not in this folder.
//!
//! The directory survives `mxv down`, archive and restore, because it is
//! keyed by the workspace's stable id. `mxv remove` and the deletion of an
//! archive delete it with [`ServiceData::delete`] once every unit has
//! stopped, and `mxv repair --orphans` deletes one whose id no record
//! holds.

use std::fmt;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};

use hmac::{Hmac, KeyInit as _, Mac as _};
use secrecy::ExposeSecret;
use sha2::Sha256;

use crate::error::Error;
use crate::redacted::Redacted;
use crate::store;

#[cfg(test)]
mod tests;

/// The file that holds the secret.
pub(crate) const SECRET_FILE: &str = "secret";

/// The directory of the cluster.
const POSTGRES_DIR: &str = "postgres";

/// The working directory of `mxv-redis`.
const REDIS_DIR: &str = "redis";

/// The directory of the service data that holds Floci's state directory
/// and temporary directory in `mxv-aws`.
const AWS_DIR: &str = "aws";

/// The temporary directory of Floci, inside [`AWS_DIR`].
pub(crate) const AWS_TMP_DIR: &str = "tmp";

/// The directory, inside [`AWS_DIR`], where Floci writes every file of
/// its state, which `FLOCI_STORAGE_PERSISTENT_PATH` names.
pub(crate) const AWS_STATE_DIR: &str = "state";

/// The directory that `initdb` writes before it is renamed to
/// [`POSTGRES_DIR`].
pub(crate) const POSTGRES_INIT_DIR: &str = "postgres.init";

/// The data directory of the MySQL server.
pub(crate) const MYSQL_DIR: &str = "mysql";

/// The directory that `mysqld --initialize-insecure` writes before it is
/// renamed to [`MYSQL_DIR`].
pub(crate) const MYSQL_INIT_DIR: &str = "mysql.init";

/// The directory, mode 0700, of the MySQL server's socket and pid file and
/// of the files that give `mysqld` and `mysql` the admin's password.
pub(crate) const MYSQL_RUN_DIR: &str = "mysql.run";

/// The number of random bytes of a secret.
const SECRET_BYTES: usize = 32;

/// The label whose HMAC is a secret's fingerprint. A role's name is a
/// process's or starts with `mxv-`, and neither holds a colon, so the
/// fingerprint equals no role's password.
const FINGERPRINT_LABEL: &str = "mxv:fingerprint";

/// The device that serves the operating system's random bytes.
const RANDOM_DEVICE: &str = "/dev/urandom";

/// The directory of one workspace's service data.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServiceData {
    /// The directory, `<services>/<workspace id>`.
    dir: PathBuf,
}

impl ServiceData {
    /// Returns the service data in `dir`, such as
    /// `$XDG_DATA_HOME/mxv/services/<workspace id>`.
    #[must_use]
    pub const fn at(dir: PathBuf) -> Self {
        Self { dir }
    }

    /// Returns the directory.
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Returns the directory of the cluster.
    #[must_use]
    pub fn postgres(&self) -> PathBuf {
        self.dir.join(POSTGRES_DIR)
    }

    /// Returns the data directory of the MySQL server.
    #[must_use]
    pub fn mysql(&self) -> PathBuf {
        self.dir.join(MYSQL_DIR)
    }

    /// Returns the directory that `mysqld` initialises the data in.
    #[must_use]
    pub fn mysql_init(&self) -> PathBuf {
        self.dir.join(MYSQL_INIT_DIR)
    }

    /// Returns the directory of the MySQL server's socket, pid file and
    /// password files.
    #[must_use]
    pub fn mysql_run(&self) -> PathBuf {
        self.dir.join(MYSQL_RUN_DIR)
    }

    /// Reports whether the service data holds MySQL data, a `mysql/`
    /// directory.
    #[must_use]
    pub fn holds_mysql(&self) -> bool {
        std::fs::symlink_metadata(self.mysql()).is_ok()
    }

    /// Reports whether the service data holds a PostgreSQL cluster, a
    /// `postgres/` directory.
    #[must_use]
    pub fn holds_postgres(&self) -> bool {
        std::fs::symlink_metadata(self.postgres()).is_ok()
    }

    /// Returns the servers whose databases a question names: `PostgreSQL`,
    /// `MySQL`, or `PostgreSQL and MySQL`, or `None` when the service data
    /// holds the data of neither, such as that of Redis or Floci alone.
    #[must_use]
    pub fn database_servers(&self) -> Option<&'static str> {
        Self::servers_named(self.holds_postgres(), self.holds_mysql())
    }

    /// Returns the servers that [`ServiceData::database_servers`] names for
    /// service data that holds a PostgreSQL cluster when `postgres` is set
    /// and MySQL data when `mysql` is set.
    #[must_use]
    pub const fn servers_named(postgres: bool, mysql: bool) -> Option<&'static str> {
        match (postgres, mysql) {
            (false, false) => None,
            (true, false) => Some("PostgreSQL"),
            (false, true) => Some("MySQL"),
            (true, true) => Some("PostgreSQL and MySQL"),
        }
    }

    /// Returns the working directory of `mxv-redis`.
    #[must_use]
    pub fn redis(&self) -> PathBuf {
        self.dir.join(REDIS_DIR)
    }

    /// Creates the working directory of `mxv-redis` with the mode 0500,
    /// which its owner may read and enter and nobody may write, inside the
    /// service data's directory, which gets the mode 0700.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Unwritable`] when a directory cannot be created or
    /// its mode cannot be set.
    pub fn ensure_redis(&self) -> Result<PathBuf, Error> {
        use std::os::unix::fs::PermissionsExt as _;
        store::private_dir(&self.dir)?;
        let dir = self.redis();
        store::private_dir(&dir)?;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).map_err(
            |source| Error::Unwritable {
                path: dir.clone(),
                source,
            },
        )?;
        Ok(dir)
    }

    /// Returns the directory of Floci in `mxv-aws`, which holds its state
    /// directory and its temporary directory.
    #[must_use]
    pub fn aws(&self) -> PathBuf {
        self.dir.join(AWS_DIR)
    }

    /// Creates the directory of Floci in `mxv-aws`, with its state
    /// directory `state` and its temporary directory `tmp` inside, each
    /// with the mode 0700, inside the service data's directory, which gets
    /// the mode 0700.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Unwritable`] when a directory cannot be created or
    /// its mode cannot be set, or when a symbolic link stands in the place of
    /// one of the three, so that no other folder's mode changes.
    pub fn ensure_aws(&self) -> Result<PathBuf, Error> {
        store::private_dir(&self.dir)?;
        let dir = self.aws();
        for made in [dir.clone(), dir.join(AWS_TMP_DIR), dir.join(AWS_STATE_DIR)] {
            if made.is_symlink() {
                return Err(Error::Unwritable {
                    path: made,
                    source: std::io::Error::other("a symbolic link stands in its place"),
                });
            }
            store::private_dir(&made)?;
        }
        Ok(dir)
    }

    /// Deletes the directory and everything in it by file descriptor, and
    /// reports whether it was there. The working directory of `mxv-redis`
    /// has the mode 0500, so nobody wrote a file into it, and an empty
    /// directory is deleted through its parent, whose owner may write it.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Unwritable`] when an entry cannot be deleted; the
    /// entries deleted before it stay deleted.
    pub(crate) fn delete(&self) -> Result<bool, Error> {
        if std::fs::symlink_metadata(&self.dir).is_err() {
            return Ok(false);
        }
        crate::workspaces::delete_directory(&self.dir)?;
        if let Some(parent) = self.dir.parent() {
            store::sync_dir(parent);
        }
        Ok(true)
    }

    /// Returns the directory that `initdb` writes the cluster to.
    #[must_use]
    pub fn postgres_init(&self) -> PathBuf {
        self.dir.join(POSTGRES_INIT_DIR)
    }

    /// Returns the secret, or `None` when there is none yet or the file
    /// holds no secret.
    ///
    /// # Errors
    ///
    /// Returns [`Error::StateUnreadable`] when the file exists and cannot be
    /// read.
    pub fn secret(&self) -> Result<Option<ServiceSecret>, Error> {
        let path = self.dir.join(SECRET_FILE);
        match store::read_to_string(&path) {
            Ok(text) => Ok(ServiceSecret::from_hex(text.trim())),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(source) => Err(Error::StateUnreadable { path, source }),
        }
    }

    /// Returns the secret, after writing a new one when there is none or
    /// the file holds no secret. The directory gets the mode 0700 and the
    /// file the mode 0600.
    ///
    /// # Errors
    ///
    /// Returns [`Error::StateUnreadable`] when the file or the random device
    /// cannot be read, and [`Error::Unwritable`] when the directory or the
    /// file cannot be written.
    pub fn ensure_secret(&self) -> Result<ServiceSecret, Error> {
        if let Some(secret) = self.secret()? {
            return Ok(secret);
        }
        let mut bytes = [0_u8; SECRET_BYTES];
        store::open(RANDOM_DEVICE)
            .and_then(|mut device| device.read_exact(&mut bytes))
            .map_err(|source| Error::StateUnreadable {
                path: PathBuf::from(RANDOM_DEVICE),
                source,
            })?;
        let secret = ServiceSecret(bytes);
        store::private_dir(&self.dir)?;
        let path = self.dir.join(SECRET_FILE);
        store::write_file_with(&path, 0o600, |file| {
            file.write_all(format!("{}\n", secret.hex().expose_secret()).as_bytes())
                .map_err(|source| Error::Unwritable {
                    path: path.clone(),
                    source,
                })
        })?;
        Ok(secret)
    }
}

/// The 32 random bytes that a workspace's passwords derive from. Its
/// `Debug` prints none of them.
#[derive(Clone, PartialEq, Eq)]
pub struct ServiceSecret([u8; SECRET_BYTES]);

impl ServiceSecret {
    /// Returns the secret whose bytes are `bytes`, for a test.
    #[cfg(test)]
    pub(crate) const fn from_bytes(bytes: [u8; SECRET_BYTES]) -> Self {
        Self(bytes)
    }

    /// Returns the secret that `text`, 64 hex digits, spells, or `None`.
    #[must_use]
    pub fn from_hex(text: &str) -> Option<Self> {
        if text.len() != SECRET_BYTES * 2 {
            return None;
        }
        let mut bytes = [0_u8; SECRET_BYTES];
        for (byte, pair) in bytes.iter_mut().zip(text.as_bytes().chunks(2)) {
            *byte = u8::from_str_radix(std::str::from_utf8(pair).ok()?, 16).ok()?;
        }
        Some(Self(bytes))
    }

    /// Returns the secret as 64 lowercase hex digits.
    pub(crate) fn hex(&self) -> Redacted {
        Redacted::new(store::hex_digest(&self.0))
    }

    /// Returns the password of the role `role`: the hex HMAC-SHA256 of the
    /// secret and the role's name.
    #[must_use]
    pub fn password(&self, role: &str) -> Redacted {
        // HMAC takes a key of any length, so a 32-byte key always works.
        let Ok(mut mac) = Hmac::<Sha256>::new_from_slice(&self.0) else {
            return Redacted::new(String::new());
        };
        mac.update(role.as_bytes());
        Redacted::new(store::hex_digest(&mac.finalize().into_bytes()))
    }
}

impl ServiceSecret {
    /// Returns the secret's fingerprint: the hex HMAC-SHA256 of the secret
    /// and a label that no role has, which reveals nothing of the secret or
    /// of a password. A plan puts it in the inputs of each process whose
    /// password derives from the secret, so a new secret restarts them.
    #[must_use]
    pub(crate) fn fingerprint(&self) -> String {
        self.password(FINGERPRINT_LABEL).expose_secret().to_owned()
    }
}

impl fmt::Debug for ServiceSecret {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ServiceSecret(<redacted>)")
    }
}
