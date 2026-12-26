use std::collections::HashSet;

use shared_errors::{AgentRunError, ERROR_CODES, Error, ErrorClass, LfsDownloadRefusal};

const HELPER_MISSING: &str = "missing";

#[test]
fn repository_unavailability_uses_typed_error_codes() {
    let errors = [
        Error::RepositoryPathUnavailable { path: HELPER_MISSING.into() },
        Error::RepositoryNotFound { path: HELPER_MISSING.into() },
        Error::AgentRun { reason: AgentRunError::EnvironmentRepositoryUnavailable },
    ];
    assert_eq!(errors.len(), 3);
    for error in errors {
        assert!(shared_errors::is_repository_unavailable_code(error.code()));
    }
    assert!(!shared_errors::is_repository_unavailable_code(
        Error::Repo {
            operation: "repository",
            path: None,
            detail: "repository not found".to_owned(),
        }
        .code()
    ));
}

#[test]
fn error_codes_are_unique_and_cover_every_variant() {
    assert!(ERROR_CODES.len() >= ErrorClass::ALL.len());
    assert!(!ERROR_CODES.is_empty());
    let unique: HashSet<&str> = ERROR_CODES.iter().copied().collect();
    assert_eq!(unique.len(), ERROR_CODES.len());
}

#[test]
fn every_registered_error_code_has_a_class() {
    assert!(ERROR_CODES.len() >= ErrorClass::ALL.len());
    for code in ERROR_CODES {
        assert!(shared_errors::error_class_for_code(code).is_some(), "{code}");
    }
    assert_eq!(
        shared_errors::error_class_for_code("remote_connect_resource_bundle_failed_verification"),
        Some(ErrorClass::Refused)
    );
    assert_eq!(
        shared_errors::error_class_for_code("remote_connect_apparmor_profile_unavailable"),
        Some(ErrorClass::Refused)
    );
    assert_eq!(
        shared_errors::error_class_for_code("remote_connect_launcher_exited"),
        Some(ErrorClass::Transport)
    );
}

#[test]
fn remote_call_reports_the_validated_origin_code_and_class() {
    let error = Error::RemoteCall {
        code: "validation",
        class: ErrorClass::InvalidInput,
        message: "destination refused".into(),
    };
    assert_eq!(error.code(), "validation");
    assert_eq!(error.class(), ErrorClass::InvalidInput);
    assert_eq!(error.to_string(), "destination refused");
}

#[test]
fn typed_validation_reasons_preserve_local_detail_and_remote_redaction() {
    use shared_errors::MessageAudience;
    let cases = [
        (Error::ReviewHeadChanged { reason: "head\nmoved".into() }, "head\nmoved"),
        (Error::ProviderAccountNotConnected, "Provider account is not connected"),
        (Error::OAuthCallbackUnmatched, "provider OAuth callback did not match a pending sign-in"),
        (Error::ProviderPageRepeated, "pagination cursor repeated the provider page"),
        (Error::DiffRangeMalformed, "range must be formatted as OLD..NEW"),
        (Error::StackCandidateStale, "stack candidate changed; refresh discovery before adopting"),
    ];
    let population = cases.iter().filter(|(error, _)| ERROR_CODES.contains(&error.code())).count();
    assert!(population >= 6);
    for (error, reason) in cases {
        let old = Error::Validation { reason: reason.into() };
        assert_eq!(error.validation_reason(), Some(reason));
        assert_eq!(error.to_string(), old.to_string());
        assert_eq!(
            error.user_message(MessageAudience::Local),
            old.user_message(MessageAudience::Local)
        );
        if reason.contains('\n') {
            assert_eq!(
                error.user_message(MessageAudience::Remote),
                format!("validation rejected input, details withheld ({})", error.code())
            );
        } else {
            assert_eq!(
                error.user_message(MessageAudience::Remote),
                old.user_message(MessageAudience::Remote)
            );
        }
    }
}

