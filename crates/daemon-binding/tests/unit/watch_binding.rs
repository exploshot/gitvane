use std::collections::BTreeMap;
use std::convert::TryFrom;

use git_engine::RepositoryWatchSnapshot;
use providers_remote::{AuthSecret, RemoteClient, RemoteServer, TransportLimits};
use shared_types::remote_events::{InvalidationKind, MAX_REF_BYTES};
use shared_types::remote_protocol::{
    ClientHello, RemoteGrantId, RemoteIncarnationId, RemoteSessionId,
};
use workspace_runtime::remote_watch::{RemoteInvalidation, RemoteWatchBinding, RemoteWatchOwner};

const WATCH_FAILURE_SESSION: &str = "session-watch-failure-regression";
const WATCH_FAILURE_REF_PATH: &str = ".git/refs/heads/watch-failure";
const WATCH_FAILURE_REF_CONTENT: &str = "not-an-object-id\n";
const WATCH_HEAD_PATH: &str = ".git/HEAD";
const WATCH_SNAPSHOT_OPERATION: &str = "repository_watch_snapshot";
const WATCH_RETRY_DEADLINE: Duration =
    WATCH_RETRY_MAX_BACKOFF.saturating_mul(WATCH_RETRY_MAX_ATTEMPTS).saturating_add(DEADLINE);

#[tokio::test]
async fn active_snapshot_failure_resyncs_and_keeps_session_open()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let (root, scope, scheduler, _) = fixture();
    let template = welcome(WATCH_FAILURE_SESSION);
    let binding = DaemonReadBinding::with_repositories(
        Arc::clone(&scope),
        scheduler.clone(),
        ReadServices::default(),
        leases(),
        std::env::temp_dir(),
        vec![(template.daemon_version.clone(), Arc::new(scope.admit(root.path())?))],
    )?;
    let secret = AuthSecret::generate()?;
    let server = RemoteServer::new(
        binding.clone(),
        secret.clone(),
        template.incarnation,
        template.daemon_version.clone(),
        TransportLimits::default(),
    )?;
    let (left, right) = tokio::net::UnixStream::pair()?;
    let serving = tokio::spawn(async move { server.serve_private_stream(left).await });
    let mut client = RemoteClient::<RepositoryOperation, RepositoryResult>::connect_private_stream(
        right,
        &secret,
        ClientHello {
            protocol_version: REMOTE_PROTOCOL_VERSION,
            client_nonce: template.client_nonce,
            client_version: template.daemon_version,
        },
        TransportLimits::default(),
    )
    .await?;
    assert_eq!(client.repository_grants().repositories.len(), 1);
    let owner = RemoteWatchOwner {
        session: client.welcome().session_id.clone(),
        incarnation: client.welcome().incarnation.clone(),
        grant: client.repository_grants().repositories[0].grant_id.clone(),
    };
    let authority = binding.capture_grant(&owner.session, &owner.incarnation, &owner.grant)?;
    let sink = authority.invalidations()?;
    let hub = DaemonWatchHub::new(Arc::clone(&scope), scheduler);
    let lease =
        hub.start(authority.clone(), owner.clone()).await?.ok_or("watch startup was cancelled")?;
    let mut events = client.take_invalidations().ok_or("missing invalidation receiver")?;
    let first = tokio::time::timeout(DEADLINE, events.next()).await??;
    assert_eq!(first.kind, InvalidationKind::Changed);
    assert_eq!(first.grant_id, owner.grant);
    assert!(!sink.closure_requested()?);

    std::fs::write(root.path().join(WATCH_FAILURE_REF_PATH), WATCH_FAILURE_REF_CONTENT)?;
    let failed = tokio::time::timeout(DEADLINE, lease.wait_until_revoked(&authority)).await?;
    assert!(
        matches!(failed, Err(Error::Git { operation, .. }) if operation == WATCH_SNAPSHOT_OPERATION)
    );
    let resync = tokio::time::timeout(DEADLINE, events.next()).await??;
    assert_eq!(resync.kind, InvalidationKind::ResyncRequired);
    assert_eq!(resync.grant_id, owner.grant);
    assert!(!sink.closure_requested()?);
    assert!(!serving.is_finished());
    assert!(authority.checkpoint().is_ok());
    tokio::time::timeout(DEADLINE, client.shutdown()).await??;
    tokio::time::timeout(DEADLINE, serving).await???;
    tokio::time::timeout(DEADLINE, binding.shutdown_and_drain()).await??;
    Ok(())
}

#[tokio::test]
async fn exhausted_watch_publishes_watch_stopped_for_grant()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let (root, scope, scheduler, mut binding) = fixture();
    let welcome = welcome(WATCH_FAILURE_SESSION);
    binding.session_opened(&welcome)?;
    let grant_id = binding.grant_repository(&welcome.session_id, root.path()).await?;
    let session = binding.session(&welcome.session_id)?;
    let grant = session.grants.lock().unwrap().get(&grant_id).cloned().unwrap();
    let mut events =
        binding.take_invalidations(&welcome)?.ok_or("missing invalidation receiver")?;
    std::fs::remove_file(root.path().join(WATCH_HEAD_PATH))?;
    binding.watches = Some(DaemonWatchHub::new(scope, scheduler));
    binding.start_watch(&welcome.session_id, &session, &grant_id, &grant)?;
    assert_eq!(binding.lifecycle.watches.load(Ordering::Acquire), 1);
    tokio::time::timeout(WATCH_RETRY_DEADLINE, async {
        loop {
            let notified = binding.lifecycle.watches_drained.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if binding.lifecycle.watches.load(Ordering::Acquire) == 0 {
                break;
            }
            notified.await;
        }
    })
    .await?;
    assert!(!binding.lifecycle.watch_exhausted.lock().unwrap().is_empty());
    assert!(!session.invalidations.closure_requested()?);
    let mut stopped = tokio::time::timeout(DEADLINE, events.next()).await??;
    while stopped.kind != InvalidationKind::WatchStopped {
        assert_eq!(stopped.kind, InvalidationKind::ResyncRequired);
        stopped = tokio::time::timeout(DEADLINE, events.next()).await??;
    }
    assert_eq!(stopped.grant_id, grant_id);
    assert!(matches!(
        tokio::time::timeout(DEADLINE, binding.shutdown_and_drain()).await?,
        Err(Error::RemoteWatchRetriesExhausted { attempts: WATCH_RETRY_MAX_ATTEMPTS, .. })
    ));
    Ok(())
}

