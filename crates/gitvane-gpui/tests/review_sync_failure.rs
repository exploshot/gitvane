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
fn non_network_failure_with_cached_snapshot_is_reported() {
    let error = Error::Validation { reason: "bad".to_owned() };
    assert!(files_failure_reportable(&error, CACHED_FILES));
}

#[test]
fn provider_sync_notices_keep_limit_resets_and_never_promote_provider_text() {
    use gitvane_core::pr_fact_refresh::PrFactRefreshOutcome;
    use gitvane_gpui::{
        copy,
        model::{provider_failure_detail, sync_failure_detail, sync_failure_reason},
    };
    use shared_errors::{ERROR_CODES, ErrorClass, RateLimitKind, error_class_for_code};

    let provider_text = "untrusted provider text\nsecret";
    let reset_at = 1_800_000_000;
    let population = ERROR_CODES.iter().filter_map(|code| error_class_for_code(code)).count();
    assert!(population >= ErrorClass::ALL.len());
    for code in ERROR_CODES {
        assert!(sync_failure_reason(code).is_some(), "{code}");
    }
    let unknown = Error::RemoteCall {
        code: "future_provider_error",
        class: ErrorClass::Internal,
        message: provider_text.to_owned(),
    };
    assert_eq!(provider_failure_detail(&unknown), copy::PR_SYNC_REASON_UNEXPECTED);
    for kind in [RateLimitKind::Primary, RateLimitKind::Secondary] {
        let error = Error::RateLimited {
            provider: provider_text.to_owned(),
            kind,
            detail: provider_text.to_owned(),
            reset_at: Some(reset_at),
        };
        let expected = match kind {
            RateLimitKind::Primary => copy::PR_SYNC_REASON_RATE_LIMITED,
            RateLimitKind::Secondary => copy::PR_SYNC_REASON_SECONDARY_RATE_LIMITED,
            RateLimitKind::BackgroundReserve => unreachable!(),
        };
        let detail = provider_failure_detail(&error);
        assert!(detail.starts_with(expected));
        assert!(!detail.contains(provider_text));
        assert!(detail.contains("2027"));
        let PrFactRefreshOutcome::SyncFailed { error_code, reset_at: emitted_reset, .. } =
            PrFactRefreshOutcome::from_error(&error)
        else {
            panic!("sync failure");
        };
        assert_eq!(emitted_reset, Some(reset_at));
        let event_detail =
            sync_failure_detail(None, "account", None, error_code.as_deref(), emitted_reset);
        assert!(event_detail.ends_with(&detail));
        let without_reset = Error::RateLimited {
            provider: "github".to_owned(),
            kind,
            detail: provider_text.to_owned(),
            reset_at: None,
        };
        assert_eq!(provider_failure_detail(&without_reset), expected);
    }
}
