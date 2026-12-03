//! The facts of each server that mxv runs from the host's PATH: its
//! programs, how each prints its version, the programs that must sit
//! beside it, its floor and how to install it.

/// A program that serves a [`HostServer`], and how mxv reads its version.
pub(super) struct Program {
    /// The program's file name.
    pub(super) name: &'static str,
    /// The arguments that make it print its version and exit.
    pub(super) version_args: &'static [&'static str],
    /// Returns the version word of what the program printed.
    pub(super) version_word: fn(&str) -> Option<&str>,
    /// What a refusal adds when the version command exits with an error.
    pub(super) on_error: &'static str,
}

/// The facts of one server.
pub(super) struct Facts {
    /// The server's name, as messages write it.
    pub(super) title: &'static str,
    /// The programs that serve it, in the order mxv tries them.
    pub(super) programs: &'static [Program],
    /// The programs that must sit in the directory of the program found.
    pub(super) companions: &'static [&'static str],
    /// The oldest version mxv drives, as messages write it.
    pub(super) floor: &'static str,
    /// The numbers of [`Facts::floor`].
    pub(super) floor_numbers: [u32; 3],
    /// How to install it.
    pub(super) install: &'static str,
}

/// The word after `(PostgreSQL)`, as in `postgres (PostgreSQL) 18.6`.
fn postgres_word(text: &str) -> Option<&str> {
    let mut words = text.split_whitespace();
    words.find(|word| *word == "(PostgreSQL)")?;
    words.next()
}

/// The program `name` of Redis or Valkey, whose version starts `v=`, as in
/// `Redis server v=7.2.4`, as Redis and each Valkey start the line apart.
const fn redis(name: &'static str) -> Program {
    Program {
        name,
        version_args: &["--version"],
        version_word: |text| {
            text.split_whitespace()
                .find_map(|word| word.strip_prefix("v="))
        },
        on_error: "",
    }
}

/// The word before `compiled`, without its `v`, as in `/usr/bin/mailpit
/// v1.27.6 compiled with go1.24.5`, whose path can hold spaces.
fn mailpit_word(text: &str) -> Option<&str> {
    let (before, _) = text.split_once(" compiled ")?;
    let word = before.split_whitespace().next_back()?;
    Some(word.strip_prefix('v').unwrap_or(word))
}

/// The facts of PostgreSQL.
pub(super) const POSTGRES: Facts = Facts {
    title: "PostgreSQL",
    programs: &[Program {
        name: "postgres",
        version_args: &["--version"],
        version_word: postgres_word,
        on_error: "",
    }],
    companions: &["initdb", "psql"],
    floor: "15",
    floor_numbers: [15, 0, 0],
    install: "install PostgreSQL 15 or later with `brew install postgresql@18` followed by `brew link --force postgresql@18`, because that formula is keg-only and puts nothing on PATH until it is linked, or with any tool that puts `postgres`, `initdb` and `psql` in one directory of PATH",
};

/// The facts of Redis and Valkey.
pub(super) const REDIS: Facts = Facts {
    title: "Redis or Valkey",
    programs: &[redis("redis-server"), redis("valkey-server")],
    companions: &[],
    floor: "7.2",
    floor_numbers: [7, 2, 0],
    install: "install Redis or Valkey 7.2 or later with `brew install redis` or `brew install valkey`, or with any tool that puts `redis-server` or `valkey-server` on PATH",
};

/// The facts of Mailpit.
pub(super) const MAILPIT: Facts = Facts {
    title: "Mailpit",
    programs: &[Program {
        name: "mailpit",
        version_args: &["version", "--no-release-check"],
        version_word: mailpit_word,
        on_error: ", so this Mailpit is older than 1.27.6, which added that flag",
    }],
    companions: &[],
    floor: "1.27.6",
    floor_numbers: [1, 27, 6],
    install: "install Mailpit 1.27.6 or later with `brew install mailpit`, or with any tool that puts `mailpit` on PATH",
};

/// The word after `rustack`, as in `rustack 0.12.2`.
fn rustack_word(text: &str) -> Option<&str> {
    let mut words = text.split_whitespace();
    words.find(|word| *word == "rustack")?;
    words.next()
}

/// The facts of Rustack, the local stand-in for S3, SQS, KMS and SES.
pub(super) const RUSTACK: Facts = Facts {
    title: "Rustack",
    programs: &[Program {
        name: "rustack",
        version_args: &["--version"],
        version_word: rustack_word,
        on_error: "",
    }],
    companions: &[],
    floor: "0.12.2",
    floor_numbers: [0, 12, 2],
    install: "install Rustack 0.12.2 or later with `cargo install rustack-cli`, or with mise as `cargo:rustack-cli`, or with any tool that puts `rustack` on PATH",
};
