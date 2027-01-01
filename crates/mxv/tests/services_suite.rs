//! Consolidated service, manifest, definition, needs, schema, and starmap integration tests.

#![cfg(test)]

#[path = "support/aws_workspace.rs"]
mod aws_workspace;
#[path = "support/build_dir.rs"]
mod build_dir;
#[path = "support/fake_postgres.rs"]
mod fake_postgres;
#[path = "support/fake_rustack.rs"]
mod fake_rustack;
#[path = "support/git.rs"]
mod support;
#[path = "support/ports.rs"]
mod test_ports;

#[path = "services_suite/definition.rs"]
mod definition;
#[path = "services_suite/manifest.rs"]
mod manifest;
#[path = "services_suite/missing_programs.rs"]
mod missing_programs;
#[path = "services_suite/mysql.rs"]
mod mysql;
#[path = "services_suite/mysql_accounts.rs"]
mod mysql_accounts;
#[path = "services_suite/needed.rs"]
mod needed;
#[path = "services_suite/needs.rs"]
mod needs;
#[path = "services_suite/provided.rs"]
mod provided;
#[path = "services_suite/run_services.rs"]
mod run_services;
#[path = "services_suite/schemas.rs"]
mod schemas;
#[path = "services_suite/services.rs"]
mod services;
#[path = "services_suite/starmap.rs"]
mod starmap;
#[path = "services_suite/unrelated_binds.rs"]
mod unrelated_binds;
