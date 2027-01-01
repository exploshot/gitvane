use serde_json::Value;
use std::path::Path;
use std::process::{Command as ProcessCommand, Output};

const UNSUPPORTED_PROGRAM_CASES: usize = 2;
const UNSUPPORTED_DEFINITION_CASES: usize = 4;

fn invoke(repository: &Path, data: &Path, arguments: &[&str]) -> Output {
    ProcessCommand::new(env!("CARGO_BIN_EXE_gv"))
        .arg("--repo")
        .arg(repository)
        .arg("--json")
        .args(arguments)
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, data)
        .output()
        .expect("checks command")
}

fn successful(output: Output) -> Value {
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let value: Value = serde_json::from_slice(&output.stdout).expect("checks JSON");
    assert_eq!(value["status"], "success");
    value
}

#[test]
fn checks_local_upsert_list_and_remove_are_repository_scoped() {
    let root = tempfile::tempdir().expect("checks fixture");
    let first = root.path().join("first");
    let second = root.path().join("second");
    git2::Repository::init(&first).expect("first repository");
    git2::Repository::init(&second).expect("second repository");
    let data = root.path().join("data");
    successful(invoke(
        &first,
        &data,
        &["checks", "set", "lint", "--program", "sh", "--", "-c", "true"],
    ));
    successful(invoke(&second, &data, &["checks", "set", "lint", "--program", "sh"]));
    successful(invoke(
        &first,
        &data,
        &["checks", "set", "lint", "--program", "sh", "--timeout-secs", "9", "--", "-c", "false"],
    ));
    let first_list = successful(invoke(&first, &data, &["checks", "list"]));
    let definitions = first_list["result"].as_array().expect("definitions");
    assert!(!definitions.is_empty());
    assert_eq!(definitions.len(), 1);
    assert_eq!(definitions[0]["name"], "lint");
    assert_eq!(definitions[0]["timeout_secs"], 9);
    let arguments = definitions[0]["args"].as_array().expect("arguments");
    assert!(arguments.len() >= 2);
    assert_eq!(arguments, &[Value::from("-c"), Value::from("false")]);
    assert_eq!(successful(invoke(&first, &data, &["checks", "remove", "lint"]))["result"], true);
    assert_eq!(successful(invoke(&first, &data, &["checks", "remove", "lint"]))["result"], false);
    let after = successful(invoke(&first, &data, &["checks", "list"]));
    assert!(after["result"].as_array().expect("removed definitions").is_empty());
    let second_list = successful(invoke(&second, &data, &["checks", "list"]));
    let definitions = second_list["result"].as_array().expect("second definitions");
    assert!(!definitions.is_empty());
    assert_eq!(definitions.len(), 1);
    assert_eq!(definitions[0]["program"], "sh");
}

#[test]
fn checks_set_refuses_unsupported_guest_programs_without_overwriting() {
    let root = tempfile::tempdir().expect("checks fixture");
    let repository = root.path().join("repo");
    git2::Repository::init(&repository).expect("repository");
    let data = root.path().join("data");
    successful(invoke(&repository, &data, &["checks", "set", "lint", "--program", "sh"]));
    let mut rejected = 0;
    for program in ["cargo", "other"] {
        let output = invoke(
            &repository,
            &data,
            &["checks", "set", "lint", "--program", program, "--", "test"],
        );
        assert_eq!(output.status.code(), Some(i32::from(gitvane_cli::reply::EXIT_INVALID_INPUT)));
        let value: Value = serde_json::from_slice(&output.stdout).expect("failure JSON");
        assert_eq!(value["code"], "validation");
        let message = value["message"].as_str().expect("validation message");
        assert!(message.contains("\"lint\""));
        assert!(message.contains(&format!("\"{program}\"")));
        assert!(message.contains("use \"sh\" instead"));
        rejected += 1;
    }
    assert!(rejected >= UNSUPPORTED_PROGRAM_CASES);
    let listed = successful(invoke(&repository, &data, &["checks", "list"]));
    let definitions = listed["result"].as_array().expect("saved definitions");
    assert!(!definitions.is_empty());
    assert_eq!(definitions.len(), 1);
    assert_eq!(definitions[0]["name"], "lint");
    assert_eq!(definitions[0]["program"], "sh");
}

#[test]
fn checks_reject_invalid_definitions_without_replacing_saved_check() {
    let root = tempfile::tempdir().expect("checks fixture");
    let repository = root.path().join("repo");
    git2::Repository::init(&repository).expect("repository");
    let data = root.path().join("data");
    successful(invoke(&repository, &data, &["checks", "set", "lint", "--program", "sh"]));
    let mut rejected = 0;
    for arguments in [
        vec!["checks", "set", "lint", "--program", "/bin/sh"],
        vec!["checks", "set", "lint", "--program", "sh", "--timeout-secs", "0"],
        vec!["checks", "set", "lint", "--program", "sh", "--timeout-secs", "3601"],
    ] {
        let output = invoke(&repository, &data, &arguments);
        assert!(!output.status.success());
        let value: Value = serde_json::from_slice(&output.stdout).expect("failure JSON");
        assert_eq!(value["code"], "validation");
        rejected += 1;
    }
    assert!(rejected >= 3);
    let listed = successful(invoke(&repository, &data, &["checks", "list"]));
    let definitions = listed["result"].as_array().expect("saved definitions");
    assert!(!definitions.is_empty());
    assert_eq!(definitions.len(), 1);
    assert_eq!(definitions[0]["program"], "sh");
}

