#![cfg(unix)]

use std::sync::Arc;

use gitvane_core::issue_intake::{IssueIntake, TriageAction};
use shared_types::{TrackerConnection, TrackerSource};

const ISSUE_CACHE_FILE: &str = "issue-cache.redb";

fn open_with_cache(directory: &std::path::Path) -> store::SqlStore {
    let db = store::open_app_sql_store(directory).unwrap();
    let cache = store::open_or_create(&directory.join(ISSUE_CACHE_FILE)).unwrap();
    db.attach_issue_cache(Arc::new(cache)).unwrap();
    db
}

#[tokio::test]
async fn triage_resumes_offline_only_at_the_configured_origin() {
    let root = tempfile::tempdir().unwrap();
    let jira = TrackerConnection {
        connection_id: "work".into(),
        label: "Work".into(),
        source: TrackerSource::Jira,
        base_url: "https://work.atlassian.net/".into(),
    };
    let other = TrackerConnection {
        connection_id: "other".into(),
        label: "Other".into(),
        source: TrackerSource::YouTrack,
        base_url: "https://tracker.example/".into(),
    };
    let key = "PROJ-123";
    let jql = "project = PROJ";
    let issue = providers::jira::parse_issue_preview(
        &jira,
        key,
        &serde_json::json!({
            "key": key,
            "fields": {
                "project": {"key": "PROJ", "name": "Project"},
                "summary": "Available offline",
                "updated": "2026-10-13T09:30:00.000+0200",
                "status": {"name": "Open", "statusCategory": {"key": "new"}}
            }
        }),
    )
    .unwrap();
    {
        let db = Arc::new(open_with_cache(root.path()));
        store::put_tracker_connection(&db, &jira).unwrap();
        store::put_tracker_connection(&db, &other).unwrap();
        let version = store::tracker_preview_version(&db, &jira.connection_id).unwrap().unwrap();
        store::jira_triage::sync_window(
            db.clone(),
            jira.clone(),
            jql.into(),
            vec![issue.clone()],
            version,
            store::jira_triage::IssueWindow::default(),
        )
        .await
        .unwrap();
        let intake = IssueIntake::new(db);
        intake
            .triage(
                jira.clone(),
                TriageAction::Mark {
                    jql: jql.into(),
                    key: key.into(),
                    observed_update: issue.updated_at_millis,
                    selected: Some(key.into()),
                },
            )
            .await
            .unwrap();
    }
    let db = Arc::new(open_with_cache(root.path()));
    let intake = IssueIntake::new(db);
    assert_eq!(intake.triage_connections().await.unwrap(), vec![jira.clone()]);
    let loaded = intake.triage(jira.clone(), TriageAction::Load).await.unwrap();
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].issues, vec![issue]);
    assert!(loaded[0].reviewed.contains_key(key));
    assert_eq!(loaded[0].selected.as_deref(), Some(key));
    let changed = TrackerConnection { base_url: "https://new.atlassian.net/".into(), ..jira };
    for rejected in [other, changed] {
        assert!(intake.triage(rejected, TriageAction::Load).await.is_err());
    }
}

#[tokio::test]
async fn jira_queue_retains_successive_edits_and_recovers_interrupted_comments_offline() {
    use shared_types::jira_outbox::{JiraEdit, JiraField, JiraQueueAction as Action};
    use shared_types::outbox::{OutboxConflictReason, OutboxState};

    let root = tempfile::tempdir().unwrap();
    let db = Arc::new(open_with_cache(root.path()));
    let jira = TrackerConnection {
        connection_id: "work".into(),
        label: "Work".into(),
        source: TrackerSource::Jira,
        base_url: "https://work.atlassian.net/".into(),
    };
    store::put_tracker_connection(&db, &jira).unwrap();
    let intake = IssueIntake::new(db.clone());
    let run = |action| async { intake.jira_queue(jira.clone(), action).await.map(|run| run.queue) };
    let edit = |field, value: &str| {
        Action::Enqueue(JiraEdit {
            key: "PROJ-123".into(),
            field,
            base: "Medium".into(),
            value: value.into(),
            created_at: 1,
        })
    };
    let first = run(edit(JiraField::Priority, "High")).await.unwrap();
    let second = run(edit(JiraField::Priority, "Low")).await.unwrap();
    assert_eq!(second.entries.len(), 2);
    assert_eq!(second.entries[1].edit.base, "High");
    let id = second.entries[1].id;
    let mut remaining = run(Action::Discard(first.entries[0].id)).await.unwrap();
    assert_eq!(remaining.entries[0].id, id);
    assert_eq!(remaining.entries[0].edit.base, "Medium");
    remaining.entries[0].state = OutboxState::Conflict(OutboxConflictReason::HeadMoved);
    remaining.entries[0].remote = Some("Highest".into());
    store::jira_triage::save_queue(db.clone(), jira.clone(), remaining).await.unwrap();
    assert!(run(Action::Retry(id)).await.is_err());
    let mine = run(Action::KeepMine(id)).await.unwrap();
    assert_eq!(mine.entries[0].state, OutboxState::Queued);
    assert_eq!(mine.entries[0].edit.base, "Highest");
    run(Action::Discard(id)).await.unwrap();
    for (field, value) in [(JiraField::Status, "31"), (JiraField::Assignee, "me")] {
        let pending = run(edit(field, value)).await.unwrap();
        assert!(run(edit(field, "other")).await.is_err());
        run(Action::Discard(pending.entries[0].id)).await.unwrap();
    }
    let mut comments = run(edit(JiraField::Comment, "Feedback")).await.unwrap();
    let comment_id = comments.entries[0].id;
    assert!(comment_id > id);
    comments.entries[0].state = OutboxState::Sending;
    store::jira_triage::save_queue(db, jira.clone(), comments).await.unwrap();
    let recovered = run(Action::Load).await.unwrap();
    assert_eq!(recovered.entries[0].state, OutboxState::Uncertain);
    assert!(run(Action::Publish(first.revision)).await.is_err());
    assert!(run(Action::Automatic(true, first.revision)).await.is_err());
    let automatic = run(Action::Automatic(true, recovered.revision)).await.unwrap();
    assert_eq!(run(Action::Check).await.unwrap(), automatic);
    assert_eq!(run(Action::Publish(automatic.revision)).await.unwrap(), automatic);
    assert!(run(Action::Retry(comment_id)).await.is_err());
    let retried = run(Action::ResendUnconfirmed(comment_id)).await.unwrap();
    assert_eq!(retried.entries[0].state, OutboxState::Queued);
    assert!(run(Action::Discard(comment_id)).await.unwrap().entries.is_empty());
}
