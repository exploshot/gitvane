use super::*;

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
