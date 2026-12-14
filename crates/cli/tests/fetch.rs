use crate::common::{assert_failure, gv, json_in, repository};
use clap::Parser;
use clap::error::{ContextKind, ContextValue, ErrorKind};
use gitvane_cli::Cli;
use gitvane_cli::reply::{EXIT_INVALID_INPUT, EXIT_NOT_FOUND, Failure};
use shared_errors::Error;

const TOKEN_SOURCE_MARKER: &str = "private-token-source-marker";

fn unconfigured_remote(arguments: &[&str]) {
    let fixture = repository();
    let (exit, reply) = json_in(&fixture.path, arguments);
    assert_eq!(exit, i32::from(EXIT_NOT_FOUND));
    assert_eq!(reply["status"], "failure", "{reply}");
    assert_eq!(reply["class"], "not_found", "{reply}");
    let message = reply["message"].as_str().unwrap();
    assert!(!message.contains(TOKEN_SOURCE_MARKER));
    assert!(!message.contains('\n'));
}

#[test]
fn fetch_help_documents_the_remote_transport_and_credential_options() {
    let output = gv(["fetch", "--help"]);
    assert!(output.status.success());
    let help = String::from_utf8(output.stdout).unwrap();
    assert!(help.lines().count() >= 10);
    assert!(output.stderr.is_empty());
    assert!(help.contains("gv fetch [OPTIONS] [REMOTE]"));
    assert!(help.contains("--prune"));
    assert!(help.contains("--no-tags"));
    assert!(help.contains("--token-env <VAR>"));
    assert!(help.contains("--token-file <PATH>"));
    assert!(help.contains("--remote <RUNTIME_DIR>"));
    assert!(help.contains("--grant <LABEL>"));
    assert!(help.contains("--json"));
}

#[test]
fn fetch_unconfigured_remote_json_reports_not_found() {
    unconfigured_remote(&["fetch"]);
}

#[test]
fn fetch_unconfigured_remote_json_excludes_the_token_environment_source() {
    unconfigured_remote(&["fetch", "--token-env", TOKEN_SOURCE_MARKER]);
}

#[test]
fn fetch_unconfigured_remote_json_excludes_the_token_file_source() {
    unconfigured_remote(&["fetch", "--token-file", TOKEN_SOURCE_MARKER]);
}

#[test]
fn missing_required_json_preserves_every_argument_descriptor() {
    let error = Cli::try_parse_from(["gv", "push", "--delete"]).unwrap_err();
    assert_eq!(error.kind(), ErrorKind::MissingRequiredArgument);
    let Some(ContextValue::Strings(arguments)) = error.get(ContextKind::InvalidArg) else {
        panic!("missing required argument descriptors");
    };
    assert!(!arguments.is_empty());
    let output = gv(["push", "--delete", "--json"]);
    assert_eq!(output.status.code(), Some(i32::from(EXIT_INVALID_INPUT)));
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert_eq!(stdout.lines().count(), 1);
    assert!(output.stderr.is_empty());
    let reply: serde_json::Value = serde_json::from_str(&stdout).unwrap();
    assert_failure(&reply, "validation", "invalid_input");
    let message = reply["message"].as_str().unwrap();
    for argument in arguments {
        assert!(message.contains(argument), "missing {argument}: {message}");
    }
    assert!(!message.contains('\n'));
}

#[test]
fn missing_required_error_without_descriptors_is_a_typed_context_failure() {
    let error = clap::Error::raw(ErrorKind::MissingRequiredArgument, "missing arguments");
    let failure = Failure::from_clap(&error).expect_err("argument context is required");
    assert!(matches!(failure, Error::Repo { operation: "cli_clap_error_context", .. }));
}

#[test]
fn missing_required_error_with_empty_descriptors_is_a_typed_context_failure() {
    let mut error = clap::Error::raw(ErrorKind::MissingRequiredArgument, "missing arguments");
    error.insert(ContextKind::InvalidArg, ContextValue::Strings(Vec::new()));
    let failure = Failure::from_clap(&error).expect_err("nonempty argument context is required");
    assert!(matches!(failure, Error::Repo { operation: "cli_clap_error_context", .. }));
}
