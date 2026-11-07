#![cfg(unix)]
#[path = "process/bus_receipts.rs"]
mod bus_receipts;
#[path = "../../workspace-runtime/tests/support/installed_guest_image.rs"]
mod installed_guest_image;
#[path = "process/merge_recovery.rs"]
mod merge_recovery;
#[path = "process/profile_writers.rs"]
mod profile_writers;
use clap::Parser;
use daemon_binding::{RepositoryOperation, RepositoryResult};
use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use futures_util::{SinkExt, StreamExt};
use gitvane_cli::{
    Cli, commands,
    reply::{Failure, Reply},
};
use providers_remote::{AuthSecret, HostSshAgent, RemoteClient, TransportLimits};
use shared_types::account_registry::{
    AccountCredentialReference, AccountId, AccountProfile, AccountToolKind,
};
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, AgentRunInput, AgentRunOutput, AgentRunRequest, BoundedText,
    IsolationClass, RunKind, RunState,
};
use shared_types::remote_codec::encode_hello;
use shared_types::remote_events::{InvalidationKind, InvalidationOrder};
use shared_types::remote_protocol::{
    ClientHello, HandshakeNonce, ProtocolText, REMOTE_PROTOCOL_VERSION, RpcResponse,
};
use shared_types::repository_settings::RepositorySettingsOperation;
use std::fs::OpenOptions;
use std::io::{BufRead, BufReader, Read};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt, symlink};
use std::os::unix::net::UnixListener;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;
use tokio::net::UnixStream;
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};
use workspace_runtime::agent_run_remote::AgentRunOperation;
use workspace_runtime::reads::{ReadOperation, ReadResult};

const TOKEN: [u8; 32] = [71; 32];
const DEADLINE: Duration = Duration::from_secs(15);
const POLL: Duration = Duration::from_millis(10);
const LOG_ABBREV: i32 = 12;
const CONNECTION_FAILURE: &str = "GitVane daemon connection failed";
const REPLY_SUCCESS: &str = "success";
const REPLY_FAILURE: &str = "failure";
const RUN_HOST_STARTING_CODE: &str = "agent_run_host_starting";
const RESOURCE_DIRECTORY_ENV: &str = "GITVANE_RESOURCE_DIR";
const RESOURCE_DIRECTORY: &str = "resources";
const MIN_RESOURCE_OVERRIDES: usize = 1;
const HOST_AGENT_SOCKET_MODE: u32 = 0o600;
const DAEMON_RUN_SEED: u8 = 91;
const FENCED_RUN_SEED: u8 = 92;
const FENCED_CODE: &str = "agent_run_lease_fenced";
const TEST_DIRECT_RUNNER_ENVIRONMENT: &str = "GITVANE_TEST_DIRECT_AGENT_RUNNER";
const TEST_DIRECT_RUNNER_ENABLED: &str = "1";
const LOCAL_TASK_REFS_ENVIRONMENT: &str = "GITVANE_AGENT_LOCAL_TASK_REFS";
const TASK_REF: &str = "daemon-fixture";
const SHELL_PROGRAM: &str = "/bin/sh";
const SHELL_SCRIPT: &str = "read -r task || :; printf '%s' \"$task\" > guest-started; printf '%s' \"$task\"; trap 'exit 0' TERM; while :; do /bin/sleep 1; done";
const GUEST_MARKER_FILE: &str = "guest-started";
const TASK_INPUT: &str = "Wait for cancellation";
const LIFECYCLE_DEADLINE: Duration = Duration::from_secs(60);
const APP_DATA_DIRECTORY_ENVIRONMENT: &str = "GITVANE_DATA_DIR";
const EMPTY_APP_DATA_ERROR: &str = "GITVANE_DATA_DIR must not be empty";
const BUSY_ACCOUNT_ID: &str = "0f7a1c2d-3b4e-4f5a-8b9c-0d1e2f3a4b5c";
const BUSY_ACCOUNT_TIMESTAMP: i64 = 1_757_000_000;
const BUSY_ACCOUNT_CONCURRENCY: usize = 1;
const MIGRATION_LOCK_SUFFIX: &str = "-migration.lock";
const MIGRATION_APP_DATA_DIRECTORY_MODE: u32 = 0o700;
const MIGRATION_LOCK_FILE_MODE: u32 = 0o600;
const FIXTURE_AUTHOR_NAME: &str = "Fixture";
const FIXTURE_AUTHOR_EMAIL: &str = "fixture@example.test";
const DEFAULT_CODEX_CLI: &[u8] = b"#!/bin/sh\n: > \"$HOME/uncontrolled-cli-started\"\nexit 0\n";
const DEFAULT_CODEX_CLI_MODE: u32 = 0o755;
const UNCONTROLLED_CLI_MARKER: &str = "uncontrolled-cli-started";
const DEFAULT_PROFILE_MARKER_ENV: &str = "GITVANE_TEST_LOCAL_TASK_PROFILE_MARKER";
const DEFAULT_PROFILE_MARKER_FILE: &str = "test-local-task-profile";
const DEFAULT_GUEST_MARKER_FILE: &str = "test-local-task-guest-profile";
const ABSENT_GUEST_MANIFEST_DIGEST: &str = "absent-guest-image";
struct Running(Child);
impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn setup() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    let root_path = root.path().canonicalize().unwrap();
    std::fs::set_permissions(&root_path, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::create_dir(root_path.join(RESOURCE_DIRECTORY)).unwrap();
    let repo = root_path.join("repository");
    let git = git2::Repository::init(&repo).unwrap();
    let tree = git.index().unwrap().write_tree().unwrap();
    let tree = git.find_tree(tree).unwrap();
    let signature = git2::Signature::now(FIXTURE_AUTHOR_NAME, FIXTURE_AUTHOR_EMAIL).unwrap();
    git.commit(Some("HEAD"), &signature, &signature, "Fixture commit", &tree, &[]).unwrap();
    let mut git_config = git.config().unwrap();
    git_config.set_str("user.name", FIXTURE_AUTHOR_NAME).unwrap();
    git_config.set_str("user.email", FIXTURE_AUTHOR_EMAIL).unwrap();
    let config = serde_json::json!({"version":1,"repositories":[{"label":"Fixture repository","path":repo}]});
    std::fs::write(root_path.join("config.json"), serde_json::to_vec(&config).unwrap()).unwrap();
    std::fs::write(root_path.join("token"), TOKEN).unwrap();
    for name in ["config.json", "token"] {
        std::fs::set_permissions(root_path.join(name), std::fs::Permissions::from_mode(0o600))
            .unwrap();
    }
    root
}
fn spawn(root: &std::path::Path) -> Running {
    spawn_with_agent(root, None)
}
fn spawn_with_agent(root: &Path, agent: Option<&Path>) -> Running {
    Running(daemon_command(root, agent).spawn().unwrap())
}
fn daemon_command(root: &Path, agent: Option<&Path>) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_gitvane-daemon"));
    command
        .arg(root.canonicalize().unwrap())
        .env("HOME", root.canonicalize().unwrap())
        .env_remove("SSH_AUTH_SOCK")
        .env(RESOURCE_DIRECTORY_ENV, root.canonicalize().unwrap().join(RESOURCE_DIRECTORY))
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(agent) = agent {
        command.env("SSH_AUTH_SOCK", agent);
    }
    command
}
#[test]
fn daemon_spawn_overrides_inherited_resource_dir_with_existing_fixture() {
    let root = setup();
    let command = daemon_command(root.path(), None);
    let resource_overrides: Vec<_> = command
        .get_envs()
        .filter(|(name, _)| *name == std::ffi::OsStr::new(RESOURCE_DIRECTORY_ENV))
        .collect();
    assert!(resource_overrides.len() >= MIN_RESOURCE_OVERRIDES);
    assert_eq!(resource_overrides.len(), 1);
    let resources = root.path().canonicalize().unwrap().join(RESOURCE_DIRECTORY);
    assert!(resources.is_dir());
    assert_eq!(resource_overrides[0].1, Some(resources.as_os_str()));
}

