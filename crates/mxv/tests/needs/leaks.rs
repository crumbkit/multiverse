//! Sentinel tests of the manifest's messages: each case writes an invented
//! secret where a name or a value of `mxv.toml` belongs, and checks that
//! `mxv needs`, `mxv up`, `mxv status` and `mxv show` print none of it in
//! text or JSON mode, while they still report the check that refused or
//! warned about it.

use super::{Setup, single, streams, write_text};

/// One manifest that mxv refuses, or warns about, at a check whose message
/// could quote a name or a value of the file.
struct Case {
    /// What the case pins.
    label: &'static str,
    /// The checkout's `mxv.toml`.
    manifest: String,
    /// Text that the output of `mxv needs` holds when the case reaches the
    /// check it pins.
    reached: &'static str,
    /// The invented secret, which no output may hold.
    sentinel: &'static str,
}

impl Case {
    fn new(
        label: &'static str,
        manifest: &str,
        reached: &'static str,
        sentinel: &'static str,
    ) -> Self {
        Self {
            label,
            manifest: manifest.to_owned(),
            reached,
            sentinel,
        }
    }
}

/// A container that the manifest of a case can extend.
const DB: &str =
    "ports = [\"pg\"]\n[containers.db]\nimage = \"postgres:16.4\"\nports = { 5432 = \"pg\" }\n";

/// Returns what `mxv` printed on standard output and standard error for
/// `args`, in text mode and in JSON mode, joined.
fn said(setup: &Setup, args: &[&str]) -> String {
    let mut all = String::new();
    for json in [false, true] {
        let mut command = setup.command(args);
        if json {
            command = command.arg("--json");
        }
        let output = command.output().unwrap();
        all.push_str(&String::from_utf8_lossy(&output.stdout));
        all.push_str(&String::from_utf8_lossy(&output.stderr));
    }
    all
}

/// Runs each of `cases` in one workspace and returns a line for each case
/// that printed its sentinel or did not reach its check. `workspace`, when
/// given, is the workspace manifest that every case runs under.
fn problems(cases: &[Case], workspace: Option<&str>) -> Vec<String> {
    let setup = Setup::new();
    setup.repository("shelf", &[("mxv.toml", &single(""))]);
    let dir = setup.workspace(&["shelf"]);
    setup.origin("shelf", "https://github.com/acme/shelf");
    if let Some(text) = workspace {
        write_text(&dir.join("mxv.toml"), text);
    }
    let checkout = dir.join("shelf");
    assert!(
        checkout.join("mxv.toml").is_file(),
        "{}",
        checkout.display()
    );
    let mut problems = Vec::new();
    for case in cases {
        for path in [
            setup.root().join("shelf/mxv.toml"),
            checkout.join("mxv.toml"),
        ] {
            write_text(&path, &case.manifest);
        }
        let (_, _, needs) = streams(&setup, &["needs", "--repo", "shelf"]);
        let needs: String = needs.into_iter().map(|(_, text)| text).collect();
        if !needs.contains(case.reached) {
            problems.push(format!(
                "{}: mxv needs did not reach the check, which prints {:?}: {needs}",
                case.label, case.reached
            ));
        }
        let outputs = [
            ("mxv needs", needs),
            (
                "mxv up",
                said(&setup, &["up", "-w", "triage", "--no-input"]),
            ),
            ("mxv status", said(&setup, &["status", "-w", "triage"])),
            ("mxv show", said(&setup, &["show", "triage"])),
        ];
        for (command, text) in outputs {
            if text.contains(case.sentinel) {
                problems.push(format!(
                    "{}: {command} printed {}: {text}",
                    case.label, case.sentinel
                ));
            }
        }
        let _ = said(&setup, &["down", "-w", "triage"]);
    }
    problems
}

/// Asserts that no case of `cases` printed its sentinel, and that each
/// reached its check.
fn assert_quiet(cases: &[Case], workspace: Option<&str>) {
    let problems = problems(cases, workspace);
    assert!(problems.is_empty(), "{}", problems.join("\n\n"));
}

