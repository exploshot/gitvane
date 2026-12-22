#![cfg(any(target_os = "linux", all(target_os = "macos", target_arch = "aarch64")))]

use futures_util::future::join_all;
use futures_util::{SinkExt, StreamExt};
use gitvane_core::agent_run_setup::build_local_run_services;
use gitvane_core::companion::{CompanionHost, DeviceRoutesSource, allow_companion};
use gitvane_core::provider_environment::ProviderEnvironment;
use gitvane_core::run_host::{self, RunHost, RunOwners};
use providers::companion_iroh::CompanionService;
use providers::transport::SpendCaller;
use sha2::{Digest, Sha256};
use shared_errors::Error;
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, AgentRunInput, AgentRunRequest, BoundedText, IsolationClass, RunKind,
    RunState,
};
use shared_types::companion::{
    CompanionAction, CompanionCapability, CompanionDevice, CompanionReply, CompanionRequest,
};
use shared_types::daemon_artifact::{
    DAEMON_ARTIFACT_FILENAME, DAEMON_ARTIFACT_SCHEMA_VERSION, DaemonArtifactTarget,
};
use shared_types::recent_repositories::RecentRepositoryProfile;
use shared_types::remote_protocol::{
    REMOTE_PROTOCOL_VERSION, ServerVersionRefusal, ServerVersionRefusalKind,
};
use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs::Permissions;

use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use team_docs::DeviceId;
use tokio::net::{UnixListener, UnixStream};
use tokio::sync::{Notify, mpsc};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{
    Callback, ErrorResponse, Request, Response,
};
use workspace_runtime::agent_run_remote::AgentRunOperation;
use workspace_runtime::daemon_runtime::{
    FINISH_SIGNAL_PROTOCOL, SOCKET_NAME, TOKEN_BYTES, TOKEN_NAME, run_host_directory,
};
use workspace_runtime::dashboard_session::{DashboardSession, UnsupportedRemoteReopener};
use workspace_runtime::repository_operation::RepositoryOperation;

const DEADLINE: Duration = Duration::from_secs(60);
const OLDER_VERSION: u16 = FINISH_SIGNAL_PROTOCOL - 1;
const POLL: Duration = Duration::from_millis(20);
const TASK_REF: &str = "run-host-fixture";
const REPLIES: usize = 4;
const REQUEST_MARK: &[u8] = b"agentRun";
const WATCHES: usize = 40;
const RELAY_AUTHORITY: &str = "localhost";
const RUN_OUTPUT: &str = "seen-on-the-phone";
const LAUNCHER_MODE: u32 = 0o755;
const PRIVATE_MODE: u32 = 0o700;
const DAEMON_LAUNCHER: &str =
    concat!("#!/bin/sh\nexec '", env!("CARGO_BIN_EXE_gitvane-daemon"), "' \"$@\"\n");
const SHELL_SCRIPT: &str =
    "trap 'exit 0' TERM; echo seen-on-the-phone; while :; do /bin/sleep 1; done";

fn target() -> DaemonArtifactTarget {
    if cfg!(target_os = "macos") {
        DaemonArtifactTarget::Aarch64AppleDarwin
    } else if cfg!(target_arch = "aarch64") {
        DaemonArtifactTarget::Aarch64UnknownLinuxMusl
    } else {
        DaemonArtifactTarget::X86_64UnknownLinuxMusl
    }
}

fn install_daemon(resources: &Path) {
    let bundle = resources.join("daemon-bundles").join(target().as_str());
    std::fs::create_dir_all(&bundle).unwrap();
    let launcher = bundle.join(DAEMON_ARTIFACT_FILENAME);
    std::fs::write(&launcher, DAEMON_LAUNCHER).unwrap();
    std::fs::set_permissions(&launcher, Permissions::from_mode(LAUNCHER_MODE)).unwrap();
    let manifest = serde_json::json!({
        "schemaVersion": DAEMON_ARTIFACT_SCHEMA_VERSION,
        "product": DAEMON_ARTIFACT_FILENAME,
        "binaryVersion": env!("CARGO_PKG_VERSION"),
        "protocolVersion": REMOTE_PROTOCOL_VERSION,
        "target": target(),
        "byteLength": DAEMON_LAUNCHER.len(),
        "sha256": format!("{:x}", Sha256::digest(DAEMON_LAUNCHER)),
    });
    std::fs::write(bundle.join("manifest.json"), manifest.to_string()).unwrap();
}

