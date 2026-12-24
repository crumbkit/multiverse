use std::path::Path;

use super::{AwsField, HostSource};
use crate::manifest::{Manifest, ManifestError, ManifestProblem};
use crate::needs::Holder;

fn parse(text: &str) -> Result<Manifest, ManifestError> {
    let result = Manifest::parse(text, Path::new("/repo/mxv.toml"));
    crate::manifest::raw::tests::agrees(text, &result);
    result
}

/// Returns the source that the manifest `text` gives the variable `name`.
fn source(text: &str, name: &str) -> HostSource {
    let manifest = parse(text).unwrap();
    manifest.secret_sources[&Holder::Workspace][name].clone()
}

/// Returns the message and line of the invalid manifest `text`.
fn refused(text: &str) -> (Option<usize>, String) {
    let error = parse(text).unwrap_err();
    match (error.line, error.problem) {
        (line, ManifestProblem::Invalid { message }) => (line, message),
        other => panic!("not an invalid manifest: {other:?}"),
    }
}

#[test]
fn a_github_login_source_parses_with_its_default_host() {
    let found = source(
        "[secrets.GH_TOKEN]\nsource = \"github-login\"\n",
        "GH_TOKEN",
    );

    assert_eq!(
        found,
        HostSource::GithubLogin {
            host: "github.com".to_owned()
        }
    );
    assert_eq!(found.store(), "github-login");
    assert_eq!(found.reference(), "github.com");
}

#[test]
fn a_github_login_source_takes_an_enterprise_host() {
    let found = source(
        "[secrets.GH_TOKEN]\nsource = \"github-login\"\nhost = \"github.example.com\"\n",
        "GH_TOKEN",
    );

    assert_eq!(found.reference(), "github.example.com");
}

#[test]
fn a_github_host_that_is_not_plain_text_is_refused() {
    for host in ["github.com --with-token", "-h", "github.com/x", ""] {
        let (line, message) = refused(&format!(
            "[secrets.GH_TOKEN]\nsource = \"github-login\"\nhost = \"{host}\"\n"
        ));

        assert_eq!(line, Some(3), "{host}: {message}");
        assert!(message.contains("host"), "{host}: {message}");
    }
}

#[test]
fn a_source_table_is_kept_apart_from_the_tables_that_preflight_approves() {
    let manifest = parse("[secrets.GH_TOKEN]\nsource = \"github-login\"\n").unwrap();

    assert!(manifest.secrets.is_empty(), "{:?}", manifest.secrets);
}

#[test]
fn an_env_source_naming_mxv_services_secret_is_refused() {
    let (line, message) =
        refused("[secrets.NPM_TOKEN]\nsource = \"env\"\nvariable = \"MXV_SERVICES_SECRET\"\n");

    assert_eq!(line, Some(3));
    assert_eq!(
        message,
        "the secret NPM_TOKEN takes the variable MXV_SERVICES_SECRET, which mxv keeps for itself and gives no process"
    );
}

#[test]
fn an_env_source_naming_npm_token_parses() {
    let found = source(
        "[secrets.NPM_TOKEN]\nsource = \"env\"\nvariable = \"NPM_TOKEN\"\n",
        "NPM_TOKEN",
    );

    assert_eq!(
        found,
        HostSource::Env {
            variable: "NPM_TOKEN".to_owned()
        }
    );
}

#[test]
fn an_env_source_without_a_variable_reads_the_variable_of_its_name() {
    let found = source("[secrets.NPM_TOKEN]\nsource = \"env\"\n", "NPM_TOKEN");

    assert_eq!(found.store(), "env");
    assert_eq!(found.reference(), "NPM_TOKEN");
}

#[test]
fn an_env_source_naming_a_variable_that_phase_sets_or_op_reads_is_refused() {
    for variable in [
        "PATH",
        "HOME",
        "OP_SERVICE_ACCOUNT_TOKEN",
        "OP_SESSION_acme",
    ] {
        let (_, message) = refused(&format!(
            "[secrets.TOKEN]\nsource = \"env\"\nvariable = \"{variable}\"\n"
        ));

        assert!(
            message.contains("which mxv keeps for itself"),
            "{variable}: {message}"
        );
    }
}