#[test]
fn no_name_of_a_unit_task_secret_port_route_volume_or_key_that_is_not_plain_reaches_needs_up_status_or_show()
 {
    assert_quiet(
        &[
            Case::new(
                "process name",
                "[processes.\"op://Vault/Item/FAKESECRET50\"]\nargv = [\"sh\"]\n",
                "is not a process name",
                "FAKESECRET50",
            ),
            Case::new(
                "process name with a password",
                "[processes.\"https://u:FAKEPASS51@h.example.com\"]\nargv = [\"sh\"]\n",
                "is not a process name",
                "FAKEPASS51",
            ),
            Case::new(
                "container name",
                "[containers.\"op://V/I/FAKESECRET52\"]\nimage = \"postgres:16.4\"\n",
                "is not a container name",
                "FAKESECRET52",
            ),
            Case::new(
                "task name",
                &single("[tasks.\"op://V/FAKESECRET70\"]\nargv = [\"sh\"]\n"),
                "is not a task name",
                "FAKESECRET70",
            ),
            Case::new(
                "secret name",
                &single(
                    "[secrets.\"op://Vault/FAKESECRET34\"]\ncheck = [\"true\"]\nsign_in = \"true\"\n",
                ),
                "is not a secret name",
                "FAKESECRET34",
            ),
            Case::new(
                "secret name without slashes",
                &single("[secrets.\"op:FAKESECRET59\"]\ncheck = [\"true\"]\nsign_in = \"true\"\n"),
                "is not a secret name",
                "FAKESECRET59",
            ),
            Case::new(
                "port name",
                &format!("ports = [\"op://V/I/FAKESECRET56\"]\n{}", single("")),
                "is not a port name",
                "FAKESECRET56",
            ),
            Case::new(
                "port declared twice",
                &format!(
                    "ports = [\"ghp_FAKESECRET58\", \"ghp_FAKESECRET58\"]\n{}",
                    single("")
                ),
                "is declared twice",
                "FAKESECRET58",
            ),
            Case::new(
                "route that names no port",
                &format!("routes = [\"op://FAKESECRET57\"]\n{}", single("")),
                "is not a name in `ports`",
                "FAKESECRET57",
            ),
            Case::new(
                "route declared twice",
                &format!(
                    "ports = [\"GHP_FAKEROUTE71abc\"]\nroutes = [\"GHP_FAKEROUTE71abc\", \"GHP_FAKEROUTE71abc\"]\n{}",
                    single("")
                ),
                "is declared twice",
                "FAKEROUTE71",
            ),
            Case::new(
                "volume name",
                &format!("{DB}volumes = {{ \"op://V/FAKESECRET61\" = \"/data\" }}\n"),
                "is not a volume name",
                "FAKESECRET61",
            ),
            Case::new(
                "container port key",
                "ports = [\"pg\"]\n[containers.db]\nimage = \"postgres:16.4\"\nports = { \"op://V/FAKESECRET62\" = \"pg\" }\n",
                "is not a container port",
                "FAKESECRET62",
            ),
            Case::new(
                "env key",
                &single("[processes.web.env]\n\"op://V/FAKESECRET111\" = \"x\"\n"),
                "is not an environment variable name",
                "FAKESECRET111",
            ),
            Case::new(
                "deployed consumer key",
                &single(
                    "[deployed.auth]\nurl = \"https://auth.acme.example\"\n[deployed.auth.consumers.\"op://V/FAKESECRET65\"]\nAUTH_URL = { url = \"https://auth.acme.example\" }\n",
                ),
                "is not `<checkout>/<unit>`",
                "FAKESECRET65",
            ),
            Case::new(
                "deployed variable name",
                &single(
                    "[deployed.auth]\nurl = \"https://auth.acme.example\"\n[deployed.auth.consumers.web]\n\"op://V/FAKESECRET66\" = { url = \"https://auth.acme.example\" }\n",
                ),
                "is not a variable name",
                "FAKESECRET66",
            ),
        ],
        None,
    );
}

