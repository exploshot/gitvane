#![cfg(any(target_os = "linux", target_os = "macos"))]

use std::sync::atomic::{AtomicUsize, Ordering};

use gitvane_core::remote_reopen::{
    CloneProgressReceiver, RemoteSession, RequestFuture, SessionFuture, launch_session_worker,
    session_worktree_blocked,
};
use gitvane_core::remote_workers::{RemoteWorkerOrigin, RemoteWorkerSubscription, SendOutput};
use providers_remote::Cancellation;
use shared_errors::{Error, Result};
use shared_types::remote_consent::ResourceBundleStatus;
use shared_types::remote_leases::{LeaseControlResult, RemoteLeaseList};
use shared_types::remote_protocol::{
    JsonRpcVersion, REMOTE_PROTOCOL_VERSION, RemoteGrantId, RemoteIncarnationId, RemoteSessionId,
    RequestId, RpcResponse, RpcSuccess,
};
use shared_types::{AgentLeaseStatus, AgentWorktreeLease};
use workspace_runtime::reads::ReadResult;
use workspace_runtime::repository_operation::{RepositoryOperation, RepositoryResult};

const ENDPOINT: &str = "remote://session/grant";
const SESSION: &str = "session-01234567";
const INCARNATION: &str = "incarnation-01234567";
const GRANT: &str = "grant-0123456789";
const LEASE: &str = "0123456789abcdef0123456789abcdef";
const PROFILE: &str = "codex";
const TASK: &str = "task";
const INPUT: &str = "review repository";
const RESULT_MISMATCH: &str = "remote lease result mismatch";
const REMAINING_MS: u64 = 1000;

struct ScriptedSession {
    result: fn() -> RepositoryResult,
    requests: AtomicUsize,
    bundle: ResourceBundleStatus,
    origin: bool,
}

impl ScriptedSession {
    fn new(result: fn() -> RepositoryResult) -> Self {
        Self {
            result,
            requests: AtomicUsize::new(0),
            bundle: ResourceBundleStatus::Unknown,
            origin: false,
        }
    }

    fn with_origin(mut self, bundle: ResourceBundleStatus) -> Self {
        self.bundle = bundle;
        self.origin = true;
        self
    }
}

fn leases(leases: Vec<AgentWorktreeLease>) -> RepositoryResult {
    RepositoryResult::LeaseControl(LeaseControlResult::Listed {
        leases: RemoteLeaseList::try_from(leases).unwrap(),
    })
}

fn no_leases() -> RepositoryResult {
    leases(Vec::new())
}

fn one_lease() -> RepositoryResult {
    leases(vec![AgentWorktreeLease {
        lease_id: LEASE.to_owned(),
        worktree_path: "/work".to_owned(),
        owner: "owner".to_owned(),
        task_id: TASK.to_owned(),
        remaining_ms: REMAINING_MS,
        status: AgentLeaseStatus::Active,
    }])
}

fn unrelated() -> RepositoryResult {
    RepositoryResult::Read(ReadResult::ChangeToken(String::new()))
}

const DAEMON_VERSION: &str = "test-daemon";

impl RemoteSession for ScriptedSession {
    fn endpoints(&self) -> Result<Vec<String>> {
        Ok(vec![ENDPOINT.to_owned()])
    }

    fn daemon_version(&self) -> String {
        DAEMON_VERSION.to_owned()
    }

    fn request_cancellable(
        &self,
        _endpoint: String,
        _operation: RepositoryOperation,
        _cancellation: Cancellation,
    ) -> RequestFuture<'_> {
        self.requests.fetch_add(1, Ordering::SeqCst);
        let result = (self.result)();
        Box::pin(async move {
            Ok(RpcResponse::Success(RpcSuccess {
                jsonrpc: JsonRpcVersion::V2,
                protocol_version: REMOTE_PROTOCOL_VERSION,
                session_id: RemoteSessionId::try_from(SESSION.to_owned()).unwrap(),
                incarnation: RemoteIncarnationId::try_from(INCARNATION.to_owned()).unwrap(),
                id: RequestId::new(1).unwrap(),
                grant_id: RemoteGrantId::try_from(GRANT.to_owned()).unwrap(),
                result,
            }))
        })
    }

    fn shutdown(&self) -> SessionFuture<'_, ()> {
        Box::pin(async { Ok(()) })
    }

    fn worker_origin(&self, endpoint: &str) -> Result<RemoteWorkerOrigin> {
        if !self.origin {
            return Err(Error::RemoteSessionUnavailable);
        }
        Ok(RemoteWorkerOrigin {
            endpoint: endpoint.to_owned(),
            session_id: SESSION.to_owned(),
            incarnation: INCARNATION.to_owned(),
            grant_id: GRANT.to_owned(),
        })
    }

    fn resource_bundle_status(&self) -> ResourceBundleStatus {
        self.bundle
    }

    fn subscribe_worker_output(&self, _send: SendOutput) -> Result<RemoteWorkerSubscription> {
        Err(Error::RemoteSessionUnavailable)
    }

    fn acknowledge_worker_output(&self, _subscription: u64, _delivered: u64) -> Result<()> {
        Err(Error::RemoteSessionUnavailable)
    }

    fn release_worker_output(&self, _subscription: u64) -> Result<()> {
        Err(Error::RemoteSessionUnavailable)
    }

    fn worker_output_ended(&self) -> Result<Option<String>> {
        Err(Error::RemoteSessionUnavailable)
    }

    fn subscribe_clone_progress(&self) -> Result<CloneProgressReceiver> {
        Err(Error::RemoteSessionUnavailable)
    }
}

#[tokio::test]
async fn worktree_is_blocked_only_by_a_listed_lease() {
    let free = ScriptedSession::new(no_leases);
    let held = ScriptedSession::new(one_lease);
    assert!(!session_worktree_blocked(&free, ENDPOINT).await.unwrap());
    assert!(session_worktree_blocked(&held, ENDPOINT).await.unwrap());
    assert_eq!(free.requests.load(Ordering::SeqCst), 1);
    assert_eq!(held.requests.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn unrelated_lease_result_is_refused() {
    let session = ScriptedSession::new(unrelated);
    let result = session_worktree_blocked(&session, ENDPOINT).await;
    assert!(matches!(result, Err(Error::RemoteTransport { reason: RESULT_MISMATCH })));
}

#[tokio::test]
async fn launch_without_an_origin_never_reaches_the_host() {
    let session = ScriptedSession::new(unrelated);
    let result =
        launch_session_worker(&session, ENDPOINT, PROFILE.to_owned(), INPUT.to_owned()).await;
    assert!(matches!(result, Err(Error::RemoteSessionUnavailable)));
    assert_eq!(session.requests.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn launch_without_available_resources_never_reaches_the_host() {
    let refused = [
        ResourceBundleStatus::Missing,
        ResourceBundleStatus::FailedVerification,
        ResourceBundleStatus::Unknown,
    ];
    for bundle in refused {
        let session = ScriptedSession::new(unrelated).with_origin(bundle);
        let result =
            launch_session_worker(&session, ENDPOINT, PROFILE.to_owned(), INPUT.to_owned()).await;
        assert!(matches!(result, Err(Error::RemoteConnection { .. })));
        assert_eq!(session.requests.load(Ordering::SeqCst), 0);
    }
    assert_eq!(refused.len(), 3);
}
