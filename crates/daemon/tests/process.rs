#![cfg(unix)]
#[path = "process/bus_receipts.rs"]
mod bus_receipts;
#[path = "process/busy_store.rs"]
mod busy_store;
#[path = "process/merge_recovery.rs"]
mod merge_recovery;
#[path = "process/profile_writers.rs"]
mod profile_writers;
use clap::Parser;
use daemon_binding::{RepositoryOperation, RepositoryResult};
use futures_util::{SinkExt, StreamExt};
use gitvane_cli::{Cli, commands, reply::Reply};
use providers_remote::{AuthSecret, HostSshAgent, RemoteClient, TransportLimits};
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
use std::io::{BufRead, BufReader, Read};
use std::os::unix::fs::{PermissionsExt, symlink};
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
const CONNECTION_FAILURE: &str = "GitVane daemon connection failed";
const REPLY_SUCCESS: &str = "success";
const REPLY_FAILURE: &str = "failure";
const RUN_HOST_STARTING_CODE: &str = "agent_run_host_starting";
const RESOURCE_DIRECTORY_ENV: &str = "GITVANE_RESOURCE_DIR";
const RESOURCE_DIRECTORY: &str = "resources";
const HOST_AGENT_SOCKET_MODE: u32 = 0o600;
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
const FIXTURE_AUTHOR_NAME: &str = "Fixture";
const FIXTURE_AUTHOR_EMAIL: &str = "fixture@example.test";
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
    assert!(!settings.structural_merge());
    let show = client
        .request(grant, RepositoryOperation::Settings(RepositorySettingsOperation::Show))
        .await
        .expect("show response");
    let RpcResponse::Success(show) = show else { panic!("settings show failed: {show:?}") };
    let RepositoryResult::Settings(settings) = show.result else {
        panic!("wrong settings show result")
    };
    assert!(!settings.structural_merge());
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
    let advertised = git2::Repository::init_bare(root.path().join("advertised.git")).unwrap();
    git2::Repository::open(root.path().join("repository"))
        .unwrap()
        .remote("origin", advertised.path().to_str().unwrap())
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
        while !diagnostic.contains(CONNECTION_FAILURE) {
            diagnostic.clear();
            assert_ne!(stderr.read_line(&mut diagnostic).unwrap(), 0);
        }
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
    let mut shown = 0;
    for (name, expected_exit) in [("missing", 128), ("origin", 0)] {
        let response = client
            .request(
                catalog.repositories[0].grant_id.clone(),
                ReadOperation::RemoteShow { name: name.into() }.into(),
            )
            .await
            .unwrap();
        assert!(matches!(response, RpcResponse::Success(success) if matches!(&success.result,
            RepositoryResult::Read(ReadResult::RemoteShow(outcome)) if outcome.exit_code == expected_exit
                && if expected_exit == 0 { !outcome.stdout.is_empty() } else { !outcome.stderr.is_empty() }
        )));
        shown += 1;
    }
    assert_eq!(shown, 2);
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