#[test]
fn an_env_source_whose_own_name_mxv_keeps_is_refused() {
    let (line, message) = refused("[secrets.MXV_DOMAIN]\nsource = \"env\"\n");

    assert_eq!(line, Some(1));
    assert!(message.contains("MXV_DOMAIN"), "{message}");
}

#[test]
fn an_env_source_whose_variable_is_not_a_variable_name_is_refused() {
    let (_, message) = refused("[secrets.TOKEN]\nsource = \"env\"\nvariable = \"NPM TOKEN\"\n");

    assert!(message.contains("variable"), "{message}");
}

#[test]
fn an_aws_profile_variable_without_a_known_field_is_refused() {
    let (line, message) =
        refused("[secrets.DEPLOY_KEY]\nsource = \"aws-profile\"\nprofile = \"deploy\"\n");

    assert_eq!(line, Some(1));
    assert!(message.contains("field"), "{message}");

    let (line, message) = refused(
        "[secrets.DEPLOY_KEY]\nsource = \"aws-profile\"\nprofile = \"deploy\"\nfield = \"Password\"\n",
    );

    assert_eq!(line, Some(4));
    assert!(message.contains("AccessKeyId"), "{message}");
}

#[test]
fn an_aws_session_token_takes_its_field_by_name() {
    let found = source(
        "[secrets.AWS_SESSION_TOKEN]\nsource = \"aws-profile\"\nprofile = \"deploy\"\n",
        "AWS_SESSION_TOKEN",
    );

    assert_eq!(
        found,
        HostSource::AwsProfile {
            profile: "deploy".to_owned(),
            field: AwsField::SessionToken,
        }
    );
    assert_eq!(found.store(), "aws-profile");
    assert_eq!(found.reference(), "deploy#SessionToken");
}

#[test]
fn another_variable_names_its_aws_field() {
    let found = source(
        "[secrets.DEPLOY_KEY]\nsource = \"aws-profile\"\nprofile = \"deploy\"\nfield = \"SecretAccessKey\"\n",
        "DEPLOY_KEY",
    );

    assert_eq!(
        found,
        HostSource::AwsProfile {
            profile: "deploy".to_owned(),
            field: AwsField::SecretAccessKey,
        }
    );
}

#[test]
fn an_aws_profile_that_is_not_plain_text_is_refused() {
    for profile in ["deploy --debug", "-x", "deploy;rm", "dé"] {
        let (line, message) = refused(&format!(
            "[secrets.AWS_ACCESS_KEY_ID]\nsource = \"aws-profile\"\nprofile = \"{profile}\"\n"
        ));

        assert_eq!(line, Some(3), "{profile}: {message}");
        assert!(message.contains("profile"), "{profile}: {message}");
    }
}

#[test]
fn an_aws_profile_of_letters_digits_dots_and_hyphens_parses() {
    let found = source(
        "[secrets.AWS_ACCESS_KEY_ID]\nsource = \"aws-profile\"\nprofile = \"acme.deploy-2_b\"\n",
        "AWS_ACCESS_KEY_ID",
    );

    assert_eq!(found.reads(), "acme.deploy-2_b");
}

#[test]
fn an_aws_profile_source_without_a_profile_is_refused() {
    let (line, message) = refused("[secrets.AWS_ACCESS_KEY_ID]\nsource = \"aws-profile\"\n");

    assert_eq!(line, Some(1));
    assert!(message.contains("profile"), "{message}");
}

#[test]
fn a_source_table_with_a_check_or_a_sign_in_is_refused() {
    let (line, message) = refused(
        "[secrets.GH_TOKEN]\nsource = \"github-login\"\ncheck = [\"gh\", \"auth\", \"status\"]\n",
    );

    assert_eq!(line, Some(3));
    assert!(message.contains("check"), "{message}");
}

#[test]
fn a_key_of_another_source_is_refused() {
    let (line, message) =
        refused("[secrets.GH_TOKEN]\nsource = \"github-login\"\nprofile = \"deploy\"\n");

    assert_eq!(line, Some(3));
    assert!(message.contains("profile"), "{message}");
}

