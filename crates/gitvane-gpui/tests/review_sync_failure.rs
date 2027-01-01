use gitvane_gpui::copy;
use gitvane_gpui::messages::{command_failure, failure_detail, failure_note};
use gitvane_gpui::model::files_failure_reportable;
use shared_errors::{
    CommitCause, Error, PreviewSourceUnavailableReason, SSH_HOST_KEY_OPERATION, TransportCause,
};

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
    let now = reset_at - 1;
    let population = ERROR_CODES.iter().filter_map(|code| error_class_for_code(code)).count();
    assert!(population >= ErrorClass::ALL.len());
    for code in ERROR_CODES {
        assert!(!sync_failure_reason(code).is_empty(), "{code}");
    }
    let unknown = Error::RemoteCall {
        code: "future_provider_error",
        class: ErrorClass::Internal,
        message: provider_text.to_owned(),
    };
    assert_eq!(provider_failure_detail(&unknown, now), None);
    assert_eq!(gitvane_gpui::messages::failure_detail(&unknown), unknown.to_string());
    for kind in [RateLimitKind::Primary, RateLimitKind::Secondary] {
        let error = Error::RateLimited {
            provider: provider_text.to_owned(),
            kind,
            detail: provider_text.to_owned(),
            reset_at: Some(reset_at),
        };
        let expected = match kind {
            RateLimitKind::Primary => copy::PR_SYNC_REASON_RATE_LIMITED.as_str(),
            RateLimitKind::Secondary => copy::PR_SYNC_REASON_SECONDARY_RATE_LIMITED.as_str(),
            RateLimitKind::BackgroundReserve => unreachable!(),
        };
        let detail = provider_failure_detail(&error, now).expect("provider failure");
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
            sync_failure_detail(None, "account", None, error_code.as_deref(), emitted_reset, now);
        assert!(event_detail.ends_with(&detail));
        let without_reset = Error::RateLimited {
            provider: "github".to_owned(),
            kind,
            detail: provider_text.to_owned(),
            reset_at: None,
        };
        assert_eq!(provider_failure_detail(&without_reset, now).as_deref(), Some(expected));
    }
}

#[test]
fn retry_times_require_a_positive_future_reset() {
    use gitvane_core::dashboard_pull_requests::DashboardPullRequestNotice;
    use gitvane_gpui::{
        copy,
        model::{notice_text, provider_failure_detail, sync_failure_detail},
    };
    use shared_errors::RateLimitKind;

    let now = 1_800_000_000;
    for reset_at in [None, Some(-1), Some(0), Some(now - 1), Some(now), Some(now + 1)] {
        let notice = notice_text(DashboardPullRequestNotice::RateLimited { reset_at }, now);
        let future = reset_at.is_some_and(|reset| reset > now);
        if future {
            assert_ne!(notice, copy::PR_NOTICE_RATE_LIMITED_NO_RESET.as_str());
            assert!(notice.contains("2027"));
        } else {
            assert_eq!(notice, copy::PR_NOTICE_RATE_LIMITED_NO_RESET.as_str());
        }
        for kind in
            [RateLimitKind::Primary, RateLimitKind::Secondary, RateLimitKind::BackgroundReserve]
        {
            let error = Error::RateLimited {
                provider: "github".to_owned(),
                kind,
                detail: "untrusted provider text".to_owned(),
                reset_at,
            };
            let reason = match kind {
                RateLimitKind::Primary => copy::PR_SYNC_REASON_RATE_LIMITED.as_str(),
                RateLimitKind::Secondary => copy::PR_SYNC_REASON_SECONDARY_RATE_LIMITED.as_str(),
                RateLimitKind::BackgroundReserve => {
                    copy::PR_SYNC_REASON_BACKGROUND_RESERVE.as_str()
                }
            };
            let detail = provider_failure_detail(&error, now).expect("provider failure");
            let event_detail =
                sync_failure_detail(None, "account", None, Some(error.code()), reset_at, now);
            assert!(event_detail.ends_with(&detail));
            if future {
                assert!(detail.starts_with(reason));
                assert_ne!(detail, reason);
                assert!(detail.contains("2027"));
            } else {
                assert_eq!(detail, reason);
            }
        }
    }
}

#[test]
fn local_validation_keeps_its_own_failure_detail() {
    use gitvane_gpui::{messages::failure_detail, model::provider_failure_detail};

    let error = Error::Validation { reason: copy::PR_STATE_NOT_QUERYABLE.to_owned() };
    assert_eq!(provider_failure_detail(&error, 1_800_000_000), None);
    assert_eq!(failure_detail(&error), error.to_string());
    assert!(failure_detail(&error).contains(copy::PR_STATE_NOT_QUERYABLE.as_str()));
    let provider = Error::Provider {
        provider: "untrusted provider identity".to_owned(),
        detail: "untrusted provider detail".to_owned(),
    };
    assert_eq!(failure_detail(&provider), copy::PR_SYNC_REASON_TRANSPORT.as_str());
    let reconnect = Error::ProviderReconnectRequired { provider: "github".to_owned() };
    assert_eq!(failure_detail(&reconnect), reconnect.to_string());
}