#[test]
fn no_value_that_fails_its_check_reaches_needs_up_status_or_show() {
    let process =
        |keys: &str| format!("ports = [\"http\"]\n[processes.web]\nargv = [\"sh\"]\n{keys}");
    assert_quiet(
        &[
            Case::new(
                "image that is not a reference",
                "[containers.db]\nimage = \"op://Vault/Item/FAKEIMG3\"\n",
                "image",
                "FAKEIMG3",
            ),
            Case::new(
                "image with a password",
                "[containers.db]\nimage = \"user:FAKEPASS53@registry.example.com/img:latest\"\n",
                "image",
                "FAKEPASS53",
            ),
            Case::new(
                "unpinned image",
                "[containers.db]\nimage = \"ghcr.io/acme/FAKEIMAGE77:latest\"\n",
                "is not pinned",
                "FAKEIMAGE77",
            ),
            Case::new(
                "depends_on",
                &process("depends_on = [\"op://V/FAKESECRET107\"]\n"),
                "which the manifest does not declare",
                "FAKESECRET107",
            ),
            Case::new(
                "listen",
                &process("listen = \"op://V/FAKESECRET105\"\n"),
                "which `ports` does not declare",
                "FAKESECRET105",
            ),
            Case::new(
                "port reference of a process's ports",
                &process("ports = { PORT = \"op://V/FAKESECRET106\" }\n"),
                "which `ports` does not declare",
                "FAKESECRET106",
            ),
            Case::new(
                "port placeholder of an env value",
                &process("env = { URL = \"http://localhost:{port.FAKE_SECRET78x}\" }\n"),
                "which `ports` does not declare",
                "FAKE_SECRET78x",
            ),
            Case::new(
                "readiness port",
                &process("ready = { port = \"op://V/FAKESECRET79\" }\n"),
                "names the port",
                "FAKESECRET79",
            ),
            Case::new(
                "cwd",
                &process("cwd = \"/op:/FAKECWD9\"\n"),
                "is not a relative path inside the repository",
                "FAKECWD9",
            ),
            Case::new(
                "task dir",
                &single("[tasks.check]\nargv = [\"sh\"]\ndir = \"/op:/FAKEDIR74\"\n"),
                "is not a relative path inside the repository",
                "FAKEDIR74",
            ),
            Case::new(
                "volume mount",
                &format!("{DB}volumes = {{ data = \"https://u:FAKEPASS60@x\" }}\n"),
                "mounts at",
                "FAKEPASS60",
            ),
            Case::new(
                "container owner",
                &format!("{DB}volumes = {{ data = \"/data\" }}\nowner = \"op:FAKEOWNER75\"\n"),
                "is not `keep`",
                "FAKEOWNER75",
            ),
            Case::new(
                "permissions write path",
                &process("permissions = { write = [\"/u:FAKEPASS80@h/x\"] }\n"),
                "write path",
                "FAKEPASS80",
            ),
            Case::new(
                "disposable glob",
                &format!("disposable = [\"/op:/FAKEGLOB81/**\"]\n{}", single("")),
                "disposable glob",
                "FAKEGLOB81",
            ),
            Case::new(
                "clone_on_new glob",
                &format!("clone_on_new = [\"/op:/FAKEGLOB82/**\"]\n{}", single("")),
                "clone_on_new glob",
                "FAKEGLOB82",
            ),
        ],
        None,
    );
}

#[test]
fn no_starmap_path_that_is_not_plain_reaches_the_message_the_hint_or_the_file_field() {
    assert_quiet(
        &[
            Case::new(
                "missing starmap file named by a secret reference",
                &single("").replace(
                    "[processes.web]\n",
                    "[processes.web]\nstarmap = \"op://Vault/FAKESTAR6\"\n",
                ),
                "starmap file",
                "FAKESTAR6",
            ),
            Case::new(
                "starmap path with a password",
                &single("").replace(
                    "[processes.web]\n",
                    "[processes.web]\nstarmap = \"https:/u:FAKEPASS100@h/starmap.toml\"\n",
                ),
                "starmap file",
                "FAKEPASS100",
            ),
            Case::new(
                "starmap path that leaves the checkout",
                &single("").replace(
                    "[processes.web]\n",
                    "[processes.web]\nstarmap = \"/op:/FAKESECRET99/starmap.toml\"\n",
                ),
                "starmap file",
                "FAKESECRET99",
            ),
        ],
        None,
    );
}

#[test]
fn a_unit_name_that_phase_cannot_run_is_not_quoted_when_it_is_token_shaped() {
    assert_quiet(
        &[Case::new(
            "unit name with upper case",
            "[processes.GHP_FAKEUNITNAMETOKEN0123456789abcdef]\nargv = [\"sh\"]\n",
            "mxv::manifest::unit_name",
            "FAKEUNITNAMETOKEN",
        )],
        None,
    );
}

