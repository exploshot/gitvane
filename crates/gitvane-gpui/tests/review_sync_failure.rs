use gitvane_gpui::model::files_failure_reportable;
use shared_errors::{Error, TransportCause};

const CACHED_FILES: usize = 3;

fn offline() -> Error {
    Error::Transport {
        host: "github.com".to_owned(),
        username: None,
        cause: TransportCause::Unreachable,
    }
}

#[test]
fn offline_open_with_cached_snapshot_raises_no_files_failure() {
    assert!(!files_failure_reportable(&offline(), CACHED_FILES));
}

#[test]
fn offline_open_without_cached_snapshot_reports_the_failure() {
    assert!(files_failure_reportable(&offline(), 0));
}

#[test]
fn non_network_failure_with_cached_snapshot_is_reported() {
    let error = Error::Validation { reason: "bad".to_owned() };
    assert!(files_failure_reportable(&error, CACHED_FILES));
}

#[test]
fn typed_sync_codes_keep_the_previous_visible_reasons() {
    use gitvane_gpui::model::sync_failure_detail;
    let codes = [
        ("provider_account_not_connected", "validation"),
        ("provider_page_repeated", "validation"),
        ("provider_reconnect_required", "provider"),
    ];
    let population = codes
        .iter()
        .filter(|(code, _)| shared_errors::canonical_error_code(code).is_some())
        .count();
    assert!(population >= 3);
    for (specific, previous) in codes {
        assert_eq!(
            sync_failure_detail(None, "account", None, Some(specific), None),
            sync_failure_detail(None, "account", None, Some(previous), None)
        );
    }
}