#[test]
fn every_lfs_download_refusal_has_a_registered_code() {
    let reasons = [
        LfsDownloadRefusal::EndpointNotHttps,
        LfsDownloadRefusal::EndpointInvalid,
        LfsDownloadRefusal::RepositoryNamesOtherServer,
        LfsDownloadRefusal::SshNeedsAccount,
        LfsDownloadRefusal::NoRemote,
        LfsDownloadRefusal::NotAPointer,
        LfsDownloadRefusal::TooLarge,
        LfsDownloadRefusal::NotOnServer,
        LfsDownloadRefusal::SignInRefused,
        LfsDownloadRefusal::AccessRefused,
        LfsDownloadRefusal::RateLimited,
        LfsDownloadRefusal::AnswerInvalid,
        LfsDownloadRefusal::StorageAddressRefused,
        LfsDownloadRefusal::StorageNeedsConsent,
        LfsDownloadRefusal::RepositoryServerInside,
        LfsDownloadRefusal::StorageHeadersRefused,
        LfsDownloadRefusal::StorageRefused,
        LfsDownloadRefusal::ContentMismatch,
        LfsDownloadRefusal::TimedOut,
        LfsDownloadRefusal::Unreachable,
        LfsDownloadRefusal::AlreadyRunning,
        LfsDownloadRefusal::TooManyWaiting,
        LfsDownloadRefusal::StoreUnsafe,
        LfsDownloadRefusal::StoreFull,
        LfsDownloadRefusal::LeftListNotKept,
        LfsDownloadRefusal::RemoteNeedsConsent,
        LfsDownloadRefusal::RemoteInsideNeedsConsent,
        LfsDownloadRefusal::RemoteWorkspace,
        LfsDownloadRefusal::SettingsUnreadable,
        LfsDownloadRefusal::TransferUnsupported,
        LfsDownloadRefusal::AddressNotAllowed,
        LfsDownloadRefusal::SignInUnsupported,
    ];
    assert!(reasons.len() >= 23);
    let mut codes = HashSet::new();
    for reason in reasons {
        let expected = match reason {
            LfsDownloadRefusal::EndpointNotHttps => "lfs_download_endpoint_not_https",
            LfsDownloadRefusal::EndpointInvalid => "lfs_download_endpoint_invalid",
            LfsDownloadRefusal::RepositoryNamesOtherServer => {
                "lfs_download_repository_names_other_server"
            }
            LfsDownloadRefusal::SshNeedsAccount => "lfs_download_ssh_needs_account",
            LfsDownloadRefusal::NoRemote => "lfs_download_no_remote",
            LfsDownloadRefusal::NotAPointer => "lfs_download_not_a_pointer",
            LfsDownloadRefusal::TooLarge => "lfs_download_too_large",
            LfsDownloadRefusal::NotOnServer => "lfs_download_not_on_server",
            LfsDownloadRefusal::SignInRefused => "lfs_download_sign_in_refused",
            LfsDownloadRefusal::AccessRefused => "lfs_download_access_refused",
            LfsDownloadRefusal::RateLimited => "lfs_download_rate_limited",
            LfsDownloadRefusal::AnswerInvalid => "lfs_download_answer_invalid",
            LfsDownloadRefusal::StorageNeedsConsent => "lfs_download_storage_needs_consent",
            LfsDownloadRefusal::RepositoryServerInside => "lfs_download_repository_server_inside",
            LfsDownloadRefusal::StorageAddressRefused => "lfs_download_storage_address_refused",
            LfsDownloadRefusal::StorageHeadersRefused => "lfs_download_storage_headers_refused",
            LfsDownloadRefusal::StorageRefused => "lfs_download_storage_refused",
            LfsDownloadRefusal::ContentMismatch => "lfs_download_content_mismatch",
            LfsDownloadRefusal::TimedOut => "lfs_download_timed_out",
            LfsDownloadRefusal::Unreachable => "lfs_download_unreachable",
            LfsDownloadRefusal::AlreadyRunning => "lfs_download_already_running",
            LfsDownloadRefusal::TooManyWaiting => "lfs_download_too_many_waiting",
            LfsDownloadRefusal::StoreUnsafe => "lfs_download_store_unsafe",
            LfsDownloadRefusal::StoreFull => "lfs_download_store_full",
            LfsDownloadRefusal::LeftListNotKept => "lfs_download_left_list_not_kept",
            LfsDownloadRefusal::RemoteNeedsConsent => "lfs_download_remote_needs_consent",
            LfsDownloadRefusal::RemoteInsideNeedsConsent => {
                "lfs_download_remote_inside_needs_consent"
            }
            LfsDownloadRefusal::RemoteWorkspace => "lfs_download_remote_workspace",
            LfsDownloadRefusal::SettingsUnreadable => "lfs_download_settings_unreadable",
            LfsDownloadRefusal::TransferUnsupported => "lfs_download_transfer_unsupported",
            LfsDownloadRefusal::AddressNotAllowed => "lfs_download_address_not_allowed",
            LfsDownloadRefusal::SignInUnsupported => "lfs_download_sign_in_unsupported",
        };
        let error = Error::LfsDownload { host: Some("example.test".to_owned()), reason };
        assert_eq!(error.code(), expected);
        assert!(ERROR_CODES.contains(&expected));
        assert!(codes.insert(expected));
        assert!(error.to_string().contains("example.test"));
    }
    assert_eq!(codes.len(), reasons.len());
    let hostless = Error::LfsDownload { host: None, reason: LfsDownloadRefusal::NotOnServer };
    assert!(!hostless.to_string().contains('('));
}
