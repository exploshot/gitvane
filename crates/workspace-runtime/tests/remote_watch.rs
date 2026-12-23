use shared_types::remote_protocol::{RemoteGrantId, RemoteIncarnationId, RemoteSessionId};
use std::sync::Arc;
use workspace_runtime::remote_watch::{RemoteInvalidation, RemoteWatchOwner, RemoteWatchQueue};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryScope, repository_identity_from_directory,
};

type TestResult = Result<(), Box<dyn std::error::Error>>;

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
async fn merged_changes_keep_the_watch_and_its_delivered_order() -> TestResult {
    let (_root, _scope, queue, _) = fixture()?;
    let binding = queue.binding().clone();
    let refs = |name: &str| Some(vec![name.to_owned()]);
    queue.publish_changes(&binding, refs("refs/heads/one"))?;
    queue.publish_changes(&binding, refs("refs/heads/one"))?;
    assert_eq!(
        queue.next_coalesced_after(&binding, 0).await?,
        RemoteInvalidation::Changed { sequence: 1, ref_changes: refs("refs/heads/one") }
    );
    for _ in 0..12 {
        queue.publish_changes(&binding, refs("refs/heads/two"))?;
    }
    assert_eq!(
        queue.next_coalesced_after(&binding, 1).await?,
        RemoteInvalidation::Changed { sequence: 2, ref_changes: None }
    );
    queue.require_resync(&binding)?;
    assert_eq!(
        queue.next_coalesced_after(&binding, 2).await?,
        RemoteInvalidation::ResyncRequired { sequence: 15 }
    );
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
