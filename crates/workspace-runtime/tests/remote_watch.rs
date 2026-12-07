use std::sync::Arc;
use std::time::Duration;

use shared_types::remote_protocol::{RemoteGrantId, RemoteIncarnationId, RemoteSessionId};
use workspace_runtime::remote_watch::{RemoteInvalidation, RemoteWatchOwner, RemoteWatchQueue};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;
const GIT_DIRECTORY: &str = ".git";
const TEMPORARY_GIT_DIRECTORY: &str = ".git-temporary";
const BEFORE_FIRST_INVALIDATION_SEQUENCE: u64 = 0;
const FIRST_INVALIDATION_SEQUENCE: u64 = 1;
const COALESCED_INVALIDATION_SEQUENCE: u64 = 2;

fn owner() -> Result<RemoteWatchOwner, shared_errors::Error> {
    Ok(RemoteWatchOwner {
        session: RemoteSessionId::try_from("session-fixture-one".to_owned())?,
        incarnation: RemoteIncarnationId::try_from("daemon-fixture-one".to_owned())?,
        grant: RemoteGrantId::try_from("grant-fixture-one".to_owned())?,
    })
}
type Fixture = (tempfile::TempDir, Arc<RepositoryScope>, RemoteWatchQueue, String);

fn fixture() -> Result<Fixture, Box<dyn std::error::Error>> {
    let root = tempfile::tempdir()?;
    git2::Repository::init(root.path())?;
    let scope = Arc::new(RepositoryScope::default());
    let identity = repository_identity_from_directory(root.path())?;
    let key = identity.as_str().to_owned();
    scope.grant_repository_identity(identity, root.path(), GrantSource::UserDialog)?;
    let admission = Arc::new(scope.admit(root.path())?);
    let queue = RemoteWatchQueue::new(Arc::clone(&scope), admission, owner()?)?;
    Ok((root, scope, queue, key))
}

#[tokio::test]
async fn ownership_and_epoch_refusal_preserves_current_subscription() -> TestResult {
    let (_root, _scope, queue, _) = fixture()?;
    let binding = queue.binding().clone();
    for component in ["session", "incarnation", "grant", "epoch"] {
        let mut stale = binding.clone();
        match component {
            "session" => {
                stale.owner.session = RemoteSessionId::try_from("session-fixture-two".to_owned())?
            }
            "incarnation" => {
                stale.owner.incarnation =
                    RemoteIncarnationId::try_from("daemon-fixture-two".to_owned())?
            }
            "grant" => stale.owner.grant = RemoteGrantId::try_from("grant-fixture-two".to_owned())?,
            _ => stale.epoch += 1,
        }
        assert!(queue.publish(&stale).is_err());
        assert!(queue.close(&stale).is_err());
        assert!(queue.next(&stale).await.is_err());
    }
    queue.publish(&binding)?;
    assert_eq!(
        queue.next(&binding).await?,
        RemoteInvalidation::Changed { sequence: 1, ref_changes: None }
    );
    queue.publish(&binding)?;
    assert_eq!(
        queue.next(&binding).await?,
        RemoteInvalidation::Changed { sequence: 2, ref_changes: None }
    );
    Ok(())
}

#[tokio::test]
async fn bounded_overflow_requires_resynchronization_and_replacement_epoch() -> TestResult {
    let (root, scope, queue, _) = fixture()?;
    let binding = queue.binding().clone();
    for _ in 0..5 {
        queue.publish(&binding)?;
    }
    assert_eq!(queue.next(&binding).await?, RemoteInvalidation::ResyncRequired { sequence: 5 });
    assert!(queue.publish(&binding).is_err());
    assert!(queue.next(&binding).await.is_err());
    let replacement =
        RemoteWatchQueue::new(Arc::clone(&scope), Arc::new(scope.admit(root.path())?), owner()?)?;
    assert_ne!(replacement.binding().epoch, binding.epoch);
    assert!(replacement.publish(&binding).is_err());
    replacement.publish(replacement.binding())?;
    assert_eq!(
        replacement.next(replacement.binding()).await?,
        RemoteInvalidation::Changed { sequence: 1, ref_changes: None }
    );
    Ok(())
}

#[tokio::test]
async fn topology_resync_replaces_pending_changes_with_one_terminal_marker() -> TestResult {
    let (_root, _scope, queue, _) = fixture()?;
    let binding = queue.binding().clone();
    queue.publish(&binding)?;
    queue.publish(&binding)?;
    queue.require_resync(&binding)?;
    assert_eq!(queue.next(&binding).await?, RemoteInvalidation::ResyncRequired { sequence: 3 });
    assert!(queue.next(&binding).await.is_err());
    assert!(queue.publish(&binding).is_err());
    assert!(queue.require_resync(&binding).is_err());
    Ok(())
}

#[tokio::test]
async fn pending_resync_subsumes_later_publications_until_it_is_delivered() -> TestResult {
    let (_root, _scope, queue, _) = fixture()?;
    let binding = queue.binding().clone();
    queue.require_resync(&binding)?;
    queue.publish(&binding)?;
    queue.require_resync(&binding)?;
    queue.publish_changes(&binding, Some(vec!["refs/heads/main".to_owned()]))?;
    assert_eq!(queue.next(&binding).await?, RemoteInvalidation::ResyncRequired { sequence: 1 });
    assert!(queue.next(&binding).await.is_err());
    assert!(queue.publish(&binding).is_err());
    assert!(queue.require_resync(&binding).is_err());
    Ok(())
}