#[tokio::test]
async fn restart_watch_resyncs_exhausted_grant()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let (root, scope, scheduler, mut binding) = fixture();
    let welcome = welcome(WATCH_FAILURE_SESSION);
    binding.session_opened(&welcome)?;
    let grant_id = binding.grant_repository(&welcome.session_id, root.path()).await?;
    let session = binding.session(&welcome.session_id)?;
    let grant = session.grants.lock().unwrap().get(&grant_id).cloned().unwrap();
    let mut events =
        binding.take_invalidations(&welcome)?.ok_or("missing invalidation receiver")?;
    let head = std::fs::read(root.path().join(WATCH_HEAD_PATH))?;
    std::fs::remove_file(root.path().join(WATCH_HEAD_PATH))?;
    binding.watches = Some(DaemonWatchHub::new(scope, scheduler));
    binding.start_watch(&welcome.session_id, &session, &grant_id, &grant)?;
    assert_eq!(binding.lifecycle.watches.load(Ordering::Acquire), 1);
    tokio::time::timeout(WATCH_RETRY_DEADLINE, async {
        loop {
            let notified = binding.lifecycle.watches_drained.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if binding.lifecycle.watches.load(Ordering::Acquire) == 0 {
                break;
            }
            notified.await;
        }
    })
    .await?;
    assert!(!binding.lifecycle.watch_exhausted.lock().unwrap().is_empty());
    assert!(!session.invalidations.closure_requested()?);
    let mut stopped = tokio::time::timeout(DEADLINE, events.next()).await??;
    while stopped.kind != InvalidationKind::WatchStopped {
        assert_eq!(stopped.kind, InvalidationKind::ResyncRequired);
        stopped = tokio::time::timeout(DEADLINE, events.next()).await??;
    }
    assert_eq!(stopped.grant_id, grant_id);
    assert_eq!(session.invalidations.latest_kind(&grant_id)?, Some(InvalidationKind::WatchStopped));
    std::fs::write(root.path().join(WATCH_HEAD_PATH), head)?;
    let restart = RpcRequest {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        session_id: welcome.session_id.clone(),
        incarnation: welcome.incarnation.clone(),
        id: RequestId::new(1)?,
        grant_id: grant_id.clone(),
        method: RpcMethod::RepositoryMutation,
        params: RepositoryOperation::RestartWatch,
    };
    assert!(matches!(
        binding.execute(restart, Cancellation::default()).await?,
        RepositoryResult::WatchRestarted
    ));
    assert!(binding.lifecycle.watch_exhausted.lock().unwrap().is_empty());
    let mut resync = tokio::time::timeout(DEADLINE, events.next()).await??;
    while resync.kind != InvalidationKind::ResyncRequired {
        resync = tokio::time::timeout(DEADLINE, events.next()).await??;
    }
    assert_eq!(resync.grant_id, grant_id);
    assert_eq!(
        session.invalidations.latest_kind(&grant_id)?,
        Some(InvalidationKind::ResyncRequired)
    );
    binding.close_session(&welcome.session_id)?;
    tokio::time::timeout(DEADLINE, binding.shutdown_and_drain()).await??;
    Ok(())
}

#[test]
fn individually_invalid_changed_refs_require_resync()
-> std::result::Result<(), Box<dyn std::error::Error>> {
    let oversized_ref = format!("refs/heads/{}", "x".repeat(MAX_REF_BYTES));
    assert!(oversized_ref.len() > MAX_REF_BYTES);

    let owner = RemoteWatchOwner {
        session: RemoteSessionId::try_from(String::from("session-watch-regression"))?,
        incarnation: RemoteIncarnationId::try_from(String::from("daemon-watch-regression"))?,
        grant: RemoteGrantId::try_from(String::from("grant-watch-regression"))?,
    };
    let binding = RemoteWatchBinding { owner, epoch: 1 };
    assert_ref_resync(oversized_ref, &binding)?;
    assert_ref_resync(String::from("heads/main"), &binding)?;
    Ok(())
}

fn assert_ref_resync(
    name: String,
    binding: &RemoteWatchBinding,
) -> std::result::Result<(), Box<dyn std::error::Error>> {
    let previous =
        RepositoryWatchSnapshot { head_oid: None, refs: BTreeMap::new(), truncated: false };
    let current = RepositoryWatchSnapshot {
        head_oid: None,
        refs: BTreeMap::from([(name, String::from("target"))]),
        truncated: false,
    };
    let (event, kind) = crate::watch_binding::build_invalidation(
        &previous,
        &current,
        RemoteInvalidation::Changed { sequence: 1, ref_changes: None },
        binding,
        1,
    )?;

    assert_eq!(kind, InvalidationKind::ResyncRequired);
    assert_eq!(event.kind, InvalidationKind::ResyncRequired);
    assert!(event.updated_refs.is_empty());
    event.validate()?;
    Ok(())
}