#[test]
fn no_deployed_folder_of_a_checkout_s_manifest_that_is_not_a_plain_name_reaches_a_warning_or_a_refusal()
 {
    assert_quiet(
        &[
            Case::new(
                "dropped table",
                &single("[deployed.\"u:FAKEPASS63@host\"]\nurl = \"https://example.com\"\n"),
                "deployed",
                "FAKEPASS63",
            ),
            Case::new(
                "dropped table with a token-shaped folder",
                &single("[deployed.GHP_FAKEFOLDER72abc]\nurl = \"https://example.com\"\n"),
                "deployed",
                "FAKEFOLDER72",
            ),
            Case::new(
                "url refusal",
                &single("[deployed.\"u:FAKEPASS160@host\"]\nurl = \"ftp://x\"\n"),
                "deployed",
                "FAKEPASS160",
            ),
            Case::new(
                "repo refusal",
                &single("[deployed.\"op:FAKESECRET161\"]\nrepo = \"not a repo\"\n"),
                "deployed",
                "FAKESECRET161",
            ),
            Case::new(
                "consumer url refusal",
                &single(
                    "[deployed.\"op:FAKESECRET162\".consumers.web]\nAUTH_URL = { url = \"ftp://x\" }\n",
                ),
                "deployed",
                "FAKESECRET162",
            ),
            Case::new(
                "url refusal of a token-shaped folder",
                &single("[deployed.GHP_FAKEFOLDER163abc]\nurl = \"ftp://x\"\n"),
                "deployed",
                "FAKEFOLDER163",
            ),
        ],
        None,
    );
}

#[test]
fn a_workspace_deployed_folder_that_is_not_a_folder_name_is_refused_and_status_prints_none_of_it() {
    assert_quiet(
        &[Case::new(
            "workspace deployed folder",
            &single(""),
            "\"needs\"",
            "FAKEPASS122",
        )],
        Some("[deployed.\"FAKEPASS122@disp\"]\nurl = \"https://example.com\"\n"),
    );
}

#[test]
fn no_token_shaped_key_reaches_a_key_path_an_unknown_key_or_a_needs_warning() {
    assert_quiet(
        &[
            Case::new(
                "mixed-case env key in a key path",
                &single("[processes.web.env]\nghp_FAKESECRETabcdefABCDEF0123456789abcd = 5\n"),
                "toml::invalid_type",
                "FAKESECRETabcdef",
            ),
            Case::new(
                "mixed-case env table in a key path",
                &single("[processes.web.env.ghp_FAKESECRETtbl]\nx = 1\n"),
                "toml::invalid_type",
                "FAKESECRETtbl",
            ),
            Case::new(
                "quoted key with a '/' in a key path",
                &single("[processes.web.env]\n\"fake.secret/path73\" = 5\n"),
                "toml::invalid_type",
                "path73",
            ),
            Case::new(
                "long lowercase unknown key",
                &format!(
                    "fakesecret0123456789abcdef0123456789abcdef = 1\n{}",
                    single("")
                ),
                "unknown key",
                "fakesecret0123456789",
            ),
            Case::new(
                "long lowercase key of a need",
                &single(
                    "[needs.d]\nrepo = \"github.com/acme/d\"\nfrom = \"http\"\nfakesecret0123456789abcdef0123456789abcdef = \"x\"\n",
                ),
                "mxv::needs::invalid",
                "fakesecret0123456789",
            ),
        ],
        None,
    );
}

