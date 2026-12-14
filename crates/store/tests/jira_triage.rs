#![cfg(unix)]

use std::path::Path;
use std::sync::Arc;

use shared_types::{
    TrackerConnection, TrackerIssuePreview, TrackerProject, TrackerSource, TrackerStateCategory,
};
use store::jira_triage::{IssueWindow, Snapshot, load, mark, sync_window};
use store::{
    begin_tracker_credential_update, open_app_sql_store, put_tracker_connection,
    remove_tracker_connection, tracker_preview_version,
};

const ISSUE_CACHE_FILE: &str = "issue-cache.redb";

fn open_with_cache(directory: &Path) -> store::SqlStore {
    let db = open_app_sql_store(directory).unwrap();
    let cache = store::open_or_create(&directory.join(ISSUE_CACHE_FILE)).unwrap();
    db.attach_issue_cache(Arc::new(cache)).unwrap();
    db
}

async fn sync(
    db: Arc<store::SqlStore>,
    connection: TrackerConnection,
    jql: String,
    issues: Vec<TrackerIssuePreview>,
    version: store::TrackerPreviewVersion,
) -> shared_errors::Result<Snapshot> {
    sync_window(db, connection, jql, issues, version, IssueWindow::default()).await
}

fn connection() -> TrackerConnection {
    TrackerConnection {
        connection_id: "work".into(),
        base_url: "https://fixture.atlassian.net/".into(),
        label: "Work".into(),
        source: TrackerSource::Jira,
    }
}

fn issue() -> TrackerIssuePreview {
    TrackerIssuePreview {
        connection_id: connection().connection_id,
        issue_id: "APP-1".into(),
        summary: "Offline".into(),
        project: TrackerProject { key: "APP".into(), name: "App".into(), icon: None },
        issue_type: None,
        state: None,
        state_category: TrackerStateCategory::Open,
        priority: None,
        assignees: vec![],
        labels: vec![],
        due_date_millis: None,
        resolved_at_millis: None,
        description_excerpt: Some("Cached body".into()),
        reporter: None,
        created_at_millis: None,
        updated_at_millis: Some(1),
        linked_issues: vec![],
        subtask_progress: None,
        estimate_minutes: None,
        spent_minutes: None,
        comment_count: None,
        latest_comment: None,
        details: None,
    }
}

#[tokio::test]
async fn jira_views_reopen_with_review_progress_and_reject_stale_sync() {
    let root = tempfile::tempdir().unwrap();
    let db = Arc::new(open_with_cache(root.path()));
    put_tracker_connection(&db, &connection()).unwrap();
    let version = tracker_preview_version(&db, "work").unwrap().unwrap();
    let query = "project = APP";
    let key = issue().issue_id;
    for jql in [query, "filter = 42"] {
        sync(db.clone(), connection(), jql.into(), vec![issue()], version).await.unwrap();
    }
    mark(db.clone(), connection(), query.into(), key.clone(), Some(1), Some(key.clone()))
        .await
        .unwrap();
    db.close().await.unwrap();
    drop(db);

    let db = Arc::new(open_with_cache(root.path()));
    let saved = load(db.clone(), connection()).await.unwrap();
    assert_eq!(saved.len(), 2);
    assert_eq!(saved[0].jql, query);
    assert_eq!(saved[0].selected.as_ref(), Some(&key));
    assert_eq!(saved[0].issues, vec![issue()]);
    assert_eq!(saved[0].reviewed[&key], 1);
    assert_eq!(saved[1].reviewed.len() + 1, saved[0].reviewed.len());
    let current = tracker_preview_version(&db, "work").unwrap().unwrap();
    let refreshed =
        sync(db.clone(), connection(), query.into(), vec![issue()], current).await.unwrap();
    assert_eq!(refreshed.reviewed, saved[0].reviewed);
    drop(begin_tracker_credential_update(&db, "work").unwrap());
    assert!(sync(db.clone(), connection(), query.into(), vec![issue()], current).await.is_err());
    assert!(load(db.clone(), connection()).await.unwrap().is_empty());

    let new_version = tracker_preview_version(&db, "work").unwrap().unwrap();
    sync(db.clone(), connection(), query.into(), vec![issue()], new_version).await.unwrap();
    remove_tracker_connection(&db, "work").unwrap();
    put_tracker_connection(&db, &connection()).unwrap();
    assert!(load(db, connection()).await.unwrap().is_empty());
}

