#![cfg(unix)]

use crate::common;
use agents::{DirectProcessRunner, LeaseService, SystemLeaseClock};
use clap::Parser;
use daemon_binding::DaemonReadBinding;
use gitvane_cli::commands::agent::{OwnershipFieldResult, OwnershipPage};
use gitvane_cli::{Cli, commands};
use providers_remote::{AuthSecret, RemoteServer, TransportLimits};
use shared_types::agent_history::AgentRunDetail;
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, AgentRunInput, AgentRunRequest, BoundedText, IsolationClass, RunKind,
    RunState,
};
use shared_types::remote_protocol::{ProtocolText, RemoteIncarnationId};
use std::ffi::OsString;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::process::Command;
use std::sync::Arc;
use tokio::net::UnixListener;
use tokio::task::JoinHandle;
use workspace_runtime::agent_run_launch::{LOCAL_TASK_PROFILE, RunLaunchConfig};
use workspace_runtime::agent_run_remote::AgentRunOperation;
use workspace_runtime::agent_runs::{DEFAULT_RUN_CAPACITY, RunServices};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::reads::ReadServices;
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const SECRET: [u8; 32] = [87; 32];
const LABEL: &str = "Fixture repository";
const TASK_REF: &str = "daemon-agent-test";
const PROGRAM: &str = "/bin/sh";
const PROGRAM_ARGUMENT: &str = "read -r task || :; trap 'exit 0' TERM; while :; do sleep 1; done";
const RUN_SEED: u8 = 81;
const GUI_RUN_SEED: u8 = 82;
const FOREIGN_RUN_SEED: u8 = 83;
const DETAIL_RUN_SEED: u8 = 84;
const DETAIL_PAGE_LIMIT: u32 = 1;
const DETAIL_ARTIFACT_COUNT: usize = 2;
const DETAIL_ARTIFACT_KIND: &str = "remote-detail-test";
const DETAIL_ARTIFACT_BYTES: &[u8] = b"remote detail";
const PRIVATE_RUNTIME_MODE: u32 = 0o700;

struct Fixture {
    repository: common::Fixture,
    runtime: tempfile::TempDir,
    store: Arc<store::SqlStore>,
    scope: Arc<RepositoryScope>,
    services: Arc<RunServices>,
    server: JoinHandle<()>,
}

fn launch() -> RunLaunchConfig {
    let mut launch = RunLaunchConfig::default();
    launch.register_local_task_ref(TASK_REF.to_owned()).unwrap();
    launch
        .insert(
            LOCAL_TASK_PROFILE.to_owned(),
            PROGRAM.into(),
            vec![OsString::from("-c"), OsString::from(PROGRAM_ARGUMENT)],
            vec![(OsString::from("PATH"), std::env::var_os("PATH").unwrap())],
        )
        .unwrap();
    launch
}

async fn fixture() -> Fixture {
    fixture_with_options(None, true).await
}

async fn fixture_with_mapping_error(mapping_error: Option<shared_errors::Error>) -> Fixture {
    fixture_with_options(mapping_error, true).await
}

