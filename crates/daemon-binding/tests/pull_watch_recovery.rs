#![cfg(unix)]
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use daemon_binding::{DaemonReadBinding, RepositoryOperation, RepositoryResult};
use git2::{BranchType, Oid, Repository, WorktreeAddOptions};
use providers_remote::{AuthSecret, HostSshAgent, RemoteClient, RemoteServer, TransportLimits};
use shared_types::remote_events::InvalidationKind;
use shared_types::remote_protocol::*;
use shared_types::{BranchCreateRequest, PullPolicy, PullRequest, PullStatus};
use workspace_runtime::jobs::GitScheduler;
use workspace_runtime::reads::{ReadOperation, ReadResult, ReadServices};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};
use workspace_runtime::transport::{TransportOperation, TransportResult};

type TestResult = Result<(), Box<dyn std::error::Error>>;
const WAIT: Duration = Duration::from_secs(10);
const FIXTURE_FILE: &str = "file.txt";
const INITIAL_CONTENT: &str = "initial\n";
const SECOND_CONTENT: &str = "second\n";
const THIRD_CONTENT: &str = "third\n";
const LINKED_BRANCH: &str = "linked";
const FILE_MODE: i32 = 0o100644;

fn commit_file(
    repo: &Repository,
    ref_name: &str,
    parent_oid: Option<Oid>,
    content: &str,
) -> Result<Oid, Box<dyn std::error::Error>> {
    let blob = repo.blob(content.as_bytes())?;
    let parent_commit = parent_oid.map(|oid| repo.find_commit(oid)).transpose()?;
    let parent_tree = parent_commit.as_ref().map(|commit| commit.tree()).transpose()?;
    let mut builder = repo.treebuilder(parent_tree.as_ref())?;
    builder.insert(FIXTURE_FILE, blob, FILE_MODE)?;
    let tree = repo.find_tree(builder.write()?)?;
    let signature = git2::Signature::now("Fixture", "fixture@example.test")?;
    let parents: Vec<&git2::Commit> = parent_commit.iter().collect();
    Ok(repo.commit(Some(ref_name), &signature, &signature, "fixture commit", &tree, &parents)?)
}

fn advance_remote(remote: &Repository, content: &str) -> Result<Oid, Box<dyn std::error::Error>> {
    let parent = remote.find_reference("refs/heads/main")?.peel_to_commit()?.id();
    commit_file(remote, "refs/heads/main", Some(parent), content)
}

struct Fixture {
    _root: tempfile::TempDir,
    remote: Repository,
    consumer_path: PathBuf,
}

impl Fixture {
    fn new() -> Result<Self, Box<dyn std::error::Error>> {
        let root = tempfile::tempdir()?;
        let bare_path = root.path().join("remote.git");
        let remote = Repository::init_bare(&bare_path)?;
        commit_file(&remote, "refs/heads/main", None, INITIAL_CONTENT)?;
        remote.set_head("refs/heads/main")?;
        let consumer_path = root.path().join("consumer");
        Repository::clone(bare_path.to_str().ok_or("non-utf8 path")?, &consumer_path)?;
        Ok(Self { _root: root, remote, consumer_path })
    }

    fn add_linked_worktree(&self) -> Result<PathBuf, Box<dyn std::error::Error>> {
        let consumer = Repository::open(&self.consumer_path)?;
        let exclude_path = self.consumer_path.join(".git").join("info").join("exclude");
        let mut exclude =
            std::fs::OpenOptions::new().append(true).create(true).open(&exclude_path)?;
        writeln!(exclude, "linked-wt/")?;
        let head_commit = consumer.head()?.peel_to_commit()?;
        let branch = consumer.branch(LINKED_BRANCH, &head_commit, false)?;
        let linked_path = self.consumer_path.join("linked-wt");
        let mut options = WorktreeAddOptions::new();
        options.reference(Some(branch.get()));
        consumer.worktree(LINKED_BRANCH, &linked_path, Some(&options))?;
        let mut branch = consumer.find_branch(LINKED_BRANCH, BranchType::Local)?;
        branch.set_upstream(Some("origin/main"))?;
        Ok(linked_path)
    }
}