#[test]
fn no_service_name_kind_resource_or_needed_service_that_is_not_plain_reaches_needs_up_status_or_show()
 {
    let service = |body: &str| single(&format!("[service.store]\nkind = \"s3\"\n{body}"));
    assert_quiet(
        &[
            Case::new(
                "service name",
                &single("[service.\"op://V/I/FAKESECRET54\"]\nkind = \"s3\"\n"),
                "is not a service name",
                "FAKESECRET54",
            ),
            Case::new(
                "service kind",
                &single("[service.store]\nkind = \"op://V/I/FAKESECRET55\"\n"),
                "is not one of dynamodb",
                "FAKESECRET55",
            ),
            Case::new(
                "bucket name",
                &service("buckets = [\"op://V/FAKESECRET90\"]\n"),
                "is not a bucket name",
                "FAKESECRET90",
            ),
            Case::new(
                "bucket declared twice",
                &service(
                    "buckets = [\"fakebucketsecret0123456789abcdef91\", \"fakebucketsecret0123456789abcdef91\"]\n",
                ),
                "twice",
                "fakebucketsecret0123",
            ),
            Case::new(
                "key name",
                &single("[service.vault]\nkind = \"kms\"\nkeys = [\"op://V/FAKESECRET92\"]\n"),
                "is not a key name",
                "FAKESECRET92",
            ),
            Case::new(
                "table name",
                &single(
                    "[service.db]\nkind = \"dynamodb\"\n[service.db.tables.\"op://V/FAKESECRET93\"]\nhash = \"pk:S\"\n",
                ),
                "is not a table name",
                "FAKESECRET93",
            ),
            Case::new(
                "index name",
                &single(
                    "[service.db]\nkind = \"dynamodb\"\n[service.db.tables.orders]\nhash = \"pk:S\"\n[service.db.tables.orders.indexes.\"op://V/FAKESECRET94\"]\nhash = \"sk:S\"\n",
                ),
                "is not an index name",
                "FAKESECRET94",
            ),
            Case::new(
                "table key attribute",
                &single(
                    "[service.db]\nkind = \"dynamodb\"\n[service.db.tables.orders]\nhash = \"op://V/FAKESECRET95\"\n",
                ),
                "is not `<attribute>:<type>`",
                "FAKESECRET95",
            ),
            Case::new(
                "table name in a later message",
                &single(
                    "[service.db]\nkind = \"dynamodb\"\n[service.db.tables.GHP_FAKETABLE96abc]\nhash = \"pk:S\"\nrange = \"pk:N\"\n",
                ),
                "two types",
                "FAKETABLE96",
            ),
            Case::new(
                "queue name",
                &single(
                    "[service.jobs]\nkind = \"sqs\"\n[service.jobs.queues.\"op://V/FAKESECRET97\"]\n",
                ),
                "is not a queue name",
                "FAKESECRET97",
            ),
            Case::new(
                "needed service of a process",
                &single("").replace(
                    "[processes.web]\n",
                    "[processes.web]\nneeds = [\"op://V/FAKESECRET104\"]\n",
                ),
                "which the manifest does not declare",
                "FAKESECRET104",
            ),
            Case::new(
                "service needed twice",
                &format!(
                    "[service.GHP_FAKESVC98abc]\nkind = \"s3\"\n\n{}",
                    single("").replace(
                        "[processes.web]\n",
                        "[processes.web]\nneeds = [\"GHP_FAKESVC98abc\", \"GHP_FAKESVC98abc\"]\n",
                    )
                ),
                "twice",
                "FAKESVC98",
            ),
            Case::new(
                "needed service of a task",
                &single("[tasks.check]\nargv = [\"sh\"]\nneeds = [\"op://V/FAKESECRET108\"]\n"),
                "which the manifest does not declare",
                "FAKESECRET108",
            ),
        ],
        None,
    );
}

/// The healthy rows of `mxv needs` print a contract, a socket path and a
/// unit name, because they are the facts that the command exists to
/// print. Each check refuses a value with a scheme, a ':', an '@', a '?',
/// a '#' or a space, so neither a secret reference nor a URL with a
/// password reaches a row. A token typed where such a name belongs, made
/// only of the characters the name takes, is printed: a character check
/// cannot tell it from a name. This test pins both halves of that limit.
#[test]
fn a_contract_a_socket_path_and_a_unit_name_print_only_values_inside_their_character_sets() {
    let setup = Setup::new();
    let manifest = single(
        "[needs.refused-contract]\ncontract = \"op://V/FAKESECRET83\"\nfrom = \"http\"\n\n[needs.token-contract]\ncontract = \"ghp_FAKETOKEN82contract\"\nfrom = \"http\"\n\n[provides.refused-path]\nkind = \"socket\"\nunit = \"web\"\npath = \"https://u:FAKEPASS88@h/x.sock\"\n\n[provides.token-path]\nkind = \"socket\"\nunit = \"web\"\npath = \"api.example.com/v1/FAKETOKEN89token\"\n",
    )
    .replace("[processes.web]", "[processes.ghp_faketoken90name]")
    .replace("unit = \"web\"", "unit = \"ghp_faketoken90name\"");
    setup.repository("shelf", &[("mxv.toml", &manifest)]);
    setup.origin("shelf", "https://github.com/acme/shelf");
    let (exit, document, said) = streams(&setup, &["needs", "--repo", "shelf"]);
    assert_eq!(exit, 0, "{document}");
    for (stream, text) in &said {
        for refused in ["FAKESECRET83", "FAKEPASS88", "op://"] {
            assert!(!text.contains(refused), "{refused} in {stream}: {text}");
        }
    }
    let printed = document.to_string();
    for token in [
        "ghp_FAKETOKEN82contract",
        "FAKETOKEN89token",
        "ghp_faketoken90name",
    ] {
        assert!(printed.contains(token), "{token} is not printed: {printed}");
    }
}