async fn fixture_with_options(
    mapping_error: Option<shared_errors::Error>,
    run_host: bool,
) -> Fixture {
    let repository = common::repository();
    let runtime_base = repository.temp.path().join("runtime-base");
    std::fs::create_dir(&runtime_base).unwrap();
    std::fs::set_permissions(&runtime_base, std::fs::Permissions::from_mode(PRIVATE_RUNTIME_MODE))
        .unwrap();
    let runtime = tempfile::Builder::new().prefix("gv-").tempdir_in(runtime_base).unwrap();
    std::fs::set_permissions(runtime.path(), std::fs::Permissions::from_mode(PRIVATE_RUNTIME_MODE))
        .unwrap();
    std::fs::write(runtime.path().join("token"), SECRET).unwrap();
    let store = Arc::new(store::open_app_sql_store(&repository.temp.path().join("data")).unwrap());
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&repository.path).unwrap(),
            &repository.path,
            GrantSource::HostConfiguration,
        )
        .unwrap();
    let admission = Arc::new(scope.admit(&repository.path).unwrap());
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let leases = Arc::new(
        LeaseService::new(DEFAULT_RUN_CAPACITY, Arc::new(SystemLeaseClock::default())).unwrap(),
    );
    let services = RunServices::new(
        Arc::clone(&scope),
        Arc::clone(&store),
        scheduler.clone(),
        Arc::clone(&leases),
        DEFAULT_RUN_CAPACITY,
        launch(),
    )
    .unwrap()
    .with_history_root(repository.temp.path().join("data"))
    .with_runner_for_test(Arc::new(DirectProcessRunner::new(
        Arc::clone(&leases),
        Arc::clone(&store),
    )));
    services.reconcile().await.unwrap();
    let services = Arc::new(services);
    let mapping_storage = match mapping_error {
        Some(error) => Err(error),
        None => Ok(Arc::clone(&store)),
    };
    let binding = DaemonReadBinding::with_repositories(
        Arc::clone(&scope),
        scheduler,
        ReadServices::default(),
        leases,
        vec![(ProtocolText::try_from(LABEL.to_owned()).unwrap(), admission)],
    )
    .unwrap()
    .with_preview_mapping_storage(mapping_storage);
    let binding = if run_host { binding.with_agent_runs(Arc::clone(&services)) } else { binding };
    let server = Arc::new(
        RemoteServer::new(
            binding,
            AuthSecret::from_bytes(SECRET),
            RemoteIncarnationId::try_from("agent-daemon-fixture".to_owned()).unwrap(),
            ProtocolText::try_from("fixture".to_owned()).unwrap(),
            TransportLimits::default(),
        )
        .unwrap(),
    );
    let listener = UnixListener::bind(runtime.path().join("gitvane.sock")).unwrap();
    let serving = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let server = Arc::clone(&server);
            tokio::spawn(async move {
                let _ = server.serve_private_stream(stream).await;
            });
        }
    });
    Fixture { repository, runtime, store, scope, services, server: serving }
}