#[tokio::test]
async fn overflow_resync_subsumes_the_publication_that_follows_it() -> TestResult {
    let (_root, _scope, queue, _) = fixture()?;
    let binding = queue.binding().clone();
    for _ in 0..5 {
        queue.publish(&binding)?;
    }
    queue.publish(&binding)?;
    assert_eq!(queue.next(&binding).await?, RemoteInvalidation::ResyncRequired { sequence: 5 });
    assert!(queue.next(&binding).await.is_err());
    Ok(())
}

#[tokio::test]
async fn revoke_and_regrant_cannot_deliver_previously_queued_events() -> TestResult {
    let (root, scope, queue, identity) = fixture()?;
    let binding = queue.binding().clone();
    queue.publish(&binding)?;
    assert!(scope.remove_repository_grant(&identity)?);
    scope.grant_repository_identity(
        repository_identity_from_directory(root.path())?,
        root.path(),
        GrantSource::UserDialog,
    )?;
    assert!(queue.next(&binding).await.is_err());
    assert!(queue.publish(&binding).is_err());
    Ok(())
}

#[tokio::test]
async fn transient_repository_validation_error_preserves_remote_watch_events() -> TestResult {
    let (root, _scope, queue, _) = fixture()?;
    let binding = queue.binding().clone();
    queue.publish(&binding)?;
    let git_directory = root.path().join(GIT_DIRECTORY);
    let temporary_git_directory = root.path().join(TEMPORARY_GIT_DIRECTORY);
    std::fs::rename(&git_directory, &temporary_git_directory)?;
    let validation = queue.publish(&binding);
    std::fs::rename(&temporary_git_directory, &git_directory)?;
    assert!(validation.is_err());
    assert_eq!(
        queue.next(&binding).await?,
        RemoteInvalidation::Changed { sequence: 1, ref_changes: None }
    );
    queue.publish(&binding)?;
    assert_eq!(
        queue.next(&binding).await?,
        RemoteInvalidation::Changed { sequence: 2, ref_changes: None }
    );
    Ok(())
}

#[tokio::test]
async fn closing_wakes_a_waiting_receiver_and_rejects_future_events() -> TestResult {
    let (_root, _scope, queue, _) = fixture()?;
    let queue = Arc::new(queue);
    let waiting = Arc::clone(&queue);
    let task = tokio::spawn(async move { waiting.next(waiting.binding()).await });
    tokio::task::yield_now().await;
    queue.close(queue.binding())?;
    assert!(tokio::time::timeout(Duration::from_secs(1), task).await??.is_err());
    assert!(queue.publish(queue.binding()).is_err());
    Ok(())
}

#[tokio::test]
async fn coalesced_queue_delivers_latest_sequence_once_per_backlog() -> TestResult {
    let (_root, _scope, queue, _) = fixture()?;
    let binding = queue.binding().clone();
    let published = 4;
    for _ in 0..published {
        queue.publish(&binding)?;
    }
    assert_eq!(
        queue.next_coalesced(&binding).await?,
        RemoteInvalidation::Changed { sequence: published, ref_changes: None }
    );
    assert!(tokio::time::timeout(Duration::from_millis(20), queue.next(&binding)).await.is_err());
    Ok(())
}

#[tokio::test]
async fn coalesced_stream_gap_before_first_event_requires_resync() -> TestResult {
    let (_root, _scope, queue, _) = fixture()?;
    let binding = queue.binding().clone();
    queue.publish(&binding)?;
    queue.publish(&binding)?;
    assert_eq!(
        queue.next_coalesced_after(&binding, BEFORE_FIRST_INVALIDATION_SEQUENCE).await?,
        RemoteInvalidation::ResyncRequired { sequence: COALESCED_INVALIDATION_SEQUENCE }
    );

    let (_root, _scope, queue, _) = fixture()?;
    let binding = queue.binding().clone();
    queue.publish(&binding)?;
    assert_eq!(
        queue.next_coalesced_after(&binding, BEFORE_FIRST_INVALIDATION_SEQUENCE).await?,
        RemoteInvalidation::Changed { sequence: FIRST_INVALIDATION_SEQUENCE, ref_changes: None }
    );
    Ok(())
}

#[tokio::test]
async fn coalesced_queue_combines_ref_changes_and_preserves_full_scan_hint() -> TestResult {
    let (_root, _scope, queue, _) = fixture()?;
    let binding = queue.binding().clone();
    queue.publish_changes(&binding, Some(vec!["refs/heads/one".to_owned()]))?;
    queue.publish_changes(&binding, Some(vec!["refs/heads/two".to_owned()]))?;
    assert_eq!(
        queue.next_coalesced(&binding).await?,
        RemoteInvalidation::Changed {
            sequence: 2,
            ref_changes: Some(vec!["refs/heads/one".to_owned(), "refs/heads/two".to_owned()]),
        }
    );
    queue.publish_changes(&binding, Some(vec!["refs/heads/three".to_owned()]))?;
    queue.publish(&binding)?;
    assert_eq!(
        queue.next_coalesced(&binding).await?,
        RemoteInvalidation::Changed { sequence: 4, ref_changes: None }
    );
    Ok(())
}
