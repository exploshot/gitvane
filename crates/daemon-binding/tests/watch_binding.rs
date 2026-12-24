#![cfg(unix)]
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};

use daemon_binding::{
    DaemonReadBinding, RepositoryOperation, RepositoryResult, watch_binding::DaemonWatchHub,
};
use providers_remote::{
    AuthSecret, Cancellation, ReadHandler, RemoteClient, RemoteServer, TransportLimits,
};
use shared_types::remote_events::{InvalidationKind, InvalidationOrder};
use shared_types::remote_protocol::*;
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::reads::ReadServices;
use workspace_runtime::remote_watch::RemoteWatchOwner;
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;
const WAIT: Duration = Duration::from_secs(10);
const MAX_COMMIT_DELIVERY: Duration = Duration::from_millis(150);
const COMMIT_SAMPLES: usize = 7;
const LEASE_CAPACITY: usize = 4;

#[tokio::test]
async fn dynamic_grant_starts_watch_and_delivers_repository_changes() -> TestResult {
    let data = tempfile::tempdir()?;
    let initial = tempfile::tempdir()?;
    git2::Repository::init(initial.path())?;
    let dynamic = tempfile::tempdir()?;
    let repo = git2::Repository::init(dynamic.path())?;
    let scope = Arc::new(RepositoryScope::default());
    for path in [initial.path(), dynamic.path()] {
        scope.grant_repository_identity(
            repository_identity_from_directory(path)?,
            path,
            GrantSource::UserDialog,
        )?;
    }
    let binding = DaemonReadBinding::with_repositories_and_watches(
        Arc::clone(&scope),
        GitScheduler::new(Default::default()).unwrap(),
        ReadServices::default(),
        Arc::new(agents::LeaseService::new(LEASE_CAPACITY, Arc::new(agents::SystemLeaseClock))?),
        data.path().to_path_buf(),
        vec![(
            ProtocolText::try_from("Initial".to_owned())?,
            Arc::new(scope.admit(initial.path())?),
        )],
    )?;
    let welcome = ServerWelcome {
        protocol_version: REMOTE_PROTOCOL_VERSION,
        client_nonce: HandshakeNonce::try_from("nonce-dynamic-watch".to_owned())?,
        session_id: RemoteSessionId::try_from("session-dynamic-watch".to_owned())?,
        incarnation: RemoteIncarnationId::try_from("daemon-dynamic-watch".to_owned())?,
        daemon_version: ProtocolText::try_from("fixture".to_owned())?,
        request_bytes: TransportLimits::default().request_bytes,
        response_bytes: TransportLimits::default().response_bytes,
    };
    binding.session_opened(&welcome)?;
    let catalog = binding.repository_grants(&welcome)?.ok_or("missing grant catalog")?;
    let mut events =
        binding.take_invalidations(&welcome)?.ok_or("missing invalidation receiver")?;
    let initial_event = tokio::time::timeout(WAIT, events.next()).await??;
    assert_eq!(catalog.repositories.len(), 1);
    assert_eq!(initial_event.grant_id, catalog.repositories[0].grant_id);
    let result = binding
        .execute(
            RpcRequest {
                jsonrpc: JsonRpcVersion::V2,
                protocol_version: REMOTE_PROTOCOL_VERSION,
                session_id: welcome.session_id.clone(),
                incarnation: welcome.incarnation.clone(),
                id: RequestId::new(1)?,
                grant_id: binding.host_grant(&welcome.session_id)?,
                method: RpcMethod::HostLiveControl,
                params: RepositoryOperation::LiveControl(
                    workspace_runtime::live_control::LiveOperation::RegisterRepository {
                        label: ProtocolText::try_from("Dynamic".to_owned())?,
                        label_policy: workspace_runtime::repository_registry::LabelPolicy::Exact,
                        repository_path: dynamic.path().to_str().ok_or("dynamic path")?.to_owned(),
                    },
                ),
            },
            Cancellation::default(),
        )
        .await?;
    let RepositoryResult::LiveControl(
        workspace_runtime::live_control::LiveResult::RepositoryRegistered(registered),
    ) = result
    else {
        return Err("unexpected registration result".into());
    };
    let grant = registered.grant_id.ok_or("missing dynamic grant")?;
    let bootstrap = tokio::time::timeout(WAIT, events.next()).await??;
    assert_eq!(bootstrap.grant_id, grant);
    std::fs::write(dynamic.path().join("source.txt"), "dynamic change\n")?;
    drop(repo);
    let path = dynamic.path().to_path_buf();
    let mut commit = tokio::task::spawn_blocking(move || {
        let repo = git2::Repository::open(&path)?;
        let signature = git2::Signature::now("Fixture", "fixture@example.test")?;
        let mut index = repo.index()?;
        index.add_path(std::path::Path::new("source.txt"))?;
        index.write()?;
        let tree = repo.find_tree(index.write_tree()?)?;
        repo.commit(Some("HEAD"), &signature, &signature, "dynamic", &tree, &[])
    });
    let mut observed = VecDeque::new();
    let oid = tokio::time::timeout(WAIT, async {
        loop {
            tokio::select! {
                result = &mut commit => break Ok::<_, Box<dyn std::error::Error>>(result??),
                event = events.next() => observed.push_back(event?),
            }
        }
    })
    .await??;
    let changed = tokio::time::timeout(WAIT, async {
        loop {
            let event = match observed.pop_front() {
                Some(event) => event,
                None => events.next().await?,
            };
            if event.grant_id == grant && event.head_oid == Some(oid.to_string()) {
                return Ok::<_, shared_errors::Error>(event);
            }
        }
    })
    .await??;
    assert!(changed.sequence > bootstrap.sequence);
    binding.close_session(&welcome.session_id)?;
    tokio::time::timeout(WAIT, binding.shutdown_and_drain()).await??;
    Ok(())
}

