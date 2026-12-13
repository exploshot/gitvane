#![cfg(unix)]

use std::sync::Arc;

use gitvane_core::issue_intake::{IssueIntake, TriageAction};
use shared_types::{TrackerConnection, TrackerSource};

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
        let db = Arc::new(store::open_app_sql_store(root.path()).unwrap());
        store::put_tracker_connection(&db, &jira).unwrap();
        store::put_tracker_connection(&db, &other).unwrap();
        let version = store::tracker_preview_version(&db, &jira.connection_id).unwrap().unwrap();
        store::jira_triage::sync(
            db.clone(),
            jira.clone(),
            jql.into(),
            vec![issue.clone()],
            version,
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
    let db = Arc::new(store::open_app_sql_store(root.path()).unwrap());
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