#[test]
fn an_unknown_source_is_refused_and_names_the_known_ones() {
    let (line, message) = refused("[secrets.TOKEN]\nsource = \"vault\"\n");

    assert_eq!(line, Some(2));
    assert!(
        message.contains("github-login") && message.contains("aws-profile"),
        "{message}"
    );
}

#[test]
fn a_table_without_a_source_still_needs_its_check_and_sign_in() {
    let (line, message) = refused("[secrets.aws]\nsign_in = \"aws sso login\"\n");

    assert_eq!(line, Some(1));
    assert!(message.contains("check"), "{message}");
}

#[test]
fn a_source_names_its_fixed_check_and_sign_in() {
    let github = HostSource::GithubLogin {
        host: "github.com".to_owned(),
    };
    let aws = HostSource::AwsProfile {
        profile: "deploy".to_owned(),
        field: AwsField::AccessKeyId,
    };
    let env = HostSource::Env {
        variable: "NPM_TOKEN".to_owned(),
    };

    assert_eq!(
        github.check().unwrap().words(),
        ["gh", "auth", "status", "--hostname", "github.com"]
    );
    assert_eq!(
        github.sign_in().as_deref(),
        Some("gh auth login --hostname github.com")
    );
    assert_eq!(
        aws.check().unwrap().words(),
        ["aws", "sts", "get-caller-identity", "--profile", "deploy"]
    );
    assert_eq!(
        aws.sign_in().as_deref(),
        Some("aws sso login --profile deploy")
    );
    assert_eq!(env.check(), None);
    assert_eq!(env.sign_in(), None);
}

#[test]
fn a_source_describes_where_it_reads_without_a_value() {
    let github = HostSource::GithubLogin {
        host: "github.com".to_owned(),
    };
    let aws = HostSource::AwsProfile {
        profile: "deploy".to_owned(),
        field: AwsField::SecretAccessKey,
    };
    let env = HostSource::Env {
        variable: "NPM_TOKEN".to_owned(),
    };

    assert_eq!(github.described(), "your GitHub login for github.com");
    assert_eq!(aws.described(), "the AWS profile deploy");
    assert_eq!(
        env.described(),
        "the variable NPM_TOKEN of the environment mxv runs in"
    );
}

#[test]
fn a_checkout_holds_its_source_tables_under_its_folder() {
    let manifest = parse("[secrets.GH_TOKEN]\nsource = \"github-login\"\n")
        .unwrap()
        .held_by(Holder::Checkout("web".to_owned()));

    assert!(!manifest.secret_sources.contains_key(&Holder::Workspace));
    assert!(manifest.secret_sources[&Holder::Checkout("web".to_owned())].contains_key("GH_TOKEN"));
}

#[test]
fn an_env_source_naming_any_variable_that_op_reads_is_refused() {
    for variable in [
        "OP_CONNECT_TOKEN",
        "OP_CONNECT_HOST",
        "OP_CONFIG_DIR",
        "OP_BIOMETRIC_UNLOCK_ENABLED",
    ] {
        let (line, message) = refused(&format!(
            "[secrets.TOKEN]\nsource = \"env\"\nvariable = \"{variable}\"\n"
        ));

        assert_eq!(line, Some(3), "{variable}");
        assert!(
            message.contains("which mxv keeps for itself"),
            "{variable}: {message}"
        );
    }
}

#[test]
fn an_env_source_whose_name_only_starts_with_the_letters_op_parses() {
    let found = source(
        "[secrets.TOKEN]\nsource = \"env\"\nvariable = \"OPTION_TOKEN\"\n",
        "TOKEN",
    );

    assert_eq!(found.reference(), "OPTION_TOKEN");
}

#[test]
fn an_aws_source_reads_its_profile_and_grants_the_profile_with_its_field() {
    let found = source(
        "[secrets.DEPLOY_KEY]\nsource = \"aws-profile\"\nprofile = \"deploy\"\nfield = \"SessionToken\"\n",
        "DEPLOY_KEY",
    );

    assert_eq!(found.reads(), "deploy");
    assert_eq!(found.reference(), "deploy#SessionToken");
}