async fn call_remote(fixture: &Fixture, arguments: &[String]) -> serde_json::Value {
    let runtime = fixture.runtime.path().to_path_buf();
    let arguments = arguments.to_vec();
    let output = tokio::task::spawn_blocking(move || {
        Command::new(env!("CARGO_BIN_EXE_gv"))
            .arg("--remote")
            .arg(runtime)
            .args(["--grant", LABEL, "--json", "agent", "run"])
            .args(arguments)
            .output()
    })
    .await
    .unwrap()
    .unwrap();
    serde_json::from_slice(&output.stdout).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn remote_artifact_author_session_and_ownership_reads_are_bounded() {
    let fixture = fixture().await;
    let run_id = AgentRunId::from_bytes([DETAIL_RUN_SEED; 16]);
    let request = AgentRunRequest::new(
        run_id,
        fixture.repository.path.to_str().unwrap().to_owned(),
        RunKind::LocalTask,
        TASK_REF.to_owned(),
        IsolationClass::DirectProcess,
        AgentRunInput::new(BoundedText::new("Run task".to_owned()).unwrap(), Vec::new()).unwrap(),
    )
    .unwrap();
    let started = call_remote(
        &fixture,
        &["start".to_owned(), "--request".to_owned(), serde_json::to_string(&request).unwrap()],
    )
    .await;
    assert_eq!(started["status"], "success");
    let running: AgentRun = serde_json::from_value(started["result"].clone()).unwrap();
    let history = workspace_runtime::agent_history::AgentHistoryService::new(
        Arc::clone(&fixture.store),
        fixture.repository.temp.path().join("data"),
    );
    let artifact = history
        .record_artifact(
            run_id,
            None,
            DETAIL_ARTIFACT_KIND.to_owned(),
            DETAIL_ARTIFACT_BYTES.to_vec(),
            running.created_at_ms,
        )
        .await
        .unwrap();
    let chunk = call_remote(
        &fixture,
        &[
            "artifact".to_owned(),
            run_id.to_hex(),
            artifact.id.clone(),
            "--max-bytes".to_owned(),
            DETAIL_ARTIFACT_BYTES.len().to_string(),
        ],
    )
    .await;
    assert_eq!(chunk["status"], "success");
    assert_eq!(chunk["command"], "agent.run.artifact");
    assert_eq!(chunk["result"]["bytes"], serde_json::json!(DETAIL_ARTIFACT_BYTES));
    let oversized = call_remote(
        &fixture,
        &[
            "artifact".to_owned(),
            run_id.to_hex(),
            artifact.id,
            "--max-bytes".to_owned(),
            (workspace_runtime::agent_runs::AGENT_ARTIFACT_CHUNK_BYTES + 1).to_string(),
        ],
    )
    .await;
    assert_eq!(oversized["code"], "agent_history_invalid_request");
    let author = call_remote(&fixture, &["author".to_owned(), run_id.to_hex()]).await;
    assert_eq!(author["code"], "agent_run_invalid_request");
    let session = call_remote(&fixture, &["session".to_owned(), run_id.to_hex()]).await;
    assert_eq!(session["code"], "agent_run_isolation_unavailable");
    let owners = call_remote(&fixture, &["owners".to_owned()]).await;
    assert_eq!(owners["status"], "success");
    let page: OwnershipPage = serde_json::from_value(owners["result"].clone()).unwrap();
    let OwnershipPage::AvailablePage { rows, .. } = page else {
        panic!("expected available ownership page");
    };
    assert!(!rows.is_empty());
    let cursor = rows[0].path_cursor.clone();
    let field = call_remote(
        &fixture,
        &[
            "owner-field".to_owned(),
            "--cursor".to_owned(),
            cursor,
            "--field".to_owned(),
            "path".to_owned(),
        ],
    )
    .await;
    let result: OwnershipFieldResult = serde_json::from_value(field["result"].clone()).unwrap();
    assert!(matches!(result, OwnershipFieldResult::Available { chunk, .. } if !chunk.is_empty()));
    let invalid = call_remote(
        &fixture,
        &[
            "owner-field".to_owned(),
            "--cursor".to_owned(),
            "invalid".to_owned(),
            "--field".to_owned(),
            "path".to_owned(),
        ],
    )
    .await;
    assert_eq!(invalid["code"], "validation");
    let current = fixture.services.get(run_id).await.unwrap();
    fixture.services.cancel(run_id, current.revision).await.unwrap();
    fixture.server.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn remote_detail_pages_steps_and_artifacts_and_refuses_without_a_run_host() {
    let fixture = fixture().await;
    let run_id = AgentRunId::from_bytes([DETAIL_RUN_SEED; 16]);
    let request = AgentRunRequest::new(
        run_id,
        fixture.repository.path.to_str().unwrap().to_owned(),
        RunKind::LocalTask,
        TASK_REF.to_owned(),
        IsolationClass::DirectProcess,
        AgentRunInput::new(BoundedText::new("Run task".to_owned()).unwrap(), Vec::new()).unwrap(),
    )
    .unwrap();
    let started = call_remote(
        &fixture,
        &["start".to_owned(), "--request".to_owned(), serde_json::to_string(&request).unwrap()],
    )
    .await;
    assert_eq!(started["status"], "success");
    let running: AgentRun = serde_json::from_value(started["result"].clone()).unwrap();
    let history = workspace_runtime::agent_history::AgentHistoryService::new(
        Arc::clone(&fixture.store),
        fixture.repository.temp.path().join("data"),
    );
    for _ in 0..DETAIL_ARTIFACT_COUNT {
        history
            .record_artifact(
                run_id,
                None,
                DETAIL_ARTIFACT_KIND.to_owned(),
                DETAIL_ARTIFACT_BYTES.to_vec(),
                running.created_at_ms,
            )
            .await
            .unwrap();
    }
    let first = call_remote(
        &fixture,
        &[
            "detail".to_owned(),
            run_id.to_hex(),
            "--limit".to_owned(),
            DETAIL_PAGE_LIMIT.to_string(),
        ],
    )
    .await;
    assert_eq!(first["status"], "success");
    assert_eq!(first["command"], "agent.run.detail");
    let detail: AgentRunDetail = serde_json::from_value(first["result"].clone()).unwrap();
    assert_eq!(detail.run.run_id, run_id);
    assert_eq!(detail.steps.len(), DETAIL_PAGE_LIMIT as usize);
    assert_eq!(detail.artifacts.len(), DETAIL_PAGE_LIMIT as usize);
    let cursor = detail.next_artifact_id.unwrap();
    let second = call_remote(
        &fixture,
        &[
            "detail".to_owned(),
            run_id.to_hex(),
            "--after-artifact-id".to_owned(),
            cursor.clone(),
            "--limit".to_owned(),
            DETAIL_PAGE_LIMIT.to_string(),
        ],
    )
    .await;
    assert_eq!(second["status"], "success");
    let detail: AgentRunDetail = serde_json::from_value(second["result"].clone()).unwrap();
    assert_eq!(detail.artifacts.len(), DETAIL_PAGE_LIMIT as usize);
    assert_ne!(detail.artifacts[0].id, cursor);
    let current = fixture.services.get(run_id).await.unwrap();
    fixture.services.cancel(run_id, current.revision).await.unwrap();
    fixture.server.abort();

    let without_runtime = fixture_with_options(None, false).await;
    let refused = call_remote(&without_runtime, &["detail".to_owned(), run_id.to_hex()]).await;
    assert_eq!(refused["code"], "agent_run_isolation_unavailable");
    assert_eq!(refused["class"], "refused");
    without_runtime.server.abort();
}

async fn call_bare(fixture: &Fixture, arguments: &[String]) -> serde_json::Value {
    let repository = fixture.repository.path.clone();
    let runtime_base = fixture.runtime.path().parent().unwrap().to_path_buf();
    let arguments = arguments.to_vec();
    let output = tokio::task::spawn_blocking(move || {
        let mut command = Command::new(env!("CARGO_BIN_EXE_gv"));
        command
            .arg("--repo")
            .arg(repository)
            .args(["--json", "agent", "run"])
            .args(arguments)
            .env("GITVANE_DAEMON_RUNTIME_BASE", runtime_base)
            .env_remove("GITVANE_DAEMON_RUNTIME_DIR");
        command.output()
    })
    .await
    .unwrap()
    .unwrap();
    assert!(
        output.status.success(),
        "stdout: {} stderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn daemon_preview_mapping_read_returns_a_typed_unavailable_session() {
    let fixture = fixture().await;
    let runtime = fixture.runtime.path().to_path_buf();
    let output = tokio::task::spawn_blocking(move || {
        Command::new(env!("CARGO_BIN_EXE_gv"))
            .args([
                "--remote",
                runtime.to_str().expect("runtime path"),
                "--grant",
                LABEL,
                "preview",
                "mapping",
                "--json",
            ])
            .output()
            .expect("remote preview CLI")
    })
    .await
    .expect("remote preview join");
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());
    let result: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("remote preview response");
    assert_eq!(result["result"], serde_json::json!({"kind": "unavailable", "value": "session"}));
    fixture.server.abort();
}

#[tokio::test]
async fn preview_mapping_after_repository_grant_loses_scope_is_remote_authorization_unavailable() {
    let fixture = fixture().await;
    let runtime = fixture.runtime.path().to_str().expect("remote runtime path");
    let cli = Cli::parse_from(["gv", "--remote", runtime, "--grant", LABEL, "preview", "mapping"]);
    let target = gitvane_cli::target::Target::open(&cli.global).await.expect("remote target");
    let identity =
        repository_identity_from_directory(&fixture.repository.path).expect("repository identity");
    assert!(fixture.scope.remove(&identity).expect("remove repository grant").is_some());
    assert_eq!(
        target.preview_mapping().await.expect("preview mapping"),
        shared_types::preview::PreviewMappingOutcome::Unavailable(
            shared_types::preview::PreviewMappingUnavailable::RemoteAuthorization
        )
    );
    target.close().await.expect("remote close");
    fixture.server.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn remote_target_checks_path_existence_in_the_granted_repository() {
    let fixture = fixture().await;
    let directory = "tracked-directory";
    let nested = format!("{directory}/nested.txt");
    let empty_directory = "empty-directory";
    std::fs::create_dir(fixture.repository.path.join(directory)).expect("tracked directory");
    std::fs::create_dir(fixture.repository.path.join(empty_directory)).expect("empty directory");
    std::fs::write(fixture.repository.path.join(&nested), "nested\n").expect("tracked file");
    let mut index = fixture.repository.repo.index().expect("repository index");
    index.add_path(std::path::Path::new(&nested)).expect("stage nested file");
    index.write().expect("write index");
    let tree = fixture
        .repository
        .repo
        .find_tree(index.write_tree().expect("index tree"))
        .expect("tracked tree");
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).expect("signature");
    let parent = fixture.repository.repo.find_commit(fixture.repository.head).expect("parent");
    fixture
        .repository
        .repo
        .commit(Some("HEAD"), &signature, &signature, "nested", &tree, &[&parent])
        .expect("nested commit");
    let runtime = fixture.runtime.path().to_str().expect("remote runtime path");
    let cli = Cli::parse_from(["gv", "--remote", runtime, "--grant", LABEL, "diff"]);
    let target = gitvane_cli::target::Target::open(&cli.global).await.expect("remote target");
    assert!(target.path_exists("tracked.txt").await.expect("remote tracked path"));
    assert!(target.path_exists(directory).await.expect("remote tracked directory"));
    assert!(target.path_exists(empty_directory).await.expect("remote empty directory"));
    assert!(!target.path_exists("missing.txt").await.expect("remote missing path"));
    target.close().await.expect("remote close");
    let runtime = fixture.runtime.path().to_path_buf();
    std::fs::write(fixture.repository.path.join(common::TRACKED), "changed\n")
        .expect("updated tracked file");
    let mut index = fixture.repository.repo.index().expect("repository index");
    index.add_path(std::path::Path::new(common::TRACKED)).expect("stage tracked file");
    index.write().expect("write index");
    let tree = fixture
        .repository
        .repo
        .find_tree(index.write_tree().expect("index tree"))
        .expect("updated tree");
    let signature = git2::Signature::now(common::AUTHOR, common::EMAIL).expect("signature");
    let head = fixture.repository.repo.head().expect("current head").target().expect("head oid");
    let parent = fixture.repository.repo.find_commit(head).expect("parent");
    let old_revision = parent.id().to_string();
    let new_revision = fixture
        .repository
        .repo
        .commit(Some("HEAD"), &signature, &signature, "update tracked", &tree, &[&parent])
        .expect("updated commit")
        .to_string();
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args(["--remote", runtime.to_str().expect("remote runtime path"), "--grant", LABEL])
        .args(["--json", "diff", &old_revision, &new_revision])
        .output()
        .expect("remote diff CLI");
    assert_eq!(output.status.code(), Some(0), "{}", String::from_utf8_lossy(&output.stdout));
    let reply: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("remote diff reply");
    common::assert_success(&reply, "diff", "diff");
    let files = reply["result"]["data"].as_array().expect("diff files");
    assert_eq!(files.len(), 1);
    assert_eq!(files[0]["newPath"], common::TRACKED);
    fixture.server.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn remote_diff_treats_a_blob_tag_range_token_as_a_path() {
    let fixture = fixture().await;
    let path = "blobtag..HEAD";
    let blob = fixture.repository.repo.blob(b"blob").expect("blob object");
    let object = fixture.repository.repo.find_object(blob, None).expect("blob lookup");
    fixture.repository.repo.tag_lightweight("blobtag", &object, false).expect("blob tag");
    std::fs::write(fixture.repository.path.join(path), "before\n").expect("path file");
    let mut index = fixture.repository.repo.index().expect("repository index");
    index.add_path(std::path::Path::new(path)).expect("stage path");
    index.write().expect("write index");
    std::fs::write(fixture.repository.path.join(path), "after\n").expect("changed path");

    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args([
            "--remote",
            fixture.runtime.path().to_str().expect("runtime path"),
            "--grant",
            LABEL,
        ])
        .args(["--json", "diff", path])
        .output()
        .expect("remote diff CLI");
    assert_eq!(output.status.code(), Some(0), "{}", String::from_utf8_lossy(&output.stdout));
    let reply: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("remote diff reply");
    common::assert_success(&reply, "diff", "diffFile");
    assert_eq!(reply["result"]["data"]["newPath"], path);
    fixture.server.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn remote_diff_rejects_a_path_below_a_regular_file() {
    let fixture = fixture().await;
    let argument = format!("{}/missing.txt", common::TRACKED);
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args([
            "--remote",
            fixture.runtime.path().to_str().expect("runtime path"),
            "--grant",
            LABEL,
        ])
        .args(["--json", "diff", &argument])
        .output()
        .expect("remote diff CLI");
    assert_eq!(output.status.code(), Some(2));
    let reply: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("remote diff reply");
    common::assert_failure(&reply, "validation", "invalid_input");
    let message = reply["message"].as_str().expect("error message");
    assert!(message.contains(&argument), "{message}");
    assert!(message.contains("--range <old>..<new>"), "{message}");
    fixture.server.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn remote_diff_rejects_a_missing_path_below_a_symlink() {
    let fixture = fixture().await;
    let link = "broken-link";
    symlink("absent-target", fixture.repository.path.join(link)).expect("broken symlink");
    let argument = format!("{link}/missing.txt");
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args([
            "--remote",
            fixture.runtime.path().to_str().expect("runtime path"),
            "--grant",
            LABEL,
        ])
        .args(["--json", "diff", &argument])
        .output()
        .expect("remote diff CLI");
    assert_eq!(output.status.code(), Some(2));
    let reply: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("remote diff reply");
    common::assert_failure(&reply, "validation", "invalid_input");
    let message = reply["message"].as_str().expect("error message");
    assert!(message.contains(&argument), "{message}");
    assert!(message.contains("--range <old>..<new>"), "{message}");
    fixture.server.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn remote_diff_rejects_a_trailing_slash_on_a_file() {
    let fixture = fixture().await;
    let argument = format!("{}/", common::TRACKED);
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args([
            "--remote",
            fixture.runtime.path().to_str().expect("runtime path"),
            "--grant",
            LABEL,
        ])
        .args(["--json", "diff", &argument])
        .output()
        .expect("remote diff CLI");
    assert_eq!(output.status.code(), Some(2));
    let reply: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("remote diff reply");
    common::assert_failure(&reply, "validation", "invalid_input");
    let message = reply["message"].as_str().expect("error message");
    assert!(message.contains(&argument), "{message}");
    assert!(message.contains("--range <old>..<new>"), "{message}");
    fixture.server.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn remote_diff_accepts_an_untracked_broken_symlink_filter() {
    let fixture = fixture().await;
    let link = "broken-link";
    symlink("absent-target", fixture.repository.path.join(link)).expect("broken symlink");
    let output = Command::new(env!("CARGO_BIN_EXE_gv"))
        .args([
            "--remote",
            fixture.runtime.path().to_str().expect("runtime path"),
            "--grant",
            LABEL,
        ])
        .args(["--json", "diff", "--name-only", "--include-untracked", link])
        .output()
        .expect("remote diff CLI");
    assert_eq!(output.status.code(), Some(0), "{}", String::from_utf8_lossy(&output.stdout));
    let reply: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("remote diff reply");
    common::assert_success(&reply, "diff", "diffFiles");
    let files = reply["result"]["data"].as_array().expect("diff files");
    assert_eq!(files.len(), 1);
    assert_eq!(files[0]["newPath"], link);
    fixture.server.abort();
}

#[cfg(target_os = "macos")]
#[tokio::test(flavor = "multi_thread")]
async fn remote_diff_accepts_path_hidden_from_client_filesystem() {
    let fixture = fixture().await;
    let profile = format!(
        "(version 1) (allow default) (deny file-read* (subpath \"{}\"))",
        fixture.repository.path.display()
    );
    let denied = Command::new("/usr/bin/sandbox-exec")
        .args(["-p", &profile, "/bin/test", "-e"])
        .arg(fixture.repository.path.join(common::TRACKED))
        .output()
        .expect("sandboxed path probe");
    assert!(!denied.status.success());
    let output = Command::new("/usr/bin/sandbox-exec")
        .args(["-p", &profile, env!("CARGO_BIN_EXE_gv"), "--remote"])
        .arg(fixture.runtime.path())
        .args(["--grant", LABEL, "--json", "diff", common::TRACKED])
        .output()
        .expect("sandboxed remote diff");
    assert_eq!(output.status.code(), Some(0), "{}", String::from_utf8_lossy(&output.stderr));
    let reply: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    common::assert_success(&reply, "diff", "diff");
    assert_eq!(reply["result"]["data"], serde_json::json!([]));
    fixture.server.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn daemon_preview_mapping_refused_authorization_is_typed_unavailable() {
    let fixture = fixture().await;
    std::fs::write(fixture.runtime.path().join("token"), [88; 32])
        .expect("replace local client token");
    let runtime = fixture.runtime.path().to_path_buf();
    let output = tokio::task::spawn_blocking(move || {
        Command::new(env!("CARGO_BIN_EXE_gv"))
            .arg("--remote")
            .arg(runtime)
            .args(["--grant", LABEL, "preview", "mapping", "--json"])
            .output()
            .expect("remote preview CLI")
    })
    .await
    .expect("remote preview join");
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stderr.is_empty());
    let result: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("remote preview response");
    assert_eq!(
        result["result"],
        serde_json::json!({"kind": "unavailable", "value": "remoteAuthorization"})
    );
    fixture.server.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn daemon_preview_mapping_storage_failure_keeps_its_typed_error_in_gv() {
    let fixture = fixture_with_mapping_error(Some(shared_errors::Error::Store {
        operation: "open_preview_store",
        table: "preview".to_owned(),
        detail: "initialization failed".to_owned(),
    }))
    .await;
    let runtime = fixture.runtime.path().to_path_buf();
    let output = tokio::task::spawn_blocking(move || {
        Command::new(env!("CARGO_BIN_EXE_gv"))
            .arg("--remote")
            .arg(runtime)
            .args(["--grant", LABEL, "preview", "mapping", "--json"])
            .output()
            .expect("remote preview CLI")
    })
    .await
    .expect("remote preview join");
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stderr.is_empty());
    let reply: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("remote preview failure");
    assert_eq!(reply["code"], "store");
    assert_eq!(reply["class"], "internal");
    fixture.server.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn discovery_skips_unrelated_invalid_candidates() {
    let fixture = fixture().await;
    let runtime_base = fixture.runtime.path().parent().unwrap();
    let invalid_directory = runtime_base.join("gv-invalid-directory");
    std::fs::create_dir(&invalid_directory).unwrap();
    std::fs::set_permissions(&invalid_directory, std::fs::Permissions::from_mode(0o755)).unwrap();
    let invalid_token = runtime_base.join("gv-invalid-token");
    std::fs::create_dir(&invalid_token).unwrap();
    std::fs::set_permissions(&invalid_token, std::fs::Permissions::from_mode(PRIVATE_RUNTIME_MODE))
        .unwrap();
    symlink(fixture.runtime.path().join("gitvane.sock"), invalid_token.join("gitvane.sock"))
        .unwrap();
    std::fs::write(invalid_token.join("token"), b"invalid").unwrap();
    let invalid_handshake = runtime_base.join("gv-invalid-handshake");
    std::fs::create_dir(&invalid_handshake).unwrap();
    std::fs::set_permissions(
        &invalid_handshake,
        std::fs::Permissions::from_mode(PRIVATE_RUNTIME_MODE),
    )
    .unwrap();
    symlink(fixture.runtime.path().join("gitvane.sock"), invalid_handshake.join("gitvane.sock"))
        .unwrap();
    std::fs::write(invalid_handshake.join("token"), [SECRET[0] + 1; SECRET.len()]).unwrap();
    let listed = call_bare(&fixture, &["list".to_owned()]).await;
    assert_eq!(listed["status"], "success");
    assert_eq!(listed["result"]["rows"].as_array().unwrap().len(), 0);
    fixture.server.abort();
}

#[tokio::test(flavor = "multi_thread")]
async fn daemon_socket_starts_lists_replays_pauses_resumes_and_cancels_cli_run() {
    let fixture = fixture().await;
    let run_id = AgentRunId::from_bytes([RUN_SEED; 16]);
    let request = AgentRunRequest::new(
        run_id,
        fixture.repository.path.to_str().unwrap().to_owned(),
        RunKind::LocalTask,
        TASK_REF.to_owned(),
        IsolationClass::DirectProcess,
        AgentRunInput::new(BoundedText::new("Run task".to_owned()).unwrap(), Vec::new()).unwrap(),
    )
    .unwrap();
    let started = call_bare(
        &fixture,
        &["start".to_owned(), "--request".to_owned(), serde_json::to_string(&request).unwrap()],
    )
    .await;
    let running: AgentRun = serde_json::from_value(started["result"].clone()).unwrap();
    assert_eq!(running.state, RunState::Running);
    assert_eq!(fixture.store.get_agent_run(run_id).await.unwrap().run, running);
    let shown = call_bare(&fixture, &["show".to_owned(), run_id.to_hex()]).await;
    assert_eq!(shown["result"]["runId"], run_id.to_hex());
    let listed = call_bare(&fixture, &["list".to_owned()]).await;
    assert_eq!(listed["result"]["rows"].as_array().unwrap().len(), 1);
    let replayed = call_bare(&fixture, &["replay".to_owned()]).await;
    assert!(!replayed["result"]["events"].as_array().unwrap().is_empty());
    let stale_fence = fixture.store.get_agent_run(run_id).await.unwrap().lease_fence.unwrap();
    let paused = call_bare(
        &fixture,
        &[
            "pause".to_owned(),
            run_id.to_hex(),
            "--revision".to_owned(),
            running.revision.to_string(),
        ],
    )
    .await;
    let paused: AgentRun = serde_json::from_value(paused["result"].clone()).unwrap();
    assert_eq!(paused.state, RunState::Paused);
    fixture.services.read_validated_output(run_id).await.unwrap();
    assert!(!fixture.store.agent_run_has_unread_output(run_id).await.unwrap());
    let resumed = call_bare(
        &fixture,
        &[
            "resume".to_owned(),
            run_id.to_hex(),
            "--revision".to_owned(),
            paused.revision.to_string(),
        ],
    )
    .await;
    let resumed: AgentRun = serde_json::from_value(resumed["result"].clone()).unwrap();
    assert_eq!(resumed.state, RunState::Running);
    let next_fence = fixture.store.get_agent_run(run_id).await.unwrap().lease_fence.unwrap();
    assert_ne!(stale_fence, next_fence);
    let cli = Cli::try_parse_from([
        "gv",
        "--remote",
        fixture.runtime.path().to_str().unwrap(),
        "--grant",
        LABEL,
        "agent",
        "run",
        "show",
        &run_id.to_hex(),
    ])
    .unwrap();
    let target = gitvane_cli::Target::open(&cli.global).await.unwrap();
    let stale = target
        .agent_run(AgentRunOperation::Cancel {
            run_id,
            revision: resumed.revision,
            expected_fence: Some(stale_fence),
        })
        .await
        .unwrap_err();
    assert_eq!(stale.code(), "agent_run_lease_fenced");
    let cancelled = call_bare(
        &fixture,
        &[
            "cancel".to_owned(),
            run_id.to_hex(),
            "--revision".to_owned(),
            resumed.revision.to_string(),
        ],
    )
    .await;
    let cancelled: AgentRun = serde_json::from_value(cancelled["result"].clone()).unwrap();
    assert_eq!(cancelled.state, RunState::Cancelled);
    fixture.server.abort();
}

#[tokio::test]
async fn daemon_refuses_to_control_gui_owned_run() {
    let fixture = fixture().await;
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(&fixture.repository.path).unwrap(),
            &fixture.repository.path,
            GrantSource::UserDialog,
        )
        .unwrap();
    let leases = Arc::new(
        LeaseService::new(DEFAULT_RUN_CAPACITY, Arc::new(SystemLeaseClock::default())).unwrap(),
    );
    let gui = RunServices::new(
        scope,
        Arc::clone(&fixture.store),
        GitScheduler::new(Default::default()).unwrap(),
        Arc::clone(&leases),
        DEFAULT_RUN_CAPACITY,
        launch(),
    )
    .unwrap()
    .with_runner_for_test(Arc::new(DirectProcessRunner::new(leases, Arc::clone(&fixture.store))));
    gui.reconcile().await.unwrap();
    let run_id = AgentRunId::from_bytes([GUI_RUN_SEED; 16]);
    let request = AgentRunRequest::new(
        run_id,
        fixture.repository.path.to_str().unwrap().to_owned(),
        RunKind::LocalTask,
        TASK_REF.to_owned(),
        IsolationClass::DirectProcess,
        AgentRunInput::new(BoundedText::new("Run task".to_owned()).unwrap(), Vec::new()).unwrap(),
    )
    .unwrap();
    let running = gui.submit_external(request).await.unwrap();
    let cli = Cli::try_parse_from([
        "gv",
        "--remote",
        fixture.runtime.path().to_str().unwrap(),
        "--grant",
        LABEL,
        "agent",
        "run",
        "pause",
        &run_id.to_hex(),
        "--revision",
        &running.revision.to_string(),
    ])
    .unwrap();
    let refusal = commands::run(cli.command, &cli.global).await.unwrap_err();
    assert_eq!(refusal.code(), "agent_run_lease_occupied");
    assert_eq!(fixture.store.get_agent_run(run_id).await.unwrap().run, running);
    gui.cancel(run_id, running.revision).await.unwrap();
    fixture.server.abort();
}

#[tokio::test]
async fn daemon_rejects_run_start_outside_the_authenticated_grant() {
    let fixture = fixture().await;
    let foreign = common::repository();
    let request = AgentRunRequest::new(
        AgentRunId::from_bytes([FOREIGN_RUN_SEED; 16]),
        foreign.path.to_str().unwrap().to_owned(),
        RunKind::LocalTask,
        TASK_REF.to_owned(),
        IsolationClass::DirectProcess,
        AgentRunInput::new(BoundedText::new("Run task".to_owned()).unwrap(), Vec::new()).unwrap(),
    )
    .unwrap();
    let arguments = vec![
        "gv".to_owned(),
        "--remote".to_owned(),
        fixture.runtime.path().display().to_string(),
        "--grant".to_owned(),
        LABEL.to_owned(),
        "agent".to_owned(),
        "run".to_owned(),
        "start".to_owned(),
        "--request".to_owned(),
        serde_json::to_string(&request).unwrap(),
    ];
    let cli = Cli::try_parse_from(arguments).unwrap();
    let refusal = commands::run(cli.command, &cli.global).await.unwrap_err();
    assert_eq!(refusal.code(), "repository_not_in_session");
    assert!(matches!(
        fixture.store.get_agent_run(request.run_id).await,
        Err(shared_errors::Error::AgentRun {
            reason: shared_errors::AgentRunError::NotFound { .. }
        })
    ));
    fixture.server.abort();
}