#[tokio::test]
async fn repository_settings_operations_persist_in_the_daemon_store() {
    let root = setup();
    let mut daemon = spawn(root.path());
    let stdout = daemon.0.stdout.take().expect("daemon stdout");
    let ready = tokio::task::spawn_blocking(move || {
        let mut line = String::new();
        BufReader::new(stdout).read_line(&mut line).expect("ready line");
        line
    });
    assert_eq!(
        tokio::time::timeout(DEADLINE, ready)
            .await
            .expect("ready timeout")
            .expect("ready join")
            .trim(),
        "GitVane daemon ready"
    );
    let client = RemoteClient::<RepositoryOperation, RepositoryResult>::connect_private_stream(
        UnixStream::connect(root.path().join("gitvane.sock")).await.expect("socket"),
        &AuthSecret::from_bytes(TOKEN),
        hello(),
        TransportLimits::default(),
    )
    .await
    .expect("client");
    let grants = &client.repository_grants().repositories;
    assert_eq!(grants.len(), 1);
    let grant = grants[0].grant_id.clone();
    let set = client
        .request(
            grant.clone(),
            RepositoryOperation::Settings(RepositorySettingsOperation::SetStructuralMergeEnabled(
                false,
            )),
        )
        .await
        .expect("set response");
    let RpcResponse::Success(set) = set else { panic!("settings set failed: {set:?}") };
    let RepositoryResult::Settings(settings) = set.result else {
        panic!("wrong settings set result")
    };
    assert!(!settings.structural_merge_enabled);
    let show = client
        .request(grant, RepositoryOperation::Settings(RepositorySettingsOperation::Show))
        .await
        .expect("show response");
    let RpcResponse::Success(show) = show else { panic!("settings show failed: {show:?}") };
    let RepositoryResult::Settings(settings) = show.result else {
        panic!("wrong settings show result")
    };
    assert!(!settings.structural_merge_enabled);
}

#[tokio::test]
async fn preview_mapping_read_preserves_data_directory_failure() {
    let root = setup();
    let mut command = daemon_command(root.path(), None);
    command.env(APP_DATA_DIRECTORY_ENVIRONMENT, "");
    let mut daemon = Running(command.spawn().unwrap());
    let stdout = daemon.0.stdout.take().unwrap();
    let ready = tokio::task::spawn_blocking(move || {
        let mut line = String::new();
        BufReader::new(stdout).read_line(&mut line).unwrap();
        line
    });
    assert_eq!(
        tokio::time::timeout(DEADLINE, ready).await.unwrap().unwrap().trim(),
        "GitVane daemon ready"
    );
    let socket = root.path().join("gitvane.sock");
    let client = RemoteClient::<RepositoryOperation, RepositoryResult>::connect_private_stream(
        UnixStream::connect(&socket).await.unwrap(),
        &AuthSecret::from_bytes(TOKEN),
        hello(),
        TransportLimits::default(),
    )
    .await
    .unwrap();
    let catalog = client.repository_grants().clone();
    assert_eq!(catalog.repositories.len(), 1);
    let grant = catalog.repositories[0].grant_id.clone();
    let first = client.request(grant.clone(), RepositoryOperation::PreviewMapping).await.unwrap();
    let RpcResponse::Failure(first) = first else {
        panic!("preview mapping read concealed data directory failure")
    };
    assert!(first.error.message.as_str().contains(EMPTY_APP_DATA_ERROR));
    assert_eq!(first.error.typed.as_ref().and_then(|typed| typed.code().ok()), Some("validation"));
    let second = client.request(grant, RepositoryOperation::PreviewMapping).await.unwrap();
    let RpcResponse::Failure(second) = second else {
        panic!("repeated preview mapping read concealed data directory failure")
    };
    assert_eq!(second.error.typed, first.error.typed);
    assert_eq!(second.error.message, first.error.message);
}