fn repository_with_linked_worktree(root: &Path) -> (PathBuf, PathBuf) {
    let repository = git2::Repository::init(root.join("repository")).unwrap();
    let tree = repository.index().unwrap().write_tree().unwrap();
    let tree = repository.find_tree(tree).unwrap();
    let signature = git2::Signature::now("Fixture", "fixture@example.test").unwrap();
    repository.commit(Some("HEAD"), &signature, &signature, "Fixture", &tree, &[]).unwrap();
    let linked = root.join("linked");
    repository.worktree("linked", &linked, None).unwrap();
    (repository.commondir().canonicalize().unwrap(), linked)
}

fn allow_local_tasks(data: &Path) {
    let store = store::open_app_sql_store(data).unwrap();
    store::put_local_task_launch_override(
        &store,
        &store::LocalTaskLaunchOverride {
            program: PathBuf::from("/bin/sh"),
            arguments: vec!["-c".to_owned(), SHELL_SCRIPT.to_owned()],
            environment_allowlist: Vec::new(),
            guest_program: None,
            guest_arguments: Vec::new(),
            guest_environment_names: Vec::new(),
        },
    )
    .unwrap();
}

fn set_environment(name: &str, value: impl AsRef<OsStr>) {
    unsafe { std::env::set_var(name, value) };
}

async fn wait_for(host: &RunHost, common: &Path, run_id: AgentRunId, state: RunState) -> AgentRun {
    tokio::time::timeout(DEADLINE, async {
        loop {
            let run = host.control(common, AgentRunOperation::Show { run_id }).await.unwrap();
            if run.state == state {
                return run;
            }
            assert!(run.failure.is_none(), "{run:?}");
            tokio::time::sleep(POLL).await;
        }
    })
    .await
    .unwrap()
}

#[test]
fn a_run_started_from_a_linked_worktree_outlives_its_client_and_is_stopped_by_another() {
    let root = tempfile::Builder::new()
        .prefix("gvh")
        .permissions(Permissions::from_mode(PRIVATE_MODE))
        .tempdir_in("/tmp")
        .unwrap();
    let root = root.path().canonicalize().unwrap();
    let (common, linked) = repository_with_linked_worktree(&root);
    install_daemon(&root.join("resources"));
    allow_local_tasks(&root.join("data"));
    set_environment("HOME", &root);
    set_environment("GITVANE_RESOURCE_DIR", root.join("resources"));
    set_environment("GITVANE_DATA_DIR", root.join("data"));
    set_environment("GITVANE_DAEMON_RUNTIME_BASE", root.join("run"));
    set_environment("GITVANE_TEST_DIRECT_AGENT_RUNNER", "1");
    set_environment("GITVANE_AGENT_LOCAL_TASK_REFS", serde_json::json!([TASK_REF]).to_string());
    unsafe { std::env::remove_var("SSH_AUTH_SOCK") };
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        assert!(run_host::connect(&common).await.unwrap().is_none());
        let starter = match run_host::ensure(&common).await {
            Err(Error::AgentRunHostStart { log }) => {
                panic!("{}", std::fs::read_to_string(log).unwrap())
            }
            started => started.unwrap().unwrap(),
        };
        let run_id = AgentRunId::generate().unwrap();
        let request = AgentRunRequest::new(
            run_id,
            linked.to_str().unwrap().to_owned(),
            RunKind::LocalTask,
            TASK_REF.to_owned(),
            IsolationClass::DirectProcess,
            AgentRunInput::new(BoundedText::new("Wait".to_owned()).unwrap(), Vec::new()).unwrap(),
        )
        .unwrap();
        starter.control(&common, AgentRunOperation::Start(Box::new(request))).await.unwrap();
        wait_for(&starter, &common, run_id, RunState::Running).await;
        drop(starter);

        let other = run_host::connect(&common).await.unwrap().unwrap();
        let running = wait_for(&other, &common, run_id, RunState::Running).await;
        a_silent_configured_daemon_does_not_hide_the_host(&root.join("run"), &common, run_id).await;
        a_phone_watches_and_cancels(&root.join("data"), &linked, &running).await;
        wait_for(&other, &common, run_id, RunState::Cancelled).await;
        drop(other);

        let crashed = crash(&run_host_directory(&common)).await;
        drop(run_host::ensure(&common).await.unwrap().unwrap());
        let restarted = run_host::stop(&common).await.unwrap().unwrap();
        assert_ne!(restarted, crashed);

        older_host_is_replaced_after_it_ends(&common).await;
        assert!(run_host::stop(&common).await.unwrap().is_some());
    });
}

