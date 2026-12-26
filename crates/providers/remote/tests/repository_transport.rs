#![cfg(unix)]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use providers_remote::{
    AuthSecret, Cancellation, ReadHandler, RemoteClient, RemoteServer, TransportLimits,
};
use shared_errors::{Error, Result};
use shared_types::remote_protocol::*;
use shared_types::{FetchRequest, PullPolicy, PullRequest, PushRequest};
use tokio::net::UnixStream;
use tokio::sync::Notify;
use tokio::task::JoinHandle;
use tokio::time::timeout;
use workspace_runtime::transport::{TransportOperation, TransportResult};

type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;
type Fallible<T> = std::result::Result<T, Box<dyn std::error::Error>>;

const WAIT: Duration = Duration::from_secs(5);
const GRANT: &str = "fixture-grant-one";

#[derive(Default)]
struct State {
    executed: AtomicUsize,
    release: Notify,
}

struct Fixture(Arc<State>);

impl ReadHandler for Fixture {
    type Operation = TransportOperation;
    type Output = TransportResult;

    fn session_opened(&self, _: &ServerWelcome) -> Result<()> {
        Ok(())
    }
    fn session_closed(&self, _: &RemoteSessionId) {}
    fn resolve_grant(&self, request: &RpcRequest<TransportOperation>) -> Result<RemoteGrantId> {
        Ok(request.grant_id.clone())
    }
    fn matches_result(&self, operation: &TransportOperation, result: &TransportResult) -> bool {
        matches!(
            (operation, result),
            (TransportOperation::Fetch { .. }, TransportResult::Fetch(_))
                | (TransportOperation::Pull { .. }, TransportResult::Pull(_))
                | (TransportOperation::Push { .. }, TransportResult::Push(_))
        )
    }
    async fn execute(
        &self,
        request: RpcRequest<TransportOperation>,
        _: Cancellation,
    ) -> Result<TransportResult> {
        self.0.executed.fetch_add(1, Ordering::SeqCst);
        self.0.release.notified().await;
        let _ = request;
        Err(Error::MissingCredential {
            host: "private.example".to_owned(),
            username: Some("secret-user".to_owned()),
        })
    }
}

async fn connect(
    state: Arc<State>,
) -> Fallible<(RemoteClient<TransportOperation, TransportResult>, JoinHandle<Result<()>>)> {
    let server = RemoteServer::new(
        Fixture(state),
        AuthSecret::from_bytes([7; 32]),
        RemoteIncarnationId::try_from("fixture-incarnation".to_owned())?,
        ProtocolText::try_from("fixture".to_owned())?,
        TransportLimits::default(),
    )?;
    let (left, right) = UnixStream::pair()?;
    let serving = tokio::spawn(async move { server.serve_private_stream(left).await });
    let hello = ClientHello {
        protocol_version: REMOTE_PROTOCOL_VERSION,
        client_nonce: HandshakeNonce::try_from("fixture-client-nonce".to_owned())?,
        client_version: ProtocolText::try_from("fixture".to_owned())?,
    };
    let client = RemoteClient::connect_private_stream(
        right,
        &AuthSecret::from_bytes([7; 32]),
        hello,
        TransportLimits::default(),
    )
    .await?;
    Ok((client, serving))
}

async fn executed(state: &State, expected: usize) -> TestResult {
    timeout(WAIT, async {
        while state.executed.load(Ordering::SeqCst) != expected {
            tokio::task::yield_now().await;
        }
    })
    .await?;
    Ok(())
}

async fn interrupted(
    operation: TransportOperation,
) -> Fallible<Result<RpcResponse<TransportResult>>> {
    let state = Arc::new(State::default());
    let (client, serving) = connect(Arc::clone(&state)).await?;
    let client = Arc::new(client);
    let caller = Arc::clone(&client);
    let grant = RemoteGrantId::try_from(GRANT.to_owned())?;
    let request = tokio::spawn(async move { caller.request(grant, operation).await });
    executed(&state, 1).await?;
    client.close().await?;
    let response = timeout(WAIT, request).await??;
    timeout(WAIT, serving).await???;
    state.release.notify_waiters();
    assert_eq!(state.executed.load(Ordering::SeqCst), 1, "no replay");
    Ok(response)
}

fn operations() -> [TransportOperation; 3] {
    [
        TransportOperation::Fetch {
            request: FetchRequest {
                remote_name: "origin".to_owned(),
                refspecs: vec!["refs/heads/main:refs/remotes/origin/main".to_owned()],
                prune: false,
                download_tags: false,
            },
        },
        TransportOperation::Pull {
            request: PullRequest {
                target: None,
                expected_branch: None,
                policy: PullPolicy::FastForwardOnly,
            },
        },
        TransportOperation::Push {
            request: PushRequest {
                remote_name: "origin".to_owned(),
                branch_name: "main".to_owned(),
                lfs_allowed: Vec::new(),
            },
        },
    ]
}

#[tokio::test]
async fn all_attempted_transports_with_lost_replies_are_unknown_without_replay() -> TestResult {
    let mut checked = 0;
    for operation in operations() {
        let RpcResponse::Failure(failure) = interrupted(operation).await?? else {
            return Err("unanswered transport must not report success".into());
        };
        assert_eq!(failure.error.code, RpcFailureCode::OutcomeUnknown);
        assert!(failure.error.data.is_none());
        checked += 1;
    }
    assert!(checked > 0);
    assert_eq!(checked, 3);
    Ok(())
}

#[tokio::test]
async fn host_credential_refusal_is_typed_and_does_not_expose_provider_identity() -> TestResult {
    let state = Arc::new(State::default());
    let (client, serving) = connect(Arc::clone(&state)).await?;
    let client = Arc::new(client);
    let mut checked = 0;
    for operation in operations() {
        let caller = Arc::clone(&client);
        let grant = RemoteGrantId::try_from(GRANT.to_owned())?;
        let pending = tokio::spawn(async move { caller.request(grant, operation).await });
        executed(&state, checked + 1).await?;
        state.release.notify_one();
        let RpcResponse::Failure(response) = timeout(WAIT, pending).await??? else {
            return Err("missing host credentials must refuse transport".into());
        };
        assert_eq!(response.error.code, RpcFailureCode::HostCredentialUnavailable);
        assert!(response.error.data.is_none());
        let wire = serde_json::to_string(&response.error)?;
        assert!(wire.contains("Remote host credentials are unavailable"));
        assert!(!wire.contains("private.example"));
        assert!(!wire.contains("secret-user"));
        checked += 1;
    }
    assert!(checked > 0);
    assert_eq!(checked, 3);
    client.close().await?;
    timeout(WAIT, serving).await???;
    Ok(())
}