#[tokio::test]
async fn conflict_dispatch_and_agent_run_share_daemon_host_without_vm_resources() {
    let root = setup();
    let mut daemon = spawn(root.path());
    let stdout = daemon.0.stdout.take().unwrap();
    let ready = tokio::task::spawn_blocking(move || {
        let mut line = String::new();
        BufReader::new(stdout).read_line(&mut line).unwrap();
        line
    });
    assert_eq!(
        tokio::time::timeout(DEADLINE, ready).await.unwrap().unwrap().trim(),
        "GitVane daemon ready"
    );
    wait_for_run_host(root.path()).await;
    let cli = Cli::try_parse_from([
        "gv",
        "--remote",
        root.path().to_str().unwrap(),
        "--grant",
        "Fixture repository",
        "agent",
        "conflict",
        "dispatch",
        "missing-operation",
        "feature",
        "account",
        "model",
    ])
    .unwrap();
    let refusal = commands::run(cli.command, &cli.global).await.unwrap_err();
    assert_eq!(refusal.code(), "conflict_agent_refused");
    let list = Cli::try_parse_from([
        "gv",
        "--remote",
        root.path().to_str().unwrap(),
        "--grant",
        "Fixture repository",
        "agent",
        "run",
        "list",
    ])
    .unwrap();
    assert!(commands::run(list.command, &list.global).await.is_ok());
}
fn configure_host_agent(root: &Path) -> UnixListener {
    let home = root.canonicalize().unwrap();
    let directory = home.join(".config/gitvane");
    std::fs::create_dir_all(&directory).unwrap();
    std::fs::set_permissions(home.join(".config"), std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::set_permissions(&directory, std::fs::Permissions::from_mode(0o700)).unwrap();
    let socket = home.join("host-agent.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(HOST_AGENT_SOCKET_MODE))
        .unwrap();
    let config = serde_json::json!({"version":1,"sshAgentSocket":socket});
    let path = directory.join("transport-credentials.json");
    std::fs::write(&path, serde_json::to_vec(&config).unwrap()).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    listener
}
async fn assert_startup_refused(mut daemon: Running, expected: &str) {
    let status = tokio::time::timeout(DEADLINE, async {
        loop {
            if let Some(status) = daemon.0.try_wait().unwrap() {
                break status;
            }
            tokio::time::sleep(POLL).await;
        }
    })
    .await
    .unwrap();
    assert!(!status.success());
    let mut stderr = String::new();
    daemon.0.stderr.take().unwrap().read_to_string(&mut stderr).unwrap();
    assert!(stderr.contains(expected), "{stderr}");
}
#[tokio::test]
async fn configured_agent_without_ssh_auth_sock_refuses_startup() {
    let root = setup();
    let _listener = configure_host_agent(root.path());
    assert_startup_refused(spawn(root.path()), "SSH_AUTH_SOCK is absent or differs").await;
}
#[tokio::test]
async fn configured_agent_with_matching_ssh_auth_sock_starts() {
    let root = setup();
    let _listener = configure_host_agent(root.path());
    let socket = root.path().canonicalize().unwrap().join("host-agent.sock");
    assert!(HostSshAgent::configured(socket.clone()).is_ok());
    let mut daemon = spawn_with_agent(root.path(), Some(&socket));
    let stdout = daemon.0.stdout.take().unwrap();
    let ready = tokio::task::spawn_blocking(move || {
        let mut line = String::new();
        BufReader::new(stdout).read_line(&mut line).unwrap();
        line
    });
    assert_eq!(
        tokio::time::timeout(DEADLINE, ready).await.unwrap().unwrap().trim(),
        "GitVane daemon ready"
    );
}
#[tokio::test]
async fn configured_agent_with_mismatched_ssh_auth_sock_refuses_startup() {
    let root = setup();
    let _listener = configure_host_agent(root.path());
    let other_socket = root.path().canonicalize().unwrap().join("other-agent.sock");
    let _other_listener = UnixListener::bind(&other_socket).unwrap();
    assert_startup_refused(
        spawn_with_agent(root.path(), Some(&other_socket)),
        "SSH_AUTH_SOCK is absent or differs",
    )
    .await;
}
#[tokio::test]
async fn invalid_host_config_is_refused_before_missing_ssh_auth_sock() {
    let root = setup();
    let _listener = configure_host_agent(root.path());
    let config =
        root.path().canonicalize().unwrap().join(".config/gitvane/transport-credentials.json");
    let invalid = serde_json::json!({
        "version": 2,
        "sshAgentSocket": root.path().canonicalize().unwrap().join("host-agent.sock")
    });
    std::fs::write(config, serde_json::to_vec(&invalid).unwrap()).unwrap();
    assert_startup_refused(
        spawn(root.path()),
        "host transport credential configuration is invalid",
    )
    .await;
}
#[tokio::test]
async fn unsafe_host_config_is_refused_before_missing_ssh_auth_sock() {
    let root = setup();
    let _listener = configure_host_agent(root.path());
    let config =
        root.path().canonicalize().unwrap().join(".config/gitvane/transport-credentials.json");
    std::fs::set_permissions(config, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert_startup_refused(
        spawn(root.path()),
        "daemon configuration or private runtime directory is invalid",
    )
    .await;
}
async fn gv_remote(root: &Path, command: &[&str]) -> serde_json::Value {
    let mut arguments = vec![
        "gv".to_owned(),
        "--remote".to_owned(),
        root.display().to_string(),
        "--grant".to_owned(),
        "Fixture repository".to_owned(),
        "--json".to_owned(),
    ];
    arguments.extend(command.iter().map(|argument| (*argument).to_owned()));
    let cli = Cli::try_parse_from(arguments).unwrap();
    let reply = match Box::pin(commands::run(cli.command, &cli.global)).await {
        Ok(output) => Reply::from_output(&output),
        Err(failure) => Reply::failure(&failure),
    };
    serde_json::from_str(&reply.to_json().unwrap()).unwrap()
}

async fn wait_for_run_host(root: &Path) {
    tokio::time::timeout(DEADLINE, async {
        loop {
            let reply = gv_remote(root, &["agent", "run", "list"]).await;
            if reply["status"] == REPLY_SUCCESS {
                break;
            }
            assert_eq!(reply["status"], REPLY_FAILURE, "{reply}");
            assert_eq!(reply["code"], RUN_HOST_STARTING_CODE, "{reply}");
            tokio::time::sleep(POLL).await;
        }
    })
    .await
    .expect("run host ready timeout");
}

#[tokio::test]
async fn busy_store_recovers_daemon_run_host_through_remote_requests() {
    let root = setup();
    let data = root.path().join("app-data");
    let initial_store = store::open_app_sql_store(&data).expect("initial sql store");
    let (registry, revision) =
        initial_store.load_configured_account_registry_revision().expect("empty account registry");
    assert!(registry.accounts().is_empty());
    let account = AccountProfile {
        id: AccountId::try_from(BUSY_ACCOUNT_ID.to_owned()).expect("account id"),
        tool: AccountToolKind::Codex,
        label: "Busy store fixture".to_owned(),
        credential: AccountCredentialReference::SubscriptionProfile,
        enabled: true,
        concurrency_cap: BUSY_ACCOUNT_CONCURRENCY,
        created_at_unix_seconds: BUSY_ACCOUNT_TIMESTAMP,
        updated_at_unix_seconds: BUSY_ACCOUNT_TIMESTAMP,
    };
    let (registry, _) = initial_store
        .mutate_configured_account_registry(revision, store::AccountRegistryMutation::Add(account))
        .expect("configured account");
    assert_eq!(registry.accounts().len(), 1);
    initial_store.close().await.expect("close initial sql store");
    drop(initial_store);
    let path = store::sql_database_path(&data);
    let mut writer = diesel::SqliteConnection::establish(path.to_str().expect("database path"))
        .expect("writer connection");
    writer.batch_execute("BEGIN IMMEDIATE").expect("writer lock");
    let mut daemon = Running(
        daemon_command(root.path(), None)
            .env(APP_DATA_DIRECTORY_ENVIRONMENT, &data)
            .spawn()
            .expect("daemon process"),
    );
    let stdout = daemon.0.stdout.take().expect("daemon stdout");
    let ready = tokio::task::spawn_blocking(move || {
        let mut line = String::new();
        BufReader::new(stdout).read_line(&mut line).expect("ready line");
        line
    });
    assert_eq!(
        tokio::time::timeout(DEADLINE, ready)
            .await
            .expect("ready timeout")
            .expect("ready task")
            .trim(),
        "GitVane daemon ready"
    );
    tokio::time::timeout(LIFECYCLE_DEADLINE, async {
        loop {
            let reply = gv_remote(root.path(), &["agent", "run", "list"]).await;
            if reply["code"] == "agent_run_host_busy" {
                assert_eq!(reply["status"], "failure", "{reply}");
                break;
            }
            assert_eq!(reply["code"], "agent_run_host_starting", "{reply}");
            tokio::time::sleep(POLL).await;
        }
    })
    .await
    .expect("typed busy state timeout");
    writer.batch_execute("COMMIT").expect("writer release");
    tokio::time::timeout(LIFECYCLE_DEADLINE, async {
        loop {
            let reply = gv_remote(root.path(), &["agent", "run", "list"]).await;
            if reply["status"] == "success" {
                break;
            }
            assert_eq!(reply["code"], "agent_run_host_busy", "{reply}");
            tokio::time::sleep(POLL).await;
        }
    })
    .await
    .expect("run host recovery timeout");
}

#[tokio::test]
async fn migration_lock_busy_recovers_daemon_run_host_through_remote_requests() {
    let root = setup();
    let data = root.path().join("app-data");
    std::fs::create_dir(&data).expect("app data directory");
    std::fs::set_permissions(
        &data,
        std::fs::Permissions::from_mode(MIGRATION_APP_DATA_DIRECTORY_MODE),
    )
    .expect("private app data directory");
    let path = store::sql_database_path(&data);
    let lock_path = store::sidecar_path(&path, MIGRATION_LOCK_SUFFIX);
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .mode(MIGRATION_LOCK_FILE_MODE)
        .open(&lock_path)
        .expect("migration lock file");
    assert_eq!(unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) }, 0);
    let mut daemon = Running(
        daemon_command(root.path(), None)
            .env(APP_DATA_DIRECTORY_ENVIRONMENT, &data)
            .spawn()
            .expect("daemon process"),
    );
    let stdout = daemon.0.stdout.take().expect("daemon stdout");
    let ready = tokio::task::spawn_blocking(move || {
        let mut line = String::new();
        BufReader::new(stdout).read_line(&mut line).expect("ready line");
        line
    });
    assert_eq!(
        tokio::time::timeout(DEADLINE, ready)
            .await
            .expect("ready timeout")
            .expect("ready task")
            .trim(),
        "GitVane daemon ready"
    );
    tokio::time::timeout(LIFECYCLE_DEADLINE, async {
        loop {
            let reply = gv_remote(root.path(), &["agent", "run", "list"]).await;
            if reply["code"] == "agent_run_host_busy" {
                assert_eq!(reply["status"], "failure", "{reply}");
                break;
            }
            assert_eq!(reply["code"], "agent_run_host_starting", "{reply}");
            tokio::time::sleep(POLL).await;
        }
    })
    .await
    .expect("migration lock busy state timeout");
    drop(lock);
    tokio::time::timeout(LIFECYCLE_DEADLINE, async {
        loop {
            let reply = gv_remote(root.path(), &["agent", "run", "list"]).await;
            if reply["status"] == "success" {
                break;
            }
            assert_eq!(reply["code"], "agent_run_host_busy", "{reply}");
            tokio::time::sleep(POLL).await;
        }
    })
    .await
    .expect("migration lock run host recovery timeout");
}

async fn gv_run(root: &Path, command: &[&str]) -> AgentRun {
    let mut arguments = vec!["agent", "run"];
    arguments.extend_from_slice(command);
    let reply = gv_remote(root, &arguments).await;
    assert_eq!(reply["status"], "success", "{reply}");
    serde_json::from_value(reply["result"].clone()).unwrap()
}

async fn gv_output(root: &Path, run_id: AgentRunId) -> AgentRunOutput {
    let reply = gv_remote(root, &["agent", "run", "output", &run_id.to_hex()]).await;
    assert_eq!(reply["status"], "success", "{reply}");
    serde_json::from_value(reply["result"].clone()).unwrap()
}

async fn remote_run_failure(
    root: &Path,
    operation: AgentRunOperation,
) -> gitvane_cli::reply::Failure {
    let cli = Cli::try_parse_from([
        "gv",
        "--remote",
        root.to_str().unwrap(),
        "--grant",
        "Fixture repository",
        "agent",
        "run",
        "list",
    ])
    .unwrap();
    let target = Box::pin(gitvane_cli::Target::open(&cli.global)).await.unwrap();
    Box::pin(target.agent_run(operation)).await.unwrap_err()
}

#[tokio::test]
async fn daemon_run_start_pause_resume_cancel_rejects_stale_fences_over_remote_protocol() {
    tokio::time::timeout(
        LIFECYCLE_DEADLINE,
        Box::pin(async {
            let root = setup();
            let data = root.path().join("app-data");
            let store = store::open_app_sql_store(&data).unwrap();
            store::put_local_task_launch_override(
                &store,
                &store::LocalTaskLaunchOverride {
                    program: std::path::PathBuf::from(SHELL_PROGRAM),
                    arguments: vec!["-c".to_owned(), SHELL_SCRIPT.to_owned()],
                    environment_allowlist: Vec::new(),
                    guest_program: None,
                    guest_arguments: Vec::new(),
                    guest_environment_names: Vec::new(),
                },
            )
            .unwrap();
            drop(store);
            let mut daemon = Running(
                daemon_command(root.path(), None)
                    .env(APP_DATA_DIRECTORY_ENVIRONMENT, &data)
                    .env(TEST_DIRECT_RUNNER_ENVIRONMENT, TEST_DIRECT_RUNNER_ENABLED)
                    .env(LOCAL_TASK_REFS_ENVIRONMENT, serde_json::to_string(&[TASK_REF]).unwrap())
                    .spawn()
                    .unwrap(),
            );
            let stdout = daemon.0.stdout.take().unwrap();
            let ready = tokio::task::spawn_blocking(move || {
                let mut line = String::new();
                BufReader::new(stdout).read_line(&mut line).unwrap();
                line
            });
            assert_eq!(
                tokio::time::timeout(DEADLINE, ready).await.unwrap().unwrap().trim(),
                "GitVane daemon ready"
            );
            wait_for_run_host(root.path()).await;
            let store = store::open_peer_sql_store(&data).unwrap();
            let run_id = AgentRunId::from_bytes([FENCED_RUN_SEED; 16]);
            let request = AgentRunRequest::new(
                run_id,
                root.path().canonicalize().unwrap().join("repository").to_str().unwrap().to_owned(),
                RunKind::LocalTask,
                TASK_REF.to_owned(),
                IsolationClass::DirectProcess,
                AgentRunInput::new(BoundedText::new(TASK_INPUT.to_owned()).unwrap(), Vec::new())
                    .unwrap(),
            )
            .unwrap();
            let started = gv_run(
                root.path(),
                &["start", "--request", &serde_json::to_string(&request).unwrap()],
            )
            .await;
            assert_eq!(started.run_id, run_id);
            assert_eq!(started.state, RunState::Queued);
            let running = tokio::time::timeout(DEADLINE, async {
                loop {
                    let run = gv_run(root.path(), &["show", &run_id.to_hex()]).await;
                    if run.state == RunState::Running {
                        break run;
                    }
                    assert!(matches!(run.state, RunState::Queued | RunState::Preparing), "{run:?}");
                    tokio::time::sleep(POLL).await;
                }
            })
            .await
            .expect("run launch deadline");
            let marker =
                Path::new(running.worktree_path.as_deref().unwrap()).join(GUEST_MARKER_FILE);
            let guest_input = tokio::time::timeout(DEADLINE, async {
                loop {
                    match std::fs::read(&marker) {
                        Ok(bytes) => break bytes,
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                            tokio::time::sleep(POLL).await;
                        }
                        Err(error) => panic!("guest fixture marker is unreadable: {error}"),
                    }
                }
            })
            .await
            .unwrap();
            assert!(!guest_input.is_empty());
            let first_fence = store.get_agent_run(run_id).await.unwrap().lease_fence.unwrap();

            let paused = gv_run(
                root.path(),
                &["pause", &run_id.to_hex(), "--revision", &running.revision.to_string()],
            )
            .await;
            assert_eq!(paused.state, RunState::Paused);
            let unread_resume = remote_run_failure(
                root.path(),
                AgentRunOperation::Resume {
                    run_id,
                    revision: paused.revision,
                    expected_fence: None,
                },
            )
            .await;
            assert_eq!(unread_resume.code(), "agent_run_output_unread");
            assert!(gv_output(root.path(), run_id).await.text().as_str().contains(TASK_INPUT));
            let resumed = gv_run(
                root.path(),
                &["resume", &run_id.to_hex(), "--revision", &paused.revision.to_string()],
            )
            .await;
            assert_eq!(resumed.state, RunState::Running);
            let second_fence = store.get_agent_run(run_id).await.unwrap().lease_fence.unwrap();
            assert_ne!(second_fence, first_fence);

            let stale_pause = remote_run_failure(
                root.path(),
                AgentRunOperation::Pause {
                    run_id,
                    revision: resumed.revision,
                    expected_fence: Some(first_fence),
                },
            )
            .await;
            assert_eq!(stale_pause.code(), FENCED_CODE);
            let stale_cancel = remote_run_failure(
                root.path(),
                AgentRunOperation::Cancel {
                    run_id,
                    revision: resumed.revision,
                    expected_fence: Some(first_fence),
                },
            )
            .await;
            assert_eq!(stale_cancel.code(), FENCED_CODE);
            let shown = gv_run(root.path(), &["show", &run_id.to_hex()]).await;
            assert_eq!(shown.state, RunState::Running);
            assert_eq!(shown.revision, resumed.revision);

            let paused_again = gv_run(
                root.path(),
                &["pause", &run_id.to_hex(), "--revision", &resumed.revision.to_string()],
            )
            .await;
            assert_eq!(paused_again.state, RunState::Paused);
            let stale_resume = remote_run_failure(
                root.path(),
                AgentRunOperation::Resume {
                    run_id,
                    revision: paused_again.revision,
                    expected_fence: Some(first_fence),
                },
            )
            .await;
            assert_eq!(stale_resume.code(), FENCED_CODE);
            assert!(gv_output(root.path(), run_id).await.text().as_str().contains(TASK_INPUT));
            let resumed_again = gv_run(
                root.path(),
                &["resume", &run_id.to_hex(), "--revision", &paused_again.revision.to_string()],
            )
            .await;
            assert_eq!(resumed_again.state, RunState::Running);
            let third_fence = store.get_agent_run(run_id).await.unwrap().lease_fence.unwrap();
            assert_ne!(third_fence, second_fence);

            let cancelled = gv_run(
                root.path(),
                &["cancel", &run_id.to_hex(), "--revision", &resumed_again.revision.to_string()],
            )
            .await;
            assert_eq!(cancelled.state, RunState::Cancelled);
            drop(daemon);
        }),
    )
    .await
    .expect("daemon run lifecycle deadline");
}

