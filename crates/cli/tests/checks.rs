use clap::Parser;
use gitvane_cli::commands::{Command, checks::ChecksCommand};
use gitvane_cli::{Cli, GlobalArgs};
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
fn checks_set_preserves_arguments_after_separator_and_global_selection() {
    let parsed = Cli::try_parse_from([
        "gv",
        "--repo",
        "/fixture",
        "--json",
        "checks",
        "set",
        "lint",
        "--program",
        "sh",
        "--timeout-secs",
        "17",
        "--",
        "-c",
        "echo test",
        "--json",
        "",
    ])
    .expect("checks set parser");
    assert_eq!(parsed.global.repo.as_deref(), Some(Path::new("/fixture")));
    assert!(parsed.global.json);
    let Command::Checks { command: ChecksCommand::Set { name, program, timeout_secs, args } } =
        parsed.command
    else {
        panic!("checks set expected");
    };
    assert_eq!(name, "lint");
    assert_eq!(program, "sh");
    assert_eq!(timeout_secs, 17);
    assert!(args.len() >= 4);
    assert_eq!(args, ["-c", "echo test", "--json", ""]);
}

#[test]
fn checks_parser_accepts_remote_commands_and_rejects_incomplete_targets() {
    let cases = [
        vec!["checks", "set", "lint", "--program", "sh"],
        vec!["checks", "list"],
        vec!["checks", "remove", "lint"],
    ];
    let mut parsed = 0;
    for arguments in cases {
        let cli = Cli::try_parse_from(
            ["gv", "--remote", "/runtime", "--grant", "project", "--json"]
                .into_iter()
                .chain(arguments),
        )
        .expect("remote checks parser");
        assert!(matches!(cli.command, Command::Checks { .. }));
        assert_eq!(cli.global.grant.as_deref(), Some("project"));
        parsed += 1;
    }
    assert!(parsed >= 3);
    let invalid = [
        vec!["gv", "--remote", "/runtime", "checks", "list"],
        vec!["gv", "--grant", "project", "checks", "list"],
        vec![
            "gv", "--repo", "/repo", "--remote", "/runtime", "--grant", "project", "checks", "list",
        ],
        vec!["gv", "checks", "set", "lint"],
    ];
    let mut rejected = 0;
    for arguments in invalid {
        assert!(Cli::try_parse_from(arguments).is_err());
        rejected += 1;
    }
    assert!(rejected >= 4);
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

#[test]
fn checks_list_has_human_output_and_discovers_current_repository() {
    let root = tempfile::tempdir().expect("checks fixture");
    let repository = root.path().join("repo");
    git2::Repository::init(&repository).expect("repository");
    let data = root.path().join("data");
    successful(invoke(&repository, &data, &["checks", "set", "lint", "--program", "sh"]));
    let output = ProcessCommand::new(env!("CARGO_BIN_EXE_gv"))
        .current_dir(&repository)
        .args(["checks", "list"])
        .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, &data)
        .output()
        .expect("human checks list");
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).expect("human text");
    assert!(!text.is_empty());
    assert!(text.contains("lint"));
    assert!(text.contains("sh"));
}

#[tokio::test]
async fn checks_direct_dispatch_rejects_conflicting_remote_targets() {
    let targets = [
        GlobalArgs { remote: Some("/runtime".into()), ..Default::default() },
        GlobalArgs { grant: Some("project".into()), ..Default::default() },
        GlobalArgs { daemon: Some("/runtime".into()), ..Default::default() },
        GlobalArgs {
            repo: Some("/repo".into()),
            remote: Some("/runtime".into()),
            grant: Some("project".into()),
            ..Default::default()
        },
    ];
    let mut rejected = 0;
    for global in targets {
        let error = gitvane_cli::commands::checks::run(ChecksCommand::List, &global)
            .await
            .expect_err("invalid target");
        assert_eq!(error.code(), "validation");
        rejected += 1;
    }
    assert!(rejected >= 4);
}

use providers_remote::{AuthSecret, Cancellation, ReadHandler, RemoteServer, TransportLimits};
use shared_types::LocalCheckDefinition;
use shared_types::remote_catalog::{CatalogMethod, GrantedRepository, RepositoryGrants};
use shared_types::remote_protocol::{
    JsonRpcVersion, ProtocolText, REMOTE_PROTOCOL_VERSION, RemoteGrantId, RemoteIncarnationId,
    RemoteSessionId, RpcRequest, ServerWelcome,
};
use std::os::unix::fs::PermissionsExt;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::net::UnixListener;
use workspace_runtime::local_check_remote::{LocalCheckOperation, LocalCheckResult};
use workspace_runtime::repository_operation::{RepositoryOperation, RepositoryResult};

const REMOTE_GRANT: &str = "check-fixture";
const REMOTE_GRANT_ID: &str = "check-fixture-grant";
const REMOTE_HOST_GRANT_ID: &str = "check-fixture-host";
const REMOTE_INCARNATION_ID: &str = "checks-instance-0001";
const REMOTE_TEST_SECRET: [u8; 32] = [71; 32];
const PRIVATE_RUNTIME_MODE: u32 = 0o700;
const REMOTE_TIMEOUT: Duration = Duration::from_secs(5);