fn build_binding(target_root: &Path) -> Result<DaemonReadBinding, Box<dyn std::error::Error>> {
    let scope = Arc::new(RepositoryScope::default());
    scope.grant_repository_identity(
        repository_identity_from_directory(target_root)?,
        target_root,
        GrantSource::UserDialog,
    )?;
    let scheduler = GitScheduler::new(Default::default()).unwrap();
    let binding = DaemonReadBinding::with_repositories_and_watches(
        Arc::clone(&scope),
        scheduler,
        ReadServices::default(),
        Arc::new(agents::LeaseService::new(4, Arc::new(agents::SystemLeaseClock::default()))?),
        vec![(ProtocolText::try_from("Fixture".to_owned())?, Arc::new(scope.admit(target_root)?))],
    )?;
    Ok(binding.with_transport_credentials(Arc::new(HostSshAgent::disabled())))
}

async fn connect(
    binding: DaemonReadBinding,
    secret: u8,
) -> Result<
    (
        RemoteClient<RepositoryOperation, RepositoryResult>,
        tokio::task::JoinHandle<shared_errors::Result<()>>,
        DaemonReadBinding,
    ),
    Box<dyn std::error::Error>,
> {
    let binding_handle = binding.clone();
    let server = RemoteServer::new(
        binding,
        AuthSecret::from_bytes([secret; 32]),
        RemoteIncarnationId::try_from(format!("watch-recovery-{secret}"))?,
        ProtocolText::try_from("fixture".to_owned())?,
        TransportLimits::default(),
    )?;
    let (left, right) = tokio::net::UnixStream::pair()?;
    let serving = tokio::spawn(async move { server.serve_private_stream(left).await });
    let hello = ClientHello {
        protocol_version: REMOTE_PROTOCOL_VERSION,
        client_nonce: HandshakeNonce::try_from(format!("watch-recovery-client-nonce-{secret}"))?,
        client_version: ProtocolText::try_from("fixture".to_owned())?,
    };
    let client = RemoteClient::<RepositoryOperation, RepositoryResult>::connect_private_stream(
        right,
        &AuthSecret::from_bytes([secret; 32]),
        hello,
        TransportLimits::default(),
    )
    .await?;
    Ok((client, serving, binding_handle))
}

async fn pull_fast_forward(
    client: &RemoteClient<RepositoryOperation, RepositoryResult>,
    grant: RemoteGrantId,
) -> Result<shared_types::PullOutcome, Box<dyn std::error::Error>> {
    let response = client
        .request(
            grant,
            RepositoryOperation::Transport(TransportOperation::Pull {
                request: PullRequest { policy: PullPolicy::FastForwardOnly },
            }),
        )
        .await?;
    match response {
        RpcResponse::Success(success) => match success.result {
            RepositoryResult::Transport(TransportResult::Pull(outcome)) => Ok(outcome),
            _ => Err("unexpected pull result".into()),
        },
        RpcResponse::Failure(failure) => {
            Err(format!("pull request failed: {:?}", failure.error).into())
        }
    }
}

async fn assert_status_read_succeeds(
    client: &RemoteClient<RepositoryOperation, RepositoryResult>,
    grant: RemoteGrantId,
) -> TestResult {
    let response =
        client.request(grant, RepositoryOperation::Read(ReadOperation::Status {})).await?;
    match response {
        RpcResponse::Success(success) => match success.result {
            RepositoryResult::Read(ReadResult::Status(status)) => {
                assert!(status.entries.is_empty());
                Ok(())
            }
            _ => Err("unexpected status result".into()),
        },
        RpcResponse::Failure(_) => Err("status read failed".into()),
    }
}

fn recovery_roots_for_target(
    registered_root: &Path,
    target_root: &Path,
) -> Result<Vec<PathBuf>, Box<dyn std::error::Error>> {
    let registered = registered_root.to_str().ok_or("non-utf8 path")?;
    let target_gitdir = Repository::open(target_root)?.path().canonicalize()?;
    let roots = git_engine::repository_recovery_watch_roots(registered)?;
    Ok(roots.into_iter().filter(|root| root.parent() == Some(target_gitdir.as_path())).collect())
}