#[tokio::test]
async fn daemon_resolves_installed_guest_default_without_override() {
    let root = setup();
    assert_eq!(daemon_local_task_resolution(root.path(), true).await, "codex");
    assert!(!root.path().join(UNCONTROLLED_CLI_MARKER).exists());
}

#[tokio::test]
async fn daemon_without_guest_image_resolves_typed_refusal() {
    let root = setup();
    assert_eq!(
        daemon_local_task_resolution(root.path(), false).await,
        shared_errors::MicroVmRefusal::MissingGuestImage.to_string()
    );
    assert!(!root.path().join(UNCONTROLLED_CLI_MARKER).exists());
}

async fn daemon_local_task_resolution(root: &Path, install_guest_image: bool) -> String {
    let data = root.join("app-data");
    let resources = root.join(RESOURCE_DIRECTORY);
    let digest = if install_guest_image {
        let digest = installed_guest_image::install(&resources, &data);
        assert_eq!(
            installed_guest_image::locate(&resources, &data, &digest).manifest_digest(),
            digest
        );
        digest
    } else {
        ABSENT_GUEST_MANIFEST_DIGEST.to_owned()
    };
    let store = store::open_app_sql_store(&data).expect("app store");
    assert!(store::load_local_task_launch_override(&store).expect("local task override").is_none());
    drop(store);
    let bin = root.join("bin");
    std::fs::create_dir(&bin).expect("CLI directory");
    let cli = bin.join("codex");
    std::fs::write(&cli, DEFAULT_CODEX_CLI).expect("CLI executable");
    std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(DEFAULT_CODEX_CLI_MODE))
        .expect("CLI permissions");
    let mut paths = vec![bin];
    paths.extend(std::env::split_paths(&std::env::var_os("PATH").expect("parent PATH")));
    let path = std::env::join_paths(paths).expect("daemon PATH");
    let mut command = daemon_command(root, None);
    command
        .env(APP_DATA_DIRECTORY_ENVIRONMENT, &data)
        .env(DEFAULT_PROFILE_MARKER_ENV, "1")
        .env(LOCAL_TASK_REFS_ENVIRONMENT, serde_json::to_string(&[TASK_REF]).expect("refs"))
        .env("PATH", path)
        .env(gitvane_daemon::TEST_GUEST_MANIFEST_DIGEST_ENV, &digest)
        .env_remove("GITVANE_AGENT_RUNNER_PROFILES");
    let mut daemon = Running(command.spawn().expect("daemon process"));
    let stdout = daemon.0.stdout.take().expect("daemon stdout");
    let ready = tokio::task::spawn_blocking(move || {
        let mut line = String::new();
        BufReader::new(stdout).read_line(&mut line).expect("ready line");
        line
    });
    assert_eq!(
        tokio::time::timeout(DEADLINE, ready)
            .await
            .expect("ready timeout")
            .expect("ready task")
            .trim(),
        "GitVane daemon ready"
    );
    wait_for_run_host(root).await;
    let guest_profile = std::fs::read_to_string(data.join(DEFAULT_GUEST_MARKER_FILE))
        .expect("resolved daemon guest profile");
    let expected_guest = if install_guest_image {
        "codex".to_owned()
    } else {
        shared_errors::MicroVmRefusal::MissingLaunchProfile.to_string()
    };
    assert_eq!(guest_profile, expected_guest);
    std::fs::read_to_string(data.join(DEFAULT_PROFILE_MARKER_FILE))
        .expect("resolved daemon local-task launch")
}