#[tokio::test]
async fn native_commit_pushes_bound_metadata_and_revocation_stops_the_watch() -> TestResult {
    let data = tempfile::tempdir()?;
    let root = tempfile::tempdir()?;
    let repo = git2::Repository::init(root.path())?;
    let scope = Arc::new(RepositoryScope::default());
    scope.grant_repository_identity(
        repository_identity_from_directory(root.path())?,
        root.path(),
        GrantSource::UserDialog,
    )?;
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let binding = DaemonReadBinding::with_repositories(
        Arc::clone(&scope),
        scheduler.clone(),
        ReadServices::default(),
        Arc::new(agents::LeaseService::new(4, Arc::new(agents::SystemLeaseClock))?),
        data.path().to_path_buf(),
        vec![(ProtocolText::try_from("Fixture".to_owned())?, Arc::new(scope.admit(root.path())?))],
    )?;
    let server = RemoteServer::new(
        binding.clone(),
        AuthSecret::from_bytes([7; 32]),
        RemoteIncarnationId::try_from("daemon-fixture-one".to_owned())?,
        ProtocolText::try_from("fixture".to_owned())?,
        TransportLimits::default(),
    )?;
    let (left, right) = tokio::net::UnixStream::pair()?;
    let serving = tokio::spawn(async move { server.serve_private_stream(left).await });
    let hello = ClientHello {
        protocol_version: REMOTE_PROTOCOL_VERSION,
        client_nonce: HandshakeNonce::try_from("nonce-fixture-one".to_owned())?,
        client_version: ProtocolText::try_from("fixture".to_owned())?,
    };
    let mut client = RemoteClient::<RepositoryOperation, RepositoryResult>::connect_private_stream(
        right,
        &AuthSecret::from_bytes([7; 32]),
        hello,
        TransportLimits::default(),
    )
    .await?;
    assert_eq!(client.repository_grants().repositories.len(), 1);
    let grant = client.repository_grants().repositories[0].grant_id.clone();
    let owner = RemoteWatchOwner {
        session: client.welcome().session_id.clone(),
        incarnation: client.welcome().incarnation.clone(),
        grant: grant.clone(),
    };
    let authority = binding.capture_grant(&owner.session, &owner.incarnation, &owner.grant)?;
    let hub = DaemonWatchHub::new(scope, scheduler);
    let lease = hub.start(authority, owner.clone()).await?.ok_or("watch startup was cancelled")?;
    let mut events = client.take_invalidations().ok_or("missing invalidation receiver")?;
    let first = tokio::time::timeout(WAIT, events.next()).await??;
    assert_eq!(first.grant_id, grant);
    assert_eq!(first.sequence.value(), 1);
    assert!(first.head_oid.is_none());
    let mut order = InvalidationOrder::default();
    order.accept(&first, &owner.session, &owner.incarnation)?;
    let objects = repo.path().join("objects");
    let object_directories_before: Vec<_> = std::fs::read_dir(&objects)?
        .map(|entry| entry.map(|entry| entry.file_name()))
        .collect::<std::io::Result<_>>()?;
    assert!(!repo.path().join("logs").exists());
    let signature = git2::Signature::now("Fixture", "fixture@example.test")?;
    let mut index = repo.index()?;
    let mut parent = None;
    let mut latencies = Vec::with_capacity(COMMIT_SAMPLES);
    for sample in 0..COMMIT_SAMPLES {
        std::fs::write(root.path().join("source.txt"), format!("change {sample}\n"))?;
        index.add_path(std::path::Path::new("source.txt"))?;
        index.write()?;
        let tree = repo.find_tree(index.write_tree()?)?;
        let parent_commit = parent.map(|oid| repo.find_commit(oid)).transpose()?;
        let parents: Vec<_> = parent_commit.iter().collect();
        let committed_at = Instant::now();
        let oid =
            repo.commit(Some("HEAD"), &signature, &signature, "agent commit", &tree, &parents)?;
        let mut saw_resync = false;
        let changed = tokio::time::timeout(WAIT, async {
            loop {
                let event = events.next().await?;
                assert_eq!(event.grant_id, grant);
                order.accept(&event, &owner.session, &owner.incarnation)?;
                saw_resync |= event.kind == InvalidationKind::ResyncRequired;
                if event.kind == InvalidationKind::Changed
                    && event.head_oid == Some(oid.to_string())
                {
                    return Ok::<_, shared_errors::Error>(event);
                }
            }
        })
        .await??;
        latencies.push(committed_at.elapsed());
        assert_eq!(changed.dirty_worktrees, vec![grant.clone()]);
        assert!(
            changed.updated_refs.iter().any(|name| name.starts_with("refs/heads/")) || saw_resync
        );
        parent = Some(oid);
    }
    assert!(!latencies.is_empty());
    latencies.sort_unstable();
    let median = latencies[latencies.len() / 2];
    assert!(median < MAX_COMMIT_DELIVERY, "median commit to client invalidation took {median:?}");
    assert!(repo.path().join("logs").is_dir());
    assert!(std::fs::read_dir(&objects)?.any(|entry| {
        entry.is_ok_and(|entry| !object_directories_before.contains(&entry.file_name()))
    }));
    assert!(binding.revoke_grant(&owner.session, &grant).await?);
    tokio::time::timeout(WAIT, lease.stop()).await??;
    client.close().await?;
    tokio::time::timeout(WAIT, serving).await???;
    Ok(())
}
