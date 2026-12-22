use std::collections::BTreeSet;

use shared_errors::{Error, ReviewRepositoryBudget as Budget, ReviewRepositoryRejection as Reason};

const MIN_DISTINCT_REFUSALS: usize = 24;

#[test]
fn repository_refusals_never_include_external_details() {
    let cases = [
        (Reason::InvalidHost, "repository host is invalid"),
        (Reason::InvalidRemoteId, "repository remote identity is invalid"),
        (Reason::InvalidLocator, "repository locator is invalid"),
        (
            Reason::OriginMismatch,
            "repository origin does not match the connected account: connect the account for the origin host, or point origin at that account's repository",
        ),
        (Reason::UnsafeTransport, "repository transport is not permitted"),
        (Reason::UnsafeDirectory, "repository directory is unsafe"),
        (Reason::IdentityMismatch, "repository identity does not match"),
        (Reason::CredentialUnavailable, "repository credential is unavailable"),
        (Reason::Offline, "repository preparation is offline"),
        (Reason::FetchRefused, "repository fetch was refused"),
        (Reason::MissingCommit, "a required repository commit is unavailable"),
        (Reason::DeadlineExceeded, "repository preparation exceeded its deadline"),
        (Reason::Interrupted, "repository preparation was interrupted"),
        (Reason::CorruptRepository, "repository data is corrupt"),
        (Reason::PreparationPanicked, "repository preparation failed internally"),
        (Reason::StorageUnavailable, "repository storage is unavailable"),
        (Reason::PinnedQuotaExceeded, "pinned review snapshots exceed the offline storage quota"),
        (
            Reason::OverBudget { resource: Budget::TransferBytes },
            "repository preparation exceeded its transfer bytes budget",
        ),
        (
            Reason::OverBudget { resource: Budget::DiskBytes },
            "repository preparation exceeded its disk bytes budget",
        ),
        (
            Reason::OverBudget { resource: Budget::ObjectCount },
            "repository preparation exceeded its object count budget",
        ),
        (
            Reason::OverBudget { resource: Budget::ObjectBytes },
            "repository preparation exceeded its object bytes budget",
        ),
        (
            Reason::OverBudget { resource: Budget::TreeEntries },
            "repository preparation exceeded its tree entries budget",
        ),
        (
            Reason::OverBudget { resource: Budget::TreeDepth },
            "repository preparation exceeded its tree depth budget",
        ),
        (
            Reason::OverBudget { resource: Budget::RepositoryCount },
            "repository preparation exceeded its repository count budget",
        ),
        (
            Reason::OverBudget { resource: Budget::ConcurrentPreparations },
            "repository preparation exceeded its concurrent preparations budget",
        ),
        (
            Reason::OverBudget { resource: Budget::ProtocolBytes },
            "repository preparation exceeded its protocol bytes budget",
        ),
    ];
    let mut rendered = BTreeSet::new();
    for (reason, expected) in cases {
        let error = Error::ReviewRepository { reason };
        let message = error.to_string();
        assert_eq!(reason.to_string(), expected);
        assert_eq!(message, format!("review repository rejected: {expected}"));
        assert!(std::error::Error::source(&error).is_none());
        assert!(rendered.insert(message));
    }
    assert!(rendered.len() >= MIN_DISTINCT_REFUSALS);
}