#[tokio::test]
async fn daemon_agent_run_start_without_guest_reports_typed_unavailable() {
    let root = setup();
    let data = root.path().join("app-data");
    let mut daemon = daemon_command(root.path(), None)
        .env(APP_DATA_DIRECTORY_ENVIRONMENT, &data)
        .spawn()
        .unwrap();
    let stdout = daemon.stdout.take().unwrap();
    let ready = tokio::task::spawn_blocking(move || {
        let mut line = String::new();
        BufReader::new(stdout).read_line(&mut line).unwrap();
        line
    });
    assert_eq!(
        tokio::time::timeout(DEADLINE, ready).await.unwrap().unwrap().trim(),
        "GitVane daemon ready"
    );
    wait_for_run_host(root.path()).await;
    let absent = Cli::try_parse_from([
        "gv",
        "--remote",
        root.path().to_str().unwrap(),
        "--grant",
        "Fixture repository",
        "agent",
        "run",
        "show",
        "0123456789abcdef0123456789abcdef",
    ])
    .unwrap();
    let missing = commands::run(absent.command, &absent.global).await.unwrap_err();
    assert_eq!(missing.code(), "agent_run_not_found");
    let request = AgentRunRequest::new(
        AgentRunId::from_bytes([DAEMON_RUN_SEED; 16]),
        root.path().join("repository").to_str().unwrap().to_owned(),
        RunKind::Reviewer,
        "daemon-fixture".to_owned(),
        IsolationClass::MicroVm,
        AgentRunInput::new(BoundedText::new("Review".to_owned()).unwrap(), Vec::new()).unwrap(),
    )
    .unwrap();
    let arguments = vec![
        "gv".to_owned(),
        "--remote".to_owned(),
        root.path().display().to_string(),
        "--grant".to_owned(),
        "Fixture repository".to_owned(),
        "agent".to_owned(),
        "run".to_owned(),
        "start".to_owned(),
        "--request".to_owned(),
        serde_json::to_string(&request).unwrap(),
    ];
    let cli = Cli::try_parse_from(arguments).unwrap();
    let failure = commands::run(cli.command, &cli.global).await.unwrap_err();
    assert_eq!(failure.code(), "agent_run_isolation_unavailable");
    let Failure::MicroVmRefused { refusal, .. } = failure else {
        panic!("missing typed microVM refusal");
    };
    assert!(data.exists());
    daemon.kill().unwrap();
    daemon.wait().unwrap();
    let mut stderr = String::new();
    daemon.stderr.take().unwrap().read_to_string(&mut stderr).unwrap();
    let expected = format!("agent run microVM isolation unavailable: {refusal}");
    assert_eq!(stderr.lines().filter(|line| *line == expected.as_str()).count(), 1, "{stderr}");
}

