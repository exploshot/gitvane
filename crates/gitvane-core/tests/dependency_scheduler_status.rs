use gitvane_core::dependency_corpus::{
    AdvisorySchedulerStatus, ScheduledCorpusError, SchedulerRestoreState,
    SchedulerUnavailableReason, read_scheduled_snapshot,
};
use serde_json::json;

type SchedulerError = ScheduledCorpusError<String>;

#[test]
fn scheduler_status_hydrates_a_persisted_snapshot_and_continues_its_generation() {
    let directory = tempfile::tempdir().expect("scheduler directory");
    let sql = store::open_app_sql_store(directory.path()).expect("shared store");
    let snapshot = json!({
        "generation": 7,
        "outcome": null,
        "error": {"code":"not_found","message":"previous failure","refusal":null}
    });
    store::put_scheduled_advisory_corpus_snapshot(&sql, &snapshot).expect("persist snapshot");

    let status = AdvisorySchedulerStatus::<SchedulerError>::from_store(&sql)
        .expect("hydrate scheduler status");
    let restored = status.latest().expect("latest").expect("persisted snapshot");
    assert_eq!(restored.generation, 7);
    assert_eq!(restored.error.expect("failure").message, "previous failure");

    let next = status
        .record(&Err(SchedulerError {
            code: "not_found".to_owned(),
            message: "next failure".to_owned(),
            refusal: None,
        }))
        .expect("next snapshot");
    assert_eq!(next.generation, 8);
    assert_eq!(next.error.expect("failure").message, "next failure");
}

#[test]
fn scheduler_status_rejects_a_malformed_persisted_snapshot() {
    let directory = tempfile::tempdir().expect("scheduler directory");
    let sql = store::open_app_sql_store(directory.path()).expect("shared store");
    let malformed = json!({"generation":0,"outcome":null,"error":{"code":"not_found","message":"invalid","refusal":null}});
    store::put_scheduled_advisory_corpus_snapshot(&sql, &malformed).expect("persist snapshot");
    assert!(read_scheduled_snapshot::<SchedulerError>(&sql).is_err());
}

#[test]
fn scheduler_restore_returns_typed_unavailable_for_missing_and_invalid_snapshots() {
    let directory = tempfile::tempdir().expect("scheduler directory");
    let sql = store::open_app_sql_store(directory.path()).expect("shared store");
    let missing = AdvisorySchedulerStatus::<SchedulerError>::restore_or_unavailable(&sql);
    assert!(matches!(
        missing.state,
        SchedulerRestoreState::Unavailable(SchedulerUnavailableReason::MissingSnapshot)
    ));
    assert!(missing.status.latest().expect("missing status").is_none());

    let malformed = json!({"generation":0,"outcome":null,"error":{"code":"not_found","message":"invalid","refusal":null}});
    store::put_scheduled_advisory_corpus_snapshot(&sql, &malformed).expect("persist snapshot");
    let invalid = AdvisorySchedulerStatus::<SchedulerError>::restore_or_unavailable(&sql);
    assert!(matches!(
        invalid.state,
        SchedulerRestoreState::Unavailable(SchedulerUnavailableReason::RestoreFailed(detail))
            if detail.contains("snapshot")
    ));
    assert!(invalid.status.latest().expect("invalid status").is_none());
}
