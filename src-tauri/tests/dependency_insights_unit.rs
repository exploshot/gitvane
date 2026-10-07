use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use ngg::dependency_insights_commands::implementation::{
    AdvisorySchedulerStatus, CorpusEventSink, MAX_ONLINE_SCAN_ROWS, emit_scheduled_sync_result,
    visible_online_rows, with_configured_corpus_budget,
};
use shared_types::{
    DEFAULT_ADVISORY_CORPUS_BUDGET_BYTES, DependencyInsightSelector, DependencyInsightSettings,
    Ecosystem, SyncAdvisoryCorpusRequest,
};

#[test]
fn advisory_sync_uses_the_saved_corpus_budget() {
    let request = SyncAdvisoryCorpusRequest {
        ecosystems: vec![Ecosystem::Npm],
        budget_bytes: DEFAULT_ADVISORY_CORPUS_BUDGET_BYTES * 2,
        force: false,
    };
    let configured = DependencyInsightSettings {
        corpus_budget_bytes: DEFAULT_ADVISORY_CORPUS_BUDGET_BYTES,
        ..DependencyInsightSettings::default()
    };

    let synchronized = with_configured_corpus_budget(request, &configured);

    assert_eq!(synchronized.budget_bytes, configured.corpus_budget_bytes);
}

#[test]
fn scheduled_sync_failure_emits_one_error_event() {
    let directory = tempfile::tempdir().expect("scheduler directory");
    let sql = Arc::new(store::open_app_sql_store(directory.path()).expect("shared store"));
    let emissions = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&emissions);
    let events: CorpusEventSink = Arc::new(move |snapshot| {
        assert!(snapshot.outcome.is_none());
        assert!(snapshot.error.is_some());
        observed.fetch_add(1, Ordering::SeqCst);
    });
    let status = AdvisorySchedulerStatus::default();

    emit_scheduled_sync_result(
        Err(ngg::error::IpcError::not_found("failed sync")),
        &status,
        &events,
        &sql,
    );

    assert_eq!(emissions.load(Ordering::SeqCst), 1);
    assert_eq!(status.latest().expect("scheduler status").expect("snapshot").generation, 1);
    let persisted = store::get_scheduled_advisory_corpus_snapshot(&sql)
        .expect("read shared scheduler status")
        .expect("persisted scheduler status");
    assert_eq!(persisted["generation"], 1);
    assert!(persisted["error"].is_object());
}

#[test]
fn scheduled_snapshot_hydrates_gui_status_after_restart() {
    let directory = tempfile::tempdir().expect("scheduler directory");
    let sql = store::open_app_sql_store(directory.path()).expect("shared store");
    let first = AdvisorySchedulerStatus::default();
    let events: CorpusEventSink = Arc::new(|_| {});
    emit_scheduled_sync_result(
        Err(ngg::error::IpcError::not_found("previous failure")),
        &first,
        &events,
        &sql,
    );
    drop(first);
    drop(sql);

    let reopened = store::open_peer_sql_store(directory.path()).expect("reopen shared store");
    let restored = AdvisorySchedulerStatus::from_store(&reopened).expect("hydrate GUI status");
    let latest = restored.latest().expect("read GUI status").expect("persisted GUI status");
    assert_eq!(latest.generation, 1);
    assert_eq!(latest.error.expect("persisted failure").message, "previous failure");
}

#[test]
fn online_scan_selects_only_visible_dependencies_and_refuses_ambiguous_input() {
    let rows = dependency_insights::cargo::analyze_cargo(
        dependency_insights::cargo::CargoAnalysisInput {
            manifest_path: "Cargo.toml",
            manifest_text: "[package]\nname = 'sample'\nversion = '1.0.0'\n[dependencies]\nvisible = '1'\nhidden = '1'\n",
            workspace_root: "",
            workspace_manifest: None,
            lockfile: None,
        },
    )
    .expect("manifest");
    assert_eq!(rows.len(), 2);
    let visible = rows.iter().find(|row| row.identity.name == "visible").expect("visible row");
    let selector = DependencyInsightSelector { identity: visible.identity.clone(), version: None };
    let selected = visible_online_rows(&rows, std::slice::from_ref(&selector)).expect("selection");
    assert_eq!(selected.len(), 1);
    assert_eq!(rows[selected[0]].identity.name, "visible");
    assert!(visible_online_rows(&rows, &[selector.clone(), selector.clone()]).is_err());
    let oversized = vec![selector.clone(); MAX_ONLINE_SCAN_ROWS + 1];
    assert!(visible_online_rows(&rows, &oversized).is_err());
    let mut absent = selector;
    absent.identity.name = "outside-diff".to_owned();
    assert!(visible_online_rows(&rows, &[absent]).is_err());
}