#[tokio::test]
async fn remote_repository_identity_names_its_path_separately() {
    let root = setup();
    let mut daemon = spawn(root.path());
    let stdout = daemon.0.stdout.take().unwrap();
    let ready = tokio::task::spawn_blocking(move || {
        let mut line = String::new();
        BufReader::new(stdout).read_line(&mut line).unwrap();
        line
    });
    assert_eq!(
        tokio::time::timeout(DEADLINE, ready).await.unwrap().unwrap().trim(),
        "GitVane daemon ready"
    );

    let identity = gv_remote(root.path(), &["repo", "identity"]).await;
    assert_eq!(identity["status"], "success", "{identity}");
    assert_eq!(
        identity["result"]["repositoryPath"],
        root.path().join("repository").to_str().unwrap()
    );
    assert!(identity["result"].get("repository").is_none());
    assert!(identity["result"]["commit"].is_object());
}

#[tokio::test]
async fn remote_repository_state_resolves_relative_path_on_daemon() {
    let root = setup();
    let mut daemon = spawn(root.path());
    let stdout = daemon.0.stdout.take().unwrap();
    let ready = tokio::task::spawn_blocking(move || {
        let mut line = String::new();
        BufReader::new(stdout).read_line(&mut line).unwrap();
        line
    });
    assert_eq!(
        tokio::time::timeout(DEADLINE, ready).await.unwrap().unwrap().trim(),
        "GitVane daemon ready"
    );

    let state = gv_remote(root.path(), &["repo", "state", "."]).await;
    assert_eq!(state["status"], "success", "{state}");
    let reads = state["result"].as_array().expect("worktree state reads");
    assert_eq!(reads.len(), 1);
    let repository = root.path().join("repository").canonicalize().expect("repository path");
    assert_eq!(reads[0]["path"], repository.to_str().expect("UTF-8 path"));
    assert!(reads[0]["state"].is_object(), "{state}");
    assert!(reads[0]["error"].is_null());
}

#[tokio::test]
async fn remote_job_controls_name_the_daemon_as_the_unavailable_registry_owner() {
    let root = setup();
    let mut daemon = spawn(root.path());
    let stdout = daemon.0.stdout.take().unwrap();
    let ready = tokio::task::spawn_blocking(move || {
        let mut line = String::new();
        BufReader::new(stdout).read_line(&mut line).unwrap();
        line
    });
    assert_eq!(
        tokio::time::timeout(DEADLINE, ready).await.unwrap().unwrap().trim(),
        "GitVane daemon ready"
    );

    let runtime = root.path().to_str().unwrap();
    for command in ["progress", "cancel"] {
        let cli = Cli::try_parse_from([
            "gv",
            "--remote",
            runtime,
            "--grant",
            "Fixture repository",
            "--json",
            "job",
            command,
            "query",
            "1",
        ])
        .unwrap();
        let failure = commands::run(cli.command, &cli.global).await.expect_err("remote registry");
        let reply: serde_json::Value =
            serde_json::from_str(&Reply::failure(&failure).to_json().unwrap()).unwrap();
        assert_eq!(reply["status"], "failure", "{reply}");
        assert_eq!(reply["code"], "job_not_found");
        assert_eq!(reply["class"], "not_found");
    }
}

#[tokio::test]
async fn remote_index_snapshot_reads_reject_unbound_seed_filters() {
    let root = setup();
    let mut daemon = spawn(root.path());
    let stdout = daemon.0.stdout.take().unwrap();
    let ready = tokio::task::spawn_blocking(move || {
        let mut line = String::new();
        BufReader::new(stdout).read_line(&mut line).unwrap();
        line
    });
    assert_eq!(
        tokio::time::timeout(DEADLINE, ready).await.unwrap().unwrap().trim(),
        "GitVane daemon ready"
    );

    let repository = git2::Repository::open(root.path().join("repository")).unwrap();
    let oid = repository.head().unwrap().target().unwrap().to_string();
    let indexed = gv_remote(root.path(), &["graph", "index-status", "--solo-ref", &oid]).await;
    assert_eq!(indexed["status"], "success", "{indexed}");
    let snapshot = indexed["result"]["snapshot"].as_str().unwrap();
    for command in [
        vec!["graph", "index-progress", snapshot, "--solo-ref", &oid],
        vec!["graph", "range", snapshot, "0", "1", "--hidden-ref", "refs/heads/other"],
        vec!["graph", "position", snapshot, &oid, "--solo-ref", &oid],
    ] {
        let cli = Cli::try_parse_from(
            [
                "gv".to_owned(),
                "--remote".to_owned(),
                root.path().display().to_string(),
                "--grant".to_owned(),
                "Fixture repository".to_owned(),
            ]
            .into_iter()
            .chain(command.into_iter().map(str::to_owned)),
        )
        .unwrap();
        let failure = commands::run(cli.command, &cli.global).await.expect_err("filter refusal");
        assert_eq!(failure.code(), "validation");
        assert_eq!(failure.class(), shared_errors::ErrorClass::InvalidInput);
        assert!(failure.message().contains("--solo-ref or --hidden-ref"));
    }
}