async fn a_silent_configured_daemon_does_not_hide_the_host(
    base: &Path,
    common: &Path,
    run_id: AgentRunId,
) {
    let host = run_host_directory(common);
    let silent = base.join("gv-silent");
    std::fs::DirBuilder::new().mode(PRIVATE_MODE).create(&silent).unwrap();
    std::fs::copy(host.join(TOKEN_NAME), silent.join(TOKEN_NAME)).unwrap();
    let listener = UnixListener::bind(silent.join(SOCKET_NAME)).unwrap();
    let relay = tokio::spawn(relay_until_asked(listener, host.join(SOCKET_NAME)));

    let probe = RepositoryOperation::AgentRun(AgentRunOperation::Show { run_id });
    let owner = RunOwners::default().shared(common).await;
    assert!(owner.serving(&probe).await.unwrap().is_some());

    relay.abort();
    std::fs::remove_dir_all(silent).unwrap();
}

struct KeepUpgrade<'a>(&'a mut Option<Request>);

impl Callback for KeepUpgrade<'_> {
    fn on_request(self, request: &Request, response: Response) -> Result<Response, ErrorResponse> {
        *self.0 = Some(request.clone());
        Ok(response)
    }
}

async fn relay_until_asked(listener: UnixListener, host: PathBuf) {
    loop {
        let (stream, _) = listener.accept().await.unwrap();
        let mut upgrade = None;
        let keep = KeepUpgrade(&mut upgrade);
        let Ok(mut caller) = tokio_tungstenite::accept_hdr_async(stream, keep).await else {
            continue;
        };
        let Some(upgrade) = upgrade else { continue };
        let upstream = UnixStream::connect(&host).await.unwrap();
        let (mut parts, body) = upgrade.into_parts();
        let mut uri_parts = parts.uri.into_parts();
        uri_parts.scheme =
            Some(tokio_tungstenite::tungstenite::http::uri::Scheme::try_from("ws").unwrap());
        uri_parts.authority = Some(
            tokio_tungstenite::tungstenite::http::uri::Authority::from_static(RELAY_AUTHORITY),
        );
        parts.uri = tokio_tungstenite::tungstenite::http::Uri::from_parts(uri_parts).unwrap();
        let outgoing = tokio_tungstenite::tungstenite::http::Request::from_parts(parts, body);
        let (mut served, _) = tokio_tungstenite::client_async(outgoing, upstream).await.unwrap();
        loop {
            tokio::select! {
                sent = caller.next() => {
                    let Some(Ok(message)) = sent else { break };
                    let data = message.clone().into_data();
                    if data.windows(REQUEST_MARK.len()).any(|window| window == REQUEST_MARK) {
                        break;
                    }
                    served.send(message).await.unwrap();
                }
                answered = served.next() => {
                    let Some(Ok(message)) = answered else { break };
                    caller.send(message).await.unwrap();
                }
            }
        }
    }
}