#[tokio::test]
async fn jira_queue_fences_concurrent_saves_restarts_and_account_replacement() {
    use shared_types::jira_outbox::{JiraEdit, JiraEntry, JiraField};
    use shared_types::outbox::OutboxState;
    use store::jira_triage::{queue, save_queue};

    let root = tempfile::tempdir().unwrap();
    let db = Arc::new(open_app_sql_store(root.path()).unwrap());
    put_tracker_connection(&db, &connection()).unwrap();
    let mut pending = queue(db.clone(), connection()).await.unwrap();
    pending.automatic = true;
    pending.entries.push(JiraEntry {
        id: 1,
        edit: JiraEdit {
            key: issue().issue_id,
            field: JiraField::Priority,
            base: "Normal".into(),
            value: "High".into(),
            created_at: 1,
        },
        state: OutboxState::Queued,
        remote: None,
        error: None,
    });
    let (a, b) = tokio::join!(
        save_queue(db.clone(), connection(), pending.clone()),
        save_queue(db.clone(), connection(), pending.clone()),
    );
    let (saved, conflict) = if a.is_ok() { (a, b) } else { (b, a) };
    assert!(matches!(conflict, Err(shared_errors::Error::StoreWriteConflict { .. })));
    pending.revision += 1;
    assert_eq!(saved.unwrap(), pending);
    db.close().await.unwrap();
    drop(db);

    let db = Arc::new(open_app_sql_store(root.path()).unwrap());
    let mut restored = queue(db.clone(), connection()).await.unwrap();
    assert_eq!(restored, pending);
    restored.entries.clear();
    let empty = save_queue(db.clone(), connection(), restored).await.unwrap();
    assert_eq!(empty.revision, pending.revision + 1);
    assert_eq!(queue(db.clone(), connection()).await.unwrap(), empty);
    pending.revision = empty.revision;
    let mut previous = save_queue(db.clone(), connection(), pending).await.unwrap();
    assert!(matches!(
        begin_tracker_credential_update(&db, "work"),
        Err(shared_errors::Error::JiraQueuePending)
    ));
    assert!(matches!(
        remove_tracker_connection(&db, "work"),
        Err(shared_errors::Error::JiraQueuePending)
    ));
    assert_eq!(queue(db.clone(), connection()).await.unwrap(), previous);
    drop(store::renew_jira_credentials(&db, "work").unwrap());
    assert_eq!(queue(db.clone(), connection()).await.unwrap(), previous);
    previous.entries.clear();
    let previous = save_queue(db.clone(), connection(), previous).await.unwrap();
    drop(begin_tracker_credential_update(&db, "work").unwrap());
    let fresh = queue(db.clone(), connection()).await.unwrap();
    assert!(fresh.entries.is_empty());
    assert!(!fresh.automatic);
    assert!(save_queue(db, connection(), previous).await.is_err());
}

#[tokio::test]
async fn jira_windows_survive_restart_independently_of_legacy_filters() {
    use store::jira_triage::MAX_ISSUE_LIMIT;
    let root = tempfile::tempdir().unwrap();
    let db = Arc::new(open_with_cache(root.path()));
    put_tracker_connection(&db, &connection()).unwrap();
    let version = tracker_preview_version(&db, "work").unwrap().unwrap();
    let window = IssueWindow { limit: 1, has_more: true };
    sync(db.clone(), connection(), "filter = 1".into(), vec![issue()], version).await.unwrap();
    sync_window(db.clone(), connection(), "filter = 2".into(), vec![issue()], version, window)
        .await
        .unwrap();
    for limit in [0, MAX_ISSUE_LIMIT + 1] {
        assert!(
            sync_window(
                db.clone(),
                connection(),
                "filter = 2".into(),
                vec![issue()],
                version,
                IssueWindow { limit, ..window }
            )
            .await
            .is_err()
        );
    }
    db.close().await.unwrap();
    drop(db);
    let db = Arc::new(open_with_cache(root.path()));
    let saved = load(db, connection()).await.unwrap();
    assert_eq!(saved[0].window, window);
    assert_eq!(saved[0].window.next_limit(), Some(2));
    assert_eq!(saved[1].window, IssueWindow::default());
    assert_eq!(saved[1].window.next_limit(), None);
    assert_eq!(IssueWindow { limit: MAX_ISSUE_LIMIT, ..window }.next_limit(), None);
}