#[tokio::test]
async fn remote_log_graph_and_oneline_use_daemon_git_rendering() {
    let root = setup();
    let repository_path = root.path().join("repository");
    let repository = git2::Repository::open(&repository_path).unwrap();
    repository.config().unwrap().set_i32("core.abbrev", LOG_ABBREV).unwrap();
    let parent = repository.head().unwrap().peel_to_commit().unwrap();
    let tree = parent.tree().unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    repository.commit(Some("HEAD"), &signature, &signature, "second", &tree, &[&parent]).unwrap();
    let mut daemon = spawn(root.path());
    let stdout = daemon.0.stdout.take().unwrap();
    let ready = tokio::task::spawn_blocking(move || {
        let mut line = String::new();
        BufReader::new(stdout).read_line(&mut line).unwrap();
        line
    });
    assert_eq!(
        tokio::time::timeout(DEADLINE, ready).await.unwrap().unwrap().trim(),
        "GitVane daemon ready"
    );
    for flags in [vec!["--oneline"], vec!["--graph"], vec!["--graph", "--oneline"]] {
        let mut arguments = vec![
            "gv".to_owned(),
            "--remote".to_owned(),
            root.path().display().to_string(),
            "--grant".to_owned(),
            "Fixture repository".to_owned(),
            "log".to_owned(),
        ];
        arguments.extend(flags.iter().map(|flag| (*flag).to_owned()));
        let cli = Cli::try_parse_from(arguments).unwrap();
        let output = commands::run(cli.command, &cli.global).await.unwrap();
        let stock = Command::new("git")
            .arg("-C")
            .arg(&repository_path)
            .args(["log", "--no-decorate"])
            .args(&flags)
            .output()
            .unwrap();
        assert!(stock.status.success());
        assert_eq!(output.text.as_bytes(), stock.stdout);
    }
}
#[tokio::test]
async fn gv_remote_fetch_pull_and_push_use_a_bare_filesystem_remote_without_an_agent() {
    let root = setup();
    let repository = git2::Repository::open(root.path().join("repository")).unwrap();
    let branch = repository.head().unwrap().shorthand().unwrap().to_owned();
    let bare_path = root.path().join("bare.git");
    let bare = git2::Repository::init_bare(&bare_path).unwrap();
    repository.remote("origin", bare_path.to_str().unwrap()).unwrap();
    let push_refspec = format!("refs/heads/{branch}:refs/heads/{branch}");
    repository.find_remote("origin").unwrap().push(&[push_refspec.as_str()], None).unwrap();
    let parent =
        bare.find_reference(&format!("refs/heads/{branch}")).unwrap().peel_to_commit().unwrap();
    let tree = parent.tree().unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    let advanced = bare
        .commit(
            Some(&format!("refs/heads/{branch}")),
            &signature,
            &signature,
            "Advance remote",
            &tree,
            &[&parent],
        )
        .unwrap();

    let mut daemon = spawn(root.path());
    let stdout = daemon.0.stdout.take().unwrap();
    let ready = tokio::task::spawn_blocking(move || {
        let mut line = String::new();
        BufReader::new(stdout).read_line(&mut line).unwrap();
        line
    });
    assert_eq!(
        tokio::time::timeout(DEADLINE, ready).await.unwrap().unwrap().trim(),
        "GitVane daemon ready"
    );
    let reply = gv_remote(root.path(), &["fetch", "origin"]).await;
    assert_eq!(reply["status"], "success");
    assert_eq!(reply["command"], "fetch");
    assert_eq!(reply["result"]["operation"], "fetch");
    let updates = reply["result"]["data"]["updates"].as_array().unwrap();
    let expected_updates = bare.references_glob("refs/heads/*").unwrap().count();
    assert!(expected_updates > 0);
    assert_eq!(expected_updates, 1);
    assert_eq!(updates.len(), expected_updates);
    assert_eq!(updates[0]["newOid"], advanced.to_string());
    assert_eq!(
        repository.find_reference(&format!("refs/remotes/origin/{branch}")).unwrap().target(),
        Some(advanced)
    );
    let mut local_branch = repository.find_branch(&branch, git2::BranchType::Local).unwrap();
    local_branch.set_upstream(Some(&format!("origin/{branch}"))).unwrap();
    let pull = gv_remote(root.path(), &["pull", "--policy", "fast-forward-only"]).await;
    assert_eq!(pull["status"], "success");
    assert_eq!(pull["command"], "pull");
    assert_eq!(pull["result"]["operation"], "pull");
    assert_eq!(repository.head().unwrap().target(), Some(advanced));

    let parent = repository.find_commit(advanced).unwrap();
    let tree = parent.tree().unwrap();
    let published = repository
        .commit(Some("HEAD"), &signature, &signature, "Publish local", &tree, &[&parent])
        .unwrap();
    let push = gv_remote(root.path(), &["push", "origin", &branch]).await;
    assert_eq!(push["status"], "success");
    assert_eq!(push["command"], "push");
    assert_eq!(push["result"]["operation"], "pushRefspec");
    assert_eq!(
        bare.find_reference(&format!("refs/heads/{branch}")).unwrap().target(),
        Some(published)
    );
}
#[tokio::test]
async fn gv_remote_stage_normalises_dot_and_dot_slash_pathspecs_like_local() {
    let root = setup();
    let repository_path = root.path().join("repository");
    std::fs::write(repository_path.join("new.txt"), "new\n").unwrap();
    let nested = repository_path.join("nested");
    std::fs::create_dir_all(&nested).unwrap();
    std::fs::write(nested.join("child.txt"), "child\n").unwrap();

    let mut daemon = spawn(root.path());
    let stdout = daemon.0.stdout.take().unwrap();
    let ready = tokio::task::spawn_blocking(move || {
        let mut line = String::new();
        BufReader::new(stdout).read_line(&mut line).unwrap();
        line
    });
    assert_eq!(
        tokio::time::timeout(DEADLINE, ready).await.unwrap().unwrap().trim(),
        "GitVane daemon ready"
    );

    let dotted = gv_remote(root.path(), &["stage", "./new.txt"]).await;
    assert_eq!(dotted["status"], "success", "{dotted}");
    let staged: Vec<&str> = dotted["result"]["paths"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap())
        .collect();
    assert_eq!(staged, ["new.txt"]);

    let whole = gv_remote(root.path(), &["stage", "."]).await;
    assert_eq!(whole["status"], "success", "{whole}");
    let staged: Vec<&str> = whole["result"]["paths"]
        .as_array()
        .unwrap()
        .iter()
        .map(|value| value.as_str().unwrap())
        .collect();
    assert!(staged.contains(&"nested/child.txt"), "{staged:?}");

    let repository = git2::Repository::open(&repository_path).unwrap();
    let mut index = repository.index().unwrap();
    index.read(true).unwrap();
    let indexed: Vec<String> =
        index.iter().map(|entry| String::from_utf8(entry.path).unwrap()).collect();
    assert!(indexed.iter().any(|path| path == "new.txt"), "{indexed:?}");
    assert!(indexed.iter().any(|path| path == "nested/child.txt"), "{indexed:?}");
}
fn hello() -> ClientHello {
    ClientHello {
        protocol_version: REMOTE_PROTOCOL_VERSION,
        client_nonce: HandshakeNonce::try_from("test-process-nonce-1234567".to_owned()).unwrap(),
        client_version: ProtocolText::try_from("test".to_owned()).unwrap(),
    }
}
#[tokio::test]
async fn actual_daemon_reports_failed_connections_and_keeps_serving() {
    let root = setup();
    let mut daemon = spawn(root.path());
    let stdout = daemon.0.stdout.take().unwrap();
    let ready = tokio::task::spawn_blocking(move || {
        let mut line = String::new();
        BufReader::new(stdout).read_line(&mut line).unwrap();
        line
    });
    assert_eq!(
        tokio::time::timeout(DEADLINE, ready).await.unwrap().unwrap().trim(),
        "GitVane daemon ready"
    );
    let socket = root.path().join("gitvane.sock");
    let denied = RemoteClient::<RepositoryOperation, RepositoryResult>::connect_private_stream(
        UnixStream::connect(&socket).await.unwrap(),
        &AuthSecret::from_bytes([72; 32]),
        hello(),
        TransportLimits::default(),
    )
    .await;
    assert!(denied.is_err());
    let stderr = daemon.0.stderr.take().unwrap();
    let diagnostic = tokio::task::spawn_blocking(move || {
        let mut stderr = BufReader::new(stderr);
        let mut diagnostic = String::new();
        stderr.read_line(&mut diagnostic).unwrap();
        diagnostic
    });
    let diagnostic = tokio::time::timeout(DEADLINE, diagnostic).await.unwrap().unwrap();
    assert!(diagnostic.contains(CONNECTION_FAILURE), "{diagnostic}");
    let mut client = RemoteClient::<RepositoryOperation, RepositoryResult>::connect_private_stream(
        UnixStream::connect(&socket).await.unwrap(),
        &AuthSecret::from_bytes(TOKEN),
        hello(),
        TransportLimits::default(),
    )
    .await
    .unwrap();
    let catalog = client.repository_grants().clone();
    assert_eq!(catalog.repositories.len(), 1);
    assert_eq!(catalog.repositories[0].label.as_str(), "Fixture repository");
    let response = client
        .request(catalog.repositories[0].grant_id.clone(), ReadOperation::Branches {}.into())
        .await
        .unwrap();
    assert!(
        matches!(response, RpcResponse::Success(success) if matches!(success.result, RepositoryResult::Read(ReadResult::Branches(_))))
    );
    let response = client
        .request(
            catalog.repositories[0].grant_id.clone(),
            ReadOperation::GraphPage {
                request: shared_types::GraphPageRequest {
                    pinned_sha: None,
                    seed_filter: None,
                    cursor: None,
                    limit: 10,
                },
            }
            .into(),
        )
        .await
        .unwrap();
    assert!(
        matches!(response, RpcResponse::Success(success) if matches!(&success.result, RepositoryResult::Read(ReadResult::GraphPage(page)) if page.nodes.len() == 1))
    );
    let response = client
        .request(
            catalog.repositories[0].grant_id.clone(),
            ReadOperation::CommitGraph { seed_filter: None }.into(),
        )
        .await
        .unwrap();
    assert!(
        matches!(response, RpcResponse::Success(success) if matches!(&success.result, RepositoryResult::Read(ReadResult::CommitGraph(nodes)) if nodes.len() == 1))
    );
    std::fs::write(root.path().join("repository/remote-change.txt"), "remote mutation fixture\n")
        .unwrap();
    let response = client
        .request(
            catalog.repositories[0].grant_id.clone(),
            workspace_runtime::mutations::MutationOperation::StageFile {
                path: "remote-change.txt".to_owned(),
            }
            .into(),
        )
        .await
        .unwrap();
    assert!(
        matches!(response, RpcResponse::Success(success) if matches!(success.result, RepositoryResult::Mutation(workspace_runtime::mutations::MutationResult::StageFile(()))))
    );
    assert!(
        git2::Repository::open(root.path().join("repository"))
            .unwrap()
            .index()
            .unwrap()
            .get_path(std::path::Path::new("remote-change.txt"), 0)
            .is_some()
    );
    let mut events = client.take_invalidations().unwrap();
    let initial = tokio::time::timeout(DEADLINE, events.next()).await.unwrap().unwrap();
    assert_eq!(initial.grant_id, catalog.repositories[0].grant_id);
    assert_eq!(initial.sequence.value(), 1);
    let mut order = InvalidationOrder::default();
    order.accept(&initial, &client.welcome().session_id, &client.welcome().incarnation).unwrap();
    let repository = git2::Repository::open(root.path().join("repository")).unwrap();
    let parent = repository.head().unwrap().peel_to_commit().unwrap();
    let tree = parent.tree().unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    let changed_oid = repository
        .commit(Some("HEAD"), &signature, &signature, "Second commit", &tree, &[&parent])
        .unwrap();
    let mut saw_resync = false;
    let changed = tokio::time::timeout(DEADLINE, async {
        loop {
            let event = events.next().await.unwrap();
            assert_eq!(event.session_id, client.welcome().session_id);
            assert_eq!(event.incarnation, client.welcome().incarnation);
            assert_eq!(event.grant_id, catalog.repositories[0].grant_id);
            order
                .accept(&event, &client.welcome().session_id, &client.welcome().incarnation)
                .unwrap();
            saw_resync |= event.kind == InvalidationKind::ResyncRequired;
            if event.kind == InvalidationKind::Changed
                && event.head_oid.as_deref() == Some(changed_oid.to_string().as_str())
            {
                break event;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(changed.session_id, client.welcome().session_id);
    assert_eq!(changed.incarnation, client.welcome().incarnation);
    assert_eq!(changed.grant_id, catalog.repositories[0].grant_id);
    assert!(!changed.updated_refs.is_empty() || saw_resync);
    assert_eq!(changed.dirty_worktrees, vec![catalog.repositories[0].grant_id.clone()]);
    let pid = rustix::process::Pid::from_raw(daemon.0.id() as i32).unwrap();
    rustix::process::kill_process(pid, rustix::process::Signal::TERM).unwrap();
    tokio::time::timeout(DEADLINE, async {
        loop {
            if let Some(status) = daemon.0.try_wait().unwrap() {
                assert!(status.success());
                break;
            }
            tokio::time::sleep(POLL).await;
        }
    })
    .await
    .unwrap();
    assert!(!socket.exists());
}

#[tokio::test]
async fn daemon_sigterm_after_abrupt_websocket_disconnect_removes_socket() {
    let root = setup();
    let mut daemon = spawn(root.path());
    let stdout = daemon.0.stdout.take().unwrap();
    let ready = tokio::task::spawn_blocking(move || {
        let mut line = String::new();
        BufReader::new(stdout).read_line(&mut line).unwrap();
        line
    });
    assert_eq!(
        tokio::time::timeout(DEADLINE, ready).await.unwrap().unwrap().trim(),
        "GitVane daemon ready"
    );
    let socket_path = root.path().join("gitvane.sock");
    let stream = UnixStream::connect(&socket_path).await.unwrap();
    let mut request = "ws://localhost/gitvane".into_client_request().unwrap();
    let token = TOKEN.iter().map(|byte| format!("{byte:02x}")).collect::<String>();
    request.headers_mut().insert("authorization", format!("Bearer {token}").parse().unwrap());
    let (mut socket, _) = tokio_tungstenite::client_async(request, stream).await.unwrap();
    socket
        .send(Message::Text(String::from_utf8(encode_hello(&hello()).unwrap()).unwrap().into()))
        .await
        .unwrap();
    tokio::time::timeout(DEADLINE, socket.next()).await.unwrap().unwrap().unwrap();
    tokio::time::timeout(DEADLINE, socket.next()).await.unwrap().unwrap().unwrap();
    drop(socket);
    let pid = rustix::process::Pid::from_raw(daemon.0.id() as i32).unwrap();
    rustix::process::kill_process(pid, rustix::process::Signal::TERM).unwrap();
    let status = tokio::time::timeout(DEADLINE, async {
        loop {
            if let Some(status) = daemon.0.try_wait().unwrap() {
                break status;
            }
            tokio::time::sleep(POLL).await;
        }
    })
    .await
    .unwrap();
    let mut stderr = String::new();
    daemon.0.stderr.take().unwrap().read_to_string(&mut stderr).unwrap();
    assert_eq!(status.code(), Some(0), "{stderr}");
    assert!(!socket_path.exists());
}
#[test]
fn unsafe_token_modes_and_symlinks_are_refused_without_listening() {
    for symlinked in [false, true] {
        let root = setup();
        let token = root.path().join("token");
        if symlinked {
            std::fs::rename(&token, root.path().join("real-token")).unwrap();
            symlink("real-token", &token).unwrap();
        } else {
            std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o644)).unwrap();
        }
        let output = Command::new(env!("CARGO_BIN_EXE_gitvane-daemon"))
            .arg(root.path().canonicalize().unwrap())
            .env("HOME", root.path().canonicalize().unwrap())
            .env_remove("SSH_AUTH_SOCK")
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(!root.path().join("gitvane.sock").exists());
        assert!(
            !String::from_utf8_lossy(&output.stderr)
                .contains(&String::from_utf8_lossy(&TOKEN).to_string())
        );
    }
}
