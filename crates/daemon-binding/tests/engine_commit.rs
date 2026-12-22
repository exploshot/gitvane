#![cfg(unix)]
use std::sync::Arc;
use std::time::Duration;

use daemon_binding::{DaemonReadBinding, RepositoryOperation, RepositoryResult};
use providers_remote::{AuthSecret, RemoteClient, RemoteServer, TransportLimits};
use shared_types::remote_protocol::*;
use store::engine::{Engine, RecordKey, STACK_PLAN_TITLES, WriteSet};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::live_control::{LiveOperation, LiveResult};
use workspace_runtime::reads::ReadServices;
use workspace_runtime::repository_scope::RepositoryScope;

type TestResult = Result<(), Box<dyn std::error::Error + Send + Sync>>;
const WAIT: Duration = Duration::from_secs(10);
const LEASE_CAPACITY: usize = 4;
const SECRET: [u8; 32] = [7; 32];
const COMMITTED_KEY: &str = "committed-by-another-handle";
const COMMITTED_VALUE: &str = "value";

fn commit(engine: &Engine) -> Result<u64, Box<dyn std::error::Error + Send + Sync>> {
    let mut set = WriteSet::new();
    set.put(
        &STACK_PLAN_TITLES,
        &RecordKey::new().text(COMMITTED_KEY),
        &COMMITTED_VALUE.to_owned(),
    )?;
    Ok(engine.submit(set)?.wait()?.get())
}

async fn commit_counter(
    client: &RemoteClient<RepositoryOperation, RepositoryResult>,
    after: u64,
) -> Result<u64, Box<dyn std::error::Error + Send + Sync>> {
    let response = client
        .request(
            client.host_grant().clone(),
            RepositoryOperation::LiveControl(LiveOperation::EngineCommit { after }),
        )
        .await?;
    match response {
        RpcResponse::Success(success) => match success.result {
            RepositoryResult::LiveControl(LiveResult::EngineCommit { counter }) => Ok(counter),
            _ => Err("unexpected engine commit result".into()),
        },
        RpcResponse::Failure(failure) => {
            Err(format!("engine commit request failed: {:?}", failure.error).into())
        }
    }
}

#[tokio::test]
async fn second_process_observes_engine_commit_without_polling() -> TestResult {
    let directory = tempfile::tempdir()?;
    let data = tempfile::tempdir()?;
    let engine = Arc::new(store::open_cache_engine(directory.path())?);
    let baseline = engine.subscribe().borrow().get();
    let binding = DaemonReadBinding::with_repositories(
        Arc::new(RepositoryScope::default()),
        GitScheduler::new(Default::default())?,
        ReadServices::default(),
        Arc::new(agents::LeaseService::new(LEASE_CAPACITY, Arc::new(agents::SystemLeaseClock))?),
        data.path().to_path_buf(),
        Vec::new(),
    )?
    .with_engine_commits(engine.subscribe());
    let server = RemoteServer::new(
        binding,
        AuthSecret::from_bytes(SECRET),
        RemoteIncarnationId::try_from("engine-commit-fixture".to_owned())?,
        ProtocolText::try_from("fixture".to_owned())?,
        TransportLimits::default(),
    )?;
    let (left, right) = tokio::net::UnixStream::pair()?;
    let serving = tokio::spawn(async move { server.serve_private_stream(left).await });
    let hello = ClientHello {
        protocol_version: REMOTE_PROTOCOL_VERSION,
        client_nonce: HandshakeNonce::try_from("engine-commit-client-nonce".to_owned())?,
        client_version: ProtocolText::try_from("fixture".to_owned())?,
    };
    let client = RemoteClient::<RepositoryOperation, RepositoryResult>::connect_private_stream(
        right,
        &AuthSecret::from_bytes(SECRET),
        hello,
        TransportLimits::default(),
    )
    .await?;
    let subscribed = commit_counter(&client, baseline);
    let writer = Arc::clone(&engine);
    let committed = tokio::task::spawn_blocking(move || commit(&writer));
    let observed = tokio::time::timeout(WAIT, subscribed).await??;
    let written = committed.await??;
    assert!(written > baseline);
    assert_eq!(observed, written);
    client.shutdown().await?;
    tokio::time::timeout(WAIT, serving).await???;
    Ok(())
}
