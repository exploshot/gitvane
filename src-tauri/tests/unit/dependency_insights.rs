use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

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
    let emissions = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&emissions);
    let events: CorpusEventSink = Arc::new(move |result| {
        assert!(result.is_err());
        observed.fetch_add(1, Ordering::SeqCst);
    });

    emit_scheduled_sync_result(Err(invalid("failed sync").into()), &events);

    assert_eq!(emissions.load(Ordering::SeqCst), 1);
}
