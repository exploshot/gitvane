use gitvane_core::dependency_local::diff_summary;
use shared_errors::Error;
use shared_types::{DependencyInsightSettings, DependencyUnavailable};
use std::path::Path;
use workspace_runtime::reads::{ReadOperation, ReadResult};

#[tokio::test]
async fn missing_head_revision_is_an_unavailable_summary_not_an_error() {
    const HEAD: &str = "0123456789abcdef0123456789abcdef01234567";
    let manifest = "Cargo.toml".to_owned();
    let read = |_operation: ReadOperation| async {
        Err::<ReadResult, _>(Error::RevisionNotFound { revision: HEAD.to_owned() })
    };
    let summary = diff_summary(
        &read,
        Path::new("."),
        HEAD,
        std::slice::from_ref(&manifest),
        Path::new("."),
        &DependencyInsightSettings::default(),
    )
    .await
    .expect("typed unavailable state");
    assert_eq!(summary.unavailable, Some(DependencyUnavailable::Revision));
    assert!(summary.insights.is_empty());
    assert_eq!(summary.files.len(), 1);
}