#[tokio::test]
async fn jira_view_with_a_missing_cache_loads_as_needs_resync_and_resync_replaces_it() {
    let root = tempfile::tempdir().unwrap();
    let db = Arc::new(open_with_cache(root.path()));
    put_tracker_connection(&db, &connection()).unwrap();
    let version = tracker_preview_version(&db, "work").unwrap().unwrap();
    let window = IssueWindow { limit: 7, has_more: true };
    sync_window(db.clone(), connection(), "filter = 1".into(), vec![issue()], version, window)
        .await
        .unwrap();
    db.close().await.unwrap();
    drop(db);
    let db = Arc::new(store::open_app_sql_store(root.path()).unwrap());
    let replacement = store::open_or_create(&root.path().join("replacement-cache.redb")).unwrap();
    db.attach_issue_cache(Arc::new(replacement)).unwrap();
    let stale = load(db.clone(), connection()).await.unwrap();
    assert_eq!(stale.len(), 1);
    assert_eq!(stale[0].freshness, store::jira_triage::Freshness::NeedsResync);
    assert!(stale[0].issues.is_empty());
    assert_eq!(stale[0].window, window);
    sync_window(db.clone(), connection(), "filter = 1".into(), vec![issue()], version, window)
        .await
        .unwrap();
    let fresh = load(db, connection()).await.unwrap();
    assert_eq!(fresh[0].freshness, store::jira_triage::Freshness::Fresh);
    assert_eq!(fresh[0].issues, vec![issue()]);
    assert_eq!(fresh[0].window, window);
}

#[tokio::test]
async fn an_expanded_jira_window_survives_a_missing_manifest() {
    const EXPANDED_LIMIT: usize = 5000;
    let root = tempfile::tempdir().unwrap();
    let db = Arc::new(open_with_cache(root.path()));
    put_tracker_connection(&db, &connection()).unwrap();
    let version = tracker_preview_version(&db, "work").unwrap().unwrap();
    let window = IssueWindow { limit: EXPANDED_LIMIT, has_more: true };
    sync_window(db.clone(), connection(), "filter = 1".into(), vec![issue()], version, window)
        .await
        .unwrap();
    db.close().await.unwrap();
    drop(db);
    let db = Arc::new(store::open_app_sql_store(root.path()).unwrap());
    let replacement = store::open_or_create(&root.path().join("replacement-cache.redb")).unwrap();
    db.attach_issue_cache(Arc::new(replacement)).unwrap();
    let loaded = load(db, connection()).await.unwrap();
    assert_eq!(loaded[0].window, window);
}

#[tokio::test]
async fn removal_update_refuses_a_pending_queue_before_touching_the_fence_or_connection() {
    use shared_types::jira_outbox::{JiraEdit, JiraEntry, JiraField};
    use shared_types::outbox::OutboxState;
    use store::jira_triage::{queue, save_queue};

    let root = tempfile::tempdir().unwrap();
    let db = Arc::new(open_app_sql_store(root.path()).unwrap());
    put_tracker_connection(&db, &connection()).unwrap();
    let mut pending = queue(db.clone(), connection()).await.unwrap();
    pending.entries.push(JiraEntry {
        id: 1,
        edit: JiraEdit {
            key: issue().issue_id,
            field: JiraField::Priority,
            base: "Normal".into(),
            value: "High".into(),
            created_at: 1,
        },
        state: OutboxState::Queued,
        remote: None,
        error: None,
    });
    save_queue(db.clone(), connection(), pending).await.unwrap();
    let fence = tracker_preview_version(&db, "work").unwrap();
    assert!(matches!(
        store::begin_tracker_removal_update(&db, "work"),
        Err(shared_errors::Error::JiraQueuePending)
    ));
    assert_eq!(tracker_preview_version(&db, "work").unwrap(), fence);
    assert_eq!(store::get_tracker_connection(&db, "work").unwrap(), Some(connection()));
}

#[tokio::test]
async fn a_manifest_longer_than_the_progress_window_loads_as_needs_resync() {
    let root = tempfile::tempdir().unwrap();
    let db = Arc::new(open_with_cache(root.path()));
    put_tracker_connection(&db, &connection()).unwrap();
    let version = tracker_preview_version(&db, "work").unwrap().unwrap();
    let second = TrackerIssuePreview { issue_id: "APP-2".into(), ..issue() };
    let wide = IssueWindow { limit: 2, has_more: false };
    sync_window(
        db.clone(),
        connection(),
        "filter = 1".into(),
        vec![issue(), second],
        version,
        wide,
    )
    .await
    .unwrap();
    db.close().await.unwrap();
    drop(db);
    let cache = root.path().join(ISSUE_CACHE_FILE);
    let wide_cache = root.path().join("wide-cache.redb");
    std::fs::copy(&cache, &wide_cache).unwrap();
    let db = Arc::new(open_with_cache(root.path()));
    let narrow = IssueWindow { limit: 1, has_more: false };
    sync_window(db.clone(), connection(), "filter = 1".into(), vec![issue()], version, narrow)
        .await
        .unwrap();
    db.close().await.unwrap();
    drop(db);
    std::fs::copy(&wide_cache, &cache).unwrap();
    let db = Arc::new(open_with_cache(root.path()));
    let loaded = load(db, connection()).await.unwrap();
    assert_eq!(loaded[0].freshness, store::jira_triage::Freshness::NeedsResync);
    assert_eq!(loaded[0].window, narrow);
}