async fn exercise_pull_watch_recovery(
    remote: &Repository,
    registered_root: &Path,
    target_root: &Path,
    worktree_floor: usize,
    secret: u8,
) -> TestResult {
    let registered = registered_root.to_str().ok_or("non-utf8 path")?;
    let worktrees = git_engine::list_worktrees(registered)?;
    assert!(!worktrees.is_empty());
    assert!(worktrees.len() >= worktree_floor);
    let non_prunable_worktrees = worktrees.iter().filter(|worktree| !worktree.prunable).count();
    assert!(non_prunable_worktrees > 0);
    let all_roots_before = git_engine::repository_recovery_watch_roots(registered)?;
    assert_eq!(all_roots_before.len(), non_prunable_worktrees * 2);

    let target_roots_before = recovery_roots_for_target(registered_root, target_root)?;
    assert_eq!(target_roots_before.len(), 2);
    for root in &target_roots_before {
        assert!(!root.exists());
    }

    let initial_target_head =
        Repository::open(target_root)?.head()?.target().ok_or("missing target head")?;

    let binding = build_binding(target_root)?;
    let (mut client, serving, binding_handle) = connect(binding, secret).await?;
    let grants = &client.repository_grants().repositories;
    assert_eq!(grants.len(), 1);
    let grant = grants[0].grant_id.clone();
    let mut events = client.take_invalidations().ok_or("missing invalidation receiver")?;
    eprintln!("phase: initial-invalidation");
    let initial_event = tokio::time::timeout(WAIT, events.next()).await??;
    assert_eq!(initial_event.grant_id, grant);
    assert_eq!(initial_event.head_oid.as_deref(), Some(initial_target_head.to_string().as_str()));

    let first_oid = advance_remote(remote, SECOND_CONTENT)?;
    eprintln!("phase: first-pull");
    let first_outcome = pull_fast_forward(&client, grant.clone()).await?;
    assert_eq!(first_outcome.status, PullStatus::FastForwarded);
    assert_eq!(first_outcome.target_oid, Some(first_oid.to_string()));
    assert_eq!(first_outcome.head_oid, Some(first_oid.to_string()));

    let reopened = Repository::open(target_root)?;
    assert_eq!(reopened.head()?.target(), Some(first_oid));
    assert_eq!(std::fs::read_to_string(target_root.join(FIXTURE_FILE))?, SECOND_CONTENT);
    assert!(reopened.statuses(None)?.is_empty());

    let first_oid_text = first_oid.to_string();
    eprintln!("phase: first-invalidation");
    tokio::time::timeout(WAIT, async {
        loop {
            let event = events.next().await?;
            if event.head_oid.as_deref() == Some(first_oid_text.as_str()) {
                return Ok::<_, shared_errors::Error>(event);
            }
        }
    })
    .await??;
    assert_status_read_succeeds(&client, grant.clone()).await?;

    let target_roots_after_first = recovery_roots_for_target(registered_root, target_root)?;
    assert_eq!(target_roots_after_first.len(), 2);
    for root in &target_roots_after_first {
        assert!(root.exists());
    }

    let second_oid = advance_remote(remote, THIRD_CONTENT)?;
    eprintln!("phase: second-pull");
    let second_outcome = pull_fast_forward(&client, grant.clone()).await?;
    assert_eq!(second_outcome.status, PullStatus::FastForwarded);
    assert_eq!(second_outcome.target_oid, Some(second_oid.to_string()));
    assert_eq!(second_outcome.head_oid, Some(second_oid.to_string()));

    let reopened = Repository::open(target_root)?;
    assert_eq!(reopened.head()?.target(), Some(second_oid));
    assert_eq!(std::fs::read_to_string(target_root.join(FIXTURE_FILE))?, THIRD_CONTENT);
    assert!(reopened.statuses(None)?.is_empty());

    let second_oid_text = second_oid.to_string();
    eprintln!("phase: second-invalidation");
    tokio::time::timeout(WAIT, async {
        loop {
            let event = events.next().await?;
            if event.head_oid.as_deref() == Some(second_oid_text.as_str()) {
                return Ok::<_, shared_errors::Error>(event);
            }
        }
    })
    .await??;
    assert_status_read_succeeds(&client, grant).await?;

    client.close().await?;
    tokio::time::timeout(WAIT, serving).await???;
    tokio::time::timeout(WAIT, binding_handle.shutdown_and_drain()).await??;
    Ok(())
}

#[tokio::test]
async fn pull_over_watch_recovers_main_worktree_recovery_roots() -> TestResult {
    let fixture = Fixture::new()?;
    exercise_pull_watch_recovery(
        &fixture.remote,
        &fixture.consumer_path,
        &fixture.consumer_path,
        1,
        11,
    )
    .await
}