use crate::common::scripted_remote::invoke_scripted_remote;
use shared_types::LocalCheckDefinition;
use workspace_runtime::local_check_remote::{LocalCheckOperation, LocalCheckResult};
use workspace_runtime::repository_operation::{RepositoryOperation, RepositoryResult};

async fn invoke_remote(
    arguments: &[&str],
    result: LocalCheckResult,
) -> (Output, Vec<RepositoryOperation>) {
    let data = tempfile::tempdir().expect("data");
    invoke_scripted_remote(data.path(), arguments, RepositoryResult::LocalCheck(result)).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn checks_remote_routes_set_list_and_remove_to_the_selected_grant() {
    let definition = LocalCheckDefinition {
        name: "lint".to_owned(),
        program: "sh".to_owned(),
        args: vec!["-c".to_owned(), "true".to_owned()],
        timeout_secs: 12,
    };
    let (output, operations) = invoke_remote(
        &["checks", "set", "lint", "--program", "sh", "--timeout-secs", "12", "--", "-c", "true"],
        LocalCheckResult::Set,
    )
    .await;
    assert_eq!(successful(output)["command"], "checks.set");
    assert!(!operations.is_empty());
    assert_eq!(operations.len(), 1);
    let RepositoryOperation::LocalCheck(LocalCheckOperation::Set { definition: sent }) =
        &operations[0]
    else {
        panic!("set operation");
    };
    assert_eq!(sent, &definition);
    let (output, operations) =
        invoke_remote(&["checks", "list"], LocalCheckResult::List(vec![definition])).await;
    let listed = successful(output);
    let definitions = listed["result"].as_array().expect("remote definitions");
    assert!(!definitions.is_empty());
    assert_eq!(definitions[0]["name"], "lint");
    assert!(!operations.is_empty());
    assert_eq!(operations.len(), 1);
    assert!(matches!(operations[0], RepositoryOperation::LocalCheck(LocalCheckOperation::List)));
    let (output, operations) =
        invoke_remote(&["checks", "remove", "lint"], LocalCheckResult::Remove(true)).await;
    assert_eq!(successful(output)["result"], true);
    assert!(!operations.is_empty());
    assert_eq!(operations.len(), 1);
    assert!(
        matches!(&operations[0], RepositoryOperation::LocalCheck(LocalCheckOperation::Remove { name }) if name == "lint")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn checks_remote_daemon_refuses_unsupported_programs_without_changing_definitions() {
    use crate::remote_repository_settings::{call, fixture};

    let fixture = fixture().await;
    let saved =
        call(&fixture, false, &["checks", "set", "lint", "--program", "sh", "--", "-c", "true"])
            .await;
    assert_eq!(saved["status"], "success", "{saved}");
    let initial = call(&fixture, false, &["checks", "list"]).await;
    assert_eq!(initial["status"], "success", "{initial}");
    let definitions = initial["result"].as_array().expect("saved definitions");
    assert!(!definitions.is_empty());
    assert_eq!(definitions.len(), 1);
    assert_eq!(definitions[0]["name"], "lint");
    assert_eq!(definitions[0]["program"], "sh");
    let mut rejected = 0;
    for name in ["lint", "new-check"] {
        for program in ["cargo", "other"] {
            let reply =
                call(&fixture, false, &["checks", "set", name, "--program", program, "--", "test"])
                    .await;
            assert_eq!(reply["status"], "failure", "{reply}");
            assert_eq!(reply["code"], "validation", "{reply}");
            let message = reply["message"].as_str().expect("validation message");
            assert!(message.contains(&format!("{name:?}")));
            assert!(message.contains(&format!("{program:?}")));
            assert!(message.contains("use \"sh\" instead"));
            rejected += 1;
            let listed = call(&fixture, false, &["checks", "list"]).await;
            assert_eq!(listed["status"], "success", "{listed}");
            assert_eq!(listed["result"], initial["result"]);
        }
    }
    assert!(rejected >= UNSUPPORTED_DEFINITION_CASES);
    let removed = call(&fixture, false, &["checks", "remove", "lint"]).await;
    assert_eq!(removed["status"], "success", "{removed}");
    assert_eq!(removed["result"], true);
    let listed = call(&fixture, false, &["checks", "list"]).await;
    assert_eq!(listed["status"], "success", "{listed}");
    assert!(listed["result"].as_array().expect("removed definitions").is_empty());
}