async fn a_phone_watches_and_cancels(data: &Path, linked: &Path, run: &AgentRun) {
    let (run_id, revision) = (run.run_id, run.revision);
    let store = Arc::new(store::open_app_sql_store(data).unwrap());
    let profile = RecentRepositoryProfile::Development;
    let reopener = Arc::new(UnsupportedRemoteReopener);
    let session = DashboardSession::open(Arc::clone(&store), profile, reopener).unwrap();
    session.open_repository(linked.to_path_buf()).await.unwrap();
    let (scope, scheduler) = (session.repository_scope(), session.scheduler());
    let services =
        build_local_run_services(Arc::clone(&store), scope, scheduler, Ok(None), None).unwrap();
    let providers = ProviderEnvironment::from_store(Arc::clone(&store), SpendCaller::Cli).unwrap();
    let routes: DeviceRoutesSource =
        Arc::new(|| Box::pin(async { Err(Error::Validation { reason: "no routes".to_owned() }) }));
    let host = CompanionHost::new(
        Arc::new(session),
        Arc::new(move || Ok(Arc::clone(&services))),
        Arc::new(providers),
        routes,
    );
    let phone = DeviceId::from_bytes([1; 32]);
    let device = CompanionDevice {
        id: phone.to_hex(),
        fingerprint: phone.fingerprint(),
        name: "Phone".to_owned(),
        paired_at_ms: 1,
        last_active_ms: None,
        capabilities: BTreeSet::new(),
    };
    store::pair_companion_device(&store, &device).unwrap();
    for capability in [CompanionCapability::ReadToolOutput, CompanionCapability::CancelRuns] {
        allow_companion(&store, &device.id, capability, true).unwrap();
    }

    let (replies, mut queued) = mpsc::channel(REPLIES);
    let watch = |_| host.answer(phone, CompanionRequest::WatchRun { run_id }, replies.clone());
    let watches = join_all((0..WATCHES).map(watch));
    let seen_by_all = async {
        let mut seen = 0;
        while seen < WATCHES {
            if let CompanionReply::LiveOutput { text } = queued.recv().await.unwrap()
                && text.contains(RUN_OUTPUT)
            {
                seen += 1;
            }
        }
        assert!(run_host::connect(Path::new(&run.repository_id)).await.unwrap().is_some());
    };
    tokio::select! {
        ended = watches => panic!("{ended:?}"),
        seen = tokio::time::timeout(DEADLINE, seen_by_all) => seen.unwrap(),
    }

    let act = async |sequence, action| {
        let (replies, _queued) = mpsc::channel(REPLIES);
        host.answer(phone, CompanionRequest::Act { sequence, action }, replies).await
    };
    let text = "Stop waiting".to_owned();
    let step = CompanionAction::TriggerAgentStep { run_id, revision, text };
    let refused = act(1, step.clone()).await.unwrap_err();
    assert_eq!(refused.code(), "companion_capability_missing");
    allow_companion(&store, &device.id, CompanionCapability::SteerRuns, true).unwrap();
    let answered = act(2, step).await.unwrap_err();
    assert_eq!(answered.code(), "companion_run_not_listening");

    act(3, CompanionAction::CancelRun { run_id, revision }).await.unwrap();
}

async fn crash(runtime: &Path) -> i32 {
    let socket = UnixStream::connect(runtime.join(SOCKET_NAME)).await.unwrap();
    let process = socket.peer_cred().unwrap().pid().unwrap();
    let pid = rustix::process::Pid::from_raw(process).unwrap();
    rustix::process::kill_process(pid, rustix::process::Signal::KILL).unwrap();
    tokio::time::timeout(DEADLINE, async {
        while UnixStream::connect(runtime.join(SOCKET_NAME)).await.is_ok() {
            tokio::time::sleep(POLL).await;
        }
    })
    .await
    .unwrap();
    process
}

async fn older_host_is_replaced_after_it_ends(common: &Path) {
    let runtime = run_host_directory(common);
    tokio::time::timeout(DEADLINE, async {
        while runtime.exists() {
            tokio::time::sleep(POLL).await;
        }
    })
    .await
    .unwrap();
    std::fs::DirBuilder::new().mode(PRIVATE_MODE).create(&runtime).unwrap();
    std::fs::write(runtime.join(TOKEN_NAME), [7; TOKEN_BYTES]).unwrap();
    let ended = Arc::new(Notify::new());
    let listener = UnixListener::bind(runtime.join(SOCKET_NAME)).unwrap();
    let older = tokio::spawn(serve_older_version(listener, Arc::clone(&ended)));

    let refused = run_host::ensure(common).await.err().unwrap();
    assert!(
        matches!(refused, Error::AgentRunHostOutdated { server_version: OLDER_VERSION, .. }),
        "{refused}"
    );
    let replaced = tokio::time::timeout(
        DEADLINE,
        run_host::ensure_after_outdated(common, |_| ended.notify_one()),
    )
    .await
    .unwrap();
    assert!(replaced.unwrap().is_some());
    older.await.unwrap();
}

async fn serve_older_version(listener: UnixListener, ended: Arc<Notify>) {
    let refuse = async {
        loop {
            let (stream, _) = listener.accept().await.unwrap();
            let Ok(mut socket) = tokio_tungstenite::accept_async(stream).await else { continue };
            let Some(Ok(_)) = socket.next().await else { continue };
            let refusal = serde_json::to_string(&ServerVersionRefusal {
                kind: ServerVersionRefusalKind::ProtocolVersionRefusal,
                server_version: OLDER_VERSION,
                client_version: REMOTE_PROTOCOL_VERSION,
            })
            .unwrap();
            socket.send(Message::Text(refusal.into())).await.unwrap();
        }
    };
    tokio::select! {
        () = ended.notified() => {}
        () = refuse => {}
    }
}