struct CheckHost {
    operations: Arc<Mutex<Vec<RepositoryOperation>>>,
    result: LocalCheckResult,
}

impl ReadHandler for CheckHost {
    type Operation = RepositoryOperation;
    type Output = RepositoryResult;

    fn session_opened(&self, _: &ServerWelcome) -> shared_errors::Result<()> {
        Ok(())
    }

    fn session_closed(&self, _: &RemoteSessionId) {}

    fn repository_grants(
        &self,
        welcome: &ServerWelcome,
    ) -> shared_errors::Result<Option<RepositoryGrants>> {
        Ok(Some(RepositoryGrants {
            jsonrpc: JsonRpcVersion::V2,
            protocol_version: REMOTE_PROTOCOL_VERSION,
            method: CatalogMethod::RepositoryGrants,
            session_id: welcome.session_id.clone(),
            incarnation: welcome.incarnation.clone(),
            host_grant_id: RemoteGrantId::try_from(REMOTE_HOST_GRANT_ID.to_owned())?,
            repositories: vec![GrantedRepository {
                grant_id: RemoteGrantId::try_from(REMOTE_GRANT_ID.to_owned())?,
                label: ProtocolText::try_from(REMOTE_GRANT.to_owned())?,
                repository_path: "/remote/only/repository".to_owned(),
            }],
        }))
    }

    fn resolve_grant(
        &self,
        request: &RpcRequest<RepositoryOperation>,
    ) -> shared_errors::Result<RemoteGrantId> {
        assert_eq!(request.grant_id.as_str(), REMOTE_GRANT_ID);
        Ok(request.grant_id.clone())
    }

    fn matches_result(&self, _: &RepositoryOperation, _: &RepositoryResult) -> bool {
        true
    }

    async fn execute(
        &self,
        request: RpcRequest<RepositoryOperation>,
        _: Cancellation,
    ) -> shared_errors::Result<RepositoryResult> {
        self.operations.lock().expect("operations").push(request.params);
        Ok(RepositoryResult::LocalCheck(self.result.clone()))
    }
}

async fn invoke_remote(
    arguments: &[&str],
    result: LocalCheckResult,
) -> (Output, Vec<RepositoryOperation>) {
    let runtime = tempfile::tempdir().expect("runtime");
    let data = tempfile::tempdir().expect("data");
    std::fs::set_permissions(runtime.path(), std::fs::Permissions::from_mode(PRIVATE_RUNTIME_MODE))
        .expect("private runtime");
    std::fs::write(runtime.path().join("token"), REMOTE_TEST_SECRET).expect("fixture secret");
    let listener = UnixListener::bind(runtime.path().join("gitvane.sock")).expect("socket");
    let operations = Arc::new(Mutex::new(Vec::new()));
    let server = RemoteServer::new(
        CheckHost { operations: Arc::clone(&operations), result },
        AuthSecret::from_bytes(REMOTE_TEST_SECRET),
        RemoteIncarnationId::try_from(REMOTE_INCARNATION_ID.to_owned()).expect("instance"),
        ProtocolText::try_from("checks-fixture".to_owned()).expect("version"),
        TransportLimits::default(),
    )
    .expect("server");
    let serving = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.expect("connection");
        server.serve_private_stream(stream).await.expect("serve checks");
    });
    let runtime_path = runtime.path().to_owned();
    let data_path = data.path().to_owned();
    let arguments: Vec<String> = arguments.iter().map(|value| (*value).to_owned()).collect();
    let process = tokio::task::spawn_blocking(move || {
        ProcessCommand::new(env!("CARGO_BIN_EXE_gv"))
            .arg("--remote")
            .arg(runtime_path)
            .args(["--grant", REMOTE_GRANT, "--json"])
            .args(arguments)
            .env(gitvane_cli::data_dir::DATA_DIR_ENV_VAR, data_path)
            .output()
            .expect("remote checks")
    });
    let output = tokio::time::timeout(REMOTE_TIMEOUT, process)
        .await
        .expect("command timeout")
        .expect("process task");
    tokio::time::timeout(REMOTE_TIMEOUT, serving)
        .await
        .expect("server timeout")
        .expect("server task");
    let observed = operations.lock().expect("recorded operations").clone();
    (output, observed)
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn checks_remote_rejects_mismatched_and_invalid_results() {
    let mut rejected = 0;
    for result in [
        LocalCheckResult::Set,
        LocalCheckResult::List(vec![LocalCheckDefinition {
            name: "lint".to_owned(),
            program: "/bin/sh".to_owned(),
            args: vec![],
            timeout_secs: 12,
        }]),
    ] {
        let (output, operations) = invoke_remote(&["checks", "list"], result).await;
        assert!(!operations.is_empty());
        assert_eq!(operations.len(), 1);
        assert!(!output.status.success());
        let reply: Value = serde_json::from_slice(&output.stdout).expect("failure reply");
        assert_eq!(reply["status"], "failure");
        rejected += 1;
    }
    assert!(rejected >= 2);
}
