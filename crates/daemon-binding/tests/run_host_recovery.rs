#![cfg(unix)]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use agents::{LeaseService, SystemLeaseClock};
use daemon_binding::{AgentRunHost, DaemonReadBinding, RepositoryOperation, RepositoryResult};
use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use providers_remote::{Cancellation, ReadHandler};
use shared_errors::{Error, ErrorClass, RunHostUnavailableReason};
use shared_types::remote_protocol::{
    HandshakeNonce, JsonRpcVersion, ProtocolText, REMOTE_PROTOCOL_VERSION, RemoteIncarnationId,
    RemoteSessionId, RequestId, RpcMethod, RpcRequest, ServerWelcome,
};
use store::{open_app_sql_store, sql_database_path};
use workspace_runtime::agent_run_launch::RunLaunchConfig;
use workspace_runtime::agent_run_remote::{AgentRunOperation, AgentRunResult};
use workspace_runtime::agent_runs::{DEFAULT_RUN_CAPACITY, RunServices};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::reads::ReadServices;
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

const EMPTY_POOL_STATE: &str = "{\"accounts\":[],\"leases\":{}}";
const RECOVERY_TIMEOUT: Duration = Duration::from_secs(12);
const STATUS_POLL_INTERVAL: Duration = Duration::from_millis(10);
const RECOVERED_ATTEMPTS: usize = 2;

#[test]
fn daemon_main_installs_the_recovering_host_in_the_request_binding() {
    let daemon_main = include_str!("../../daemon/src/main.rs");
    assert!(daemon_main.contains("binding.with_agent_run_host(run_host)"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn writer_contention_recovers_the_run_host_after_release() {
    let directory = tempfile::tempdir().expect("temporary directory");
    git2::Repository::init(directory.path()).expect("repository");
    let store = Arc::new(open_app_sql_store(directory.path()).expect("sql store"));
    let scope = Arc::new(RepositoryScope::default());
    scope
        .grant_repository_identity(
            repository_identity_from_directory(directory.path()).expect("repository identity"),
            directory.path(),
            GrantSource::UserDialog,
        )
        .expect("repository grant");
    let scheduler = GitScheduler::new(Default::default()).expect("scheduler");
    let leases = Arc::new(
        LeaseService::new(DEFAULT_RUN_CAPACITY, Arc::new(SystemLeaseClock::default()))
            .expect("lease service"),
    );
    let services = Arc::new(
        RunServices::new_isolated_no_accounts(
            Arc::clone(&scope),
            Arc::clone(&store),
            scheduler.clone(),
            Arc::clone(&leases),
            DEFAULT_RUN_CAPACITY,
            RunLaunchConfig::from_host_environment(),
        )
        .expect("run services"),
    );
    let host = Arc::new(AgentRunHost::new());
    let binding = DaemonReadBinding::new(
        Arc::clone(&scope),
        scheduler.clone(),
        ReadServices::default(),
        Arc::clone(&leases),
    )
    .with_agent_run_host(Arc::clone(&host));
    let welcome = ServerWelcome {
        protocol_version: REMOTE_PROTOCOL_VERSION,
        client_nonce: HandshakeNonce::try_from("nonce-run-host-recovery".to_owned())
            .expect("nonce"),
        session_id: RemoteSessionId::try_from("session-run-host-recovery".to_owned())
            .expect("session"),
        incarnation: RemoteIncarnationId::try_from("daemon-run-host-recovery".to_owned())
            .expect("incarnation"),
        daemon_version: ProtocolText::try_from("test".to_owned()).expect("version"),
        request_bytes: 4096,
        response_bytes: 4096,
    };
    binding.session_opened(&welcome).expect("session opened");
    let grant = binding
        .grant_repository(&welcome.session_id, directory.path())
        .await
        .expect("session repository grant");
    let path = sql_database_path(directory.path());
    let mut writer = diesel::SqliteConnection::establish(path.to_str().expect("database path"))
        .expect("writer connection");
    writer.batch_execute("BEGIN IMMEDIATE").expect("writer lock");
    let request = |number| RpcRequest {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        session_id: welcome.session_id.clone(),
        incarnation: welcome.incarnation.clone(),
        id: RequestId::new(number).expect("request id"),
        grant_id: grant.clone(),
        method: RpcMethod::RepositoryAgentRun,
        params: RepositoryOperation::AgentRun(AgentRunOperation::List { cursor: None, limit: 1 }),
    };
    let attempts = Arc::new(AtomicUsize::new(0));
    let busy_reports = Arc::new(AtomicUsize::new(0));
    let recovery = tokio::spawn({
        let host = Arc::clone(&host);
        let store = Arc::clone(&store);
        let services = Arc::clone(&services);
        let attempts = Arc::clone(&attempts);
        let busy_reports = Arc::clone(&busy_reports);
        async move {
            host.recover(
                move || {
                    let store = Arc::clone(&store);
                    let services = Arc::clone(&services);
                    let attempts = Arc::clone(&attempts);
                    async move {
                        attempts.fetch_add(1, Ordering::SeqCst);
                        store
                            .compare_model_account_pool_state(None, EMPTY_POOL_STATE.to_owned())?;
                        Ok((services, store))
                    }
                },
                move |error| {
                    if matches!(error, Error::StoreBusy { .. }) {
                        busy_reports.fetch_add(1, Ordering::SeqCst);
                    }
                },
            )
            .await
        }
    });
    tokio::time::timeout(RECOVERY_TIMEOUT, async {
        while busy_reports.load(Ordering::SeqCst) == 0 {
            tokio::time::sleep(STATUS_POLL_INTERVAL).await;
        }
    })
    .await
    .expect("run host must report store contention");
    let status = host.current().err().expect("host must report busy");
    assert!(matches!(
        status,
        Error::AgentRunHostUnavailable { reason: RunHostUnavailableReason::StoreBusy }
    ));
    assert_eq!(status.code(), "agent_run_host_busy");
    assert_eq!(status.class(), ErrorClass::Busy);
    assert!(matches!(
        binding.execute(request(1), Cancellation::default()).await,
        Err(Error::AgentRunHostUnavailable { reason: RunHostUnavailableReason::StoreBusy })
    ));
    writer.batch_execute("COMMIT").expect("writer release");
    tokio::time::timeout(RECOVERY_TIMEOUT, recovery)
        .await
        .expect("run host retry timeout")
        .expect("run host task")
        .expect("run host recovered");
    assert!(host.current().is_ok(), "run host must be ready after retry");
    assert!(matches!(
        binding.execute(request(2), Cancellation::default()).await,
        Ok(RepositoryResult::AgentRun(AgentRunResult::List(_)))
    ));
    assert!(attempts.load(Ordering::SeqCst) >= RECOVERED_ATTEMPTS);
}