#[tokio::test]
async fn pull_over_watch_recovers_linked_worktree_recovery_roots() -> TestResult {
    let fixture = Fixture::new()?;
    let linked_path = fixture.add_linked_worktree()?;
    let main_repo = Repository::open(&fixture.consumer_path)?;
    let main_head_before = main_repo.head()?.target().ok_or("missing main head")?;
    let linked_head_before =
        Repository::open(&linked_path)?.head()?.target().ok_or("missing linked head")?;

    exercise_pull_watch_recovery(&fixture.remote, &fixture.consumer_path, &linked_path, 2, 22)
        .await?;

    let main_head_after = Repository::open(&fixture.consumer_path)?.head()?.target();
    assert_eq!(main_head_after, Some(main_head_before));
    let linked_head_after = Repository::open(&linked_path)?.head()?.target();
    assert_ne!(linked_head_after, Some(linked_head_before));
    Ok(())
}

#[tokio::test]
async fn new_ref_directory_restarts_push_updates_for_the_same_session() -> TestResult {
    let fixture = Fixture::new()?;
    let registered = fixture.consumer_path.to_str().ok_or("non-utf8 path")?;
    let head =
        Repository::open(&fixture.consumer_path)?.head()?.target().ok_or("missing fixture head")?;
    let head_text = head.to_string();
    let binding = build_binding(&fixture.consumer_path)?;
    let (mut client, serving, binding_handle) = connect(binding, 33).await?;
    let grants = &client.repository_grants().repositories;
    assert_eq!(grants.len(), 1);
    let grant = grants[0].grant_id.clone();
    let mut events = client.take_invalidations().ok_or("missing invalidation receiver")?;
    let initial = tokio::time::timeout(WAIT, events.next()).await??;
    assert_eq!(initial.grant_id, grant);
    assert_eq!(initial.sequence.value(), 1);

    let first_branch = "topic/first";
    git_engine::create_branch(
        registered,
        &BranchCreateRequest {
            branch_name: first_branch.to_owned(),
            start_point: head_text.clone(),
        },
    )?;
    let terminal = tokio::time::timeout(WAIT, async {
        loop {
            let event = events.next().await?;
            if event.kind == InvalidationKind::ResyncRequired {
                return Ok::<_, shared_errors::Error>(event);
            }
        }
    })
    .await??;
    assert_eq!(terminal.epoch, initial.epoch);
    let replacement = tokio::time::timeout(WAIT, events.next()).await??;
    assert!(replacement.epoch > initial.epoch);
    assert_eq!(replacement.sequence.value(), 1);

    let second_branch = "topic/second";
    git_engine::create_branch(
        registered,
        &BranchCreateRequest {
            branch_name: second_branch.to_owned(),
            start_point: head_text.clone(),
        },
    )?;
    let expected_ref = format!("refs/heads/{second_branch}");
    let mut previous_epoch = replacement.epoch;
    let mut previous_sequence = replacement.sequence;
    let mut previous_resync = replacement.kind == InvalidationKind::ResyncRequired;
    let mut saw_resync = previous_resync;
    let changed = tokio::time::timeout(WAIT, async {
        loop {
            let event = events.next().await?;
            assert_eq!(event.grant_id, grant);
            if event.epoch == previous_epoch {
                assert!(event.sequence > previous_sequence);
            } else {
                assert!(event.epoch > previous_epoch);
                assert!(previous_resync || event.kind == InvalidationKind::ResyncRequired);
            }
            previous_epoch = event.epoch;
            previous_sequence = event.sequence;
            previous_resync = event.kind == InvalidationKind::ResyncRequired;
            saw_resync |= previous_resync;
            if event.updated_refs.iter().any(|name| name == &expected_ref)
                || (event.kind == InvalidationKind::Changed
                    && event.epoch > replacement.epoch
                    && saw_resync)
            {
                return Ok::<_, shared_errors::Error>(event);
            }
        }
    })
    .await??;
    assert_eq!(changed.head_oid.as_deref(), Some(head_text.as_str()));
    if !changed.updated_refs.iter().any(|name| name == &expected_ref) {
        let response = client.request(grant.clone(), ReadOperation::Branches {}.into()).await?;
        assert!(
            matches!(response, RpcResponse::Success(success) if matches!(success.result, RepositoryResult::Read(ReadResult::Branches(branches)) if branches.iter().any(|branch| branch.full_name == expected_ref)))
        );
    }

    client.close().await?;
    tokio::time::timeout(WAIT, serving).await???;
    tokio::time::timeout(WAIT, binding_handle.shutdown_and_drain()).await??;
    Ok(())
}