#[test]
fn a_rejected_sign_in_and_a_missing_right_are_named() {
    use gitvane_core::pr_fact_refresh::PrFactRefreshOutcome;
    use gitvane_gpui::messages::failure_detail;

    for (status_code, reason) in [
        (401, copy::PR_SYNC_REASON_CREDENTIAL.as_str()),
        (403, copy::PR_SYNC_REASON_ACCESS_DENIED.as_str()),
        (500, copy::PR_SYNC_REASON_TRANSPORT.as_str()),
    ] {
        let error = shared_errors::Error::ProviderResponse {
            provider: "github".to_owned(),
            status_code,
            detail: "untrusted".to_owned(),
        };
        assert_eq!(failure_detail(&error), reason);
        let PrFactRefreshOutcome::SyncFailed { error_code, .. } =
            PrFactRefreshOutcome::from_error(&error)
        else {
            panic!("sync failure");
        };
        let code = error_code.expect("sync code");
        assert_eq!(gitvane_gpui::model::sync_failure_reason(&code), reason);
    }
}

#[test]
fn a_failed_command_shows_the_next_step_and_keeps_git_output_in_the_details() {
    let advised = Error::Git {
        operation: SSH_HOST_KEY_OPERATION,
        detail: "Connect once in a terminal.".to_owned(),
    };
    let failure = command_failure("Fetch failed", Some("origin"), &advised);
    assert_eq!(failure.summary.as_str(), "Fetch failed: the host key is not trusted");
    assert_eq!(failure.detail.as_str(), "origin: Connect once in a terminal.");
    assert!(failure.next_step);
    let raw = Error::Git { operation: "fetch", detail: "fatal: bad object".to_owned() };
    let failure = command_failure("Fetch failed", None, &raw);
    assert_eq!(failure.summary.as_str(), "Fetch failed");
    assert_eq!(failure.detail.as_str(), "fatal: bad object");
    assert!(!failure.next_step);
}

#[test]
fn an_unreadable_folder_is_named() {
    let error = Error::PreviewSourceUnavailable {
        path: "/srv/locked/.git".into(),
        reason: PreviewSourceUnavailableReason::PermissionDenied,
    };
    assert_eq!(failure_detail(&error), copy::folder_denied("/srv/locked"));
    assert!(!failure_detail(&error).contains(".git"));
}

#[test]
fn hook_output_shows_one_bounded_line_and_keeps_the_rest_in_the_details() {
    let detail = format!("first line\ncheck.sh {}\n\n---\n", "x".repeat(4000));
    let error = Error::Commit { detail, cause: CommitCause::Other };
    let note = failure_note(&error);
    assert!(note.starts_with(copy::COMMIT_STOPPED.as_str()));
    assert!(note.contains("check.sh") && !note.contains("first line"));
    assert!(note.len() < 300);
    assert!(failure_detail(&error).contains("first line"));
}

#[test]
fn a_reason_is_its_own_text_and_foreign_text_stays_in_the_details() {
    let reason = "remote request exceeds the limit".to_owned();
    assert_eq!(failure_note(&Error::Validation { reason: reason.clone() }), reason);
    let home = std::env::var("HOME").expect("home");
    let spaced = Error::Validation { reason: format!("path={home}/John Smith/x\ndenied") };
    assert!(!failure_note(&spaced).contains(&home));
    assert!(!failure_note(&spaced).contains('\n'));
    let foreign = Error::RemoteConnection { message: "server said no".to_owned() };
    assert_eq!(failure_note(&foreign), copy::REASON_IN_DETAILS.as_str());
}

#[test]
fn data_of_a_newer_version_is_named_instead_of_the_store_text() {
    let mismatch = Error::Migration { version_found: 32, version_expected: 31 };
    let error = Error::Store {
        operation: "lease",
        table: "lease_ledger".to_owned(),
        detail: mismatch.to_string(),
    };
    assert_eq!(failure_note(&error), copy::REASON_NEWER_VERSION.as_str());
}

#[test]
fn a_refused_guest_image_says_why_in_the_message_itself() {
    let denied = Error::GuestImageAccessDenied { accounts: "octocat".to_owned() };
    assert_eq!(failure_note(&denied), copy::GUEST_IMAGE_REFUSED.as_str());
}
