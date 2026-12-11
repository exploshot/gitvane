use gitvane_core::agent_tooling::redact_agent_tooling_error;
use shared_errors::{AgentToolingRejection, Error};
use std::path::PathBuf;

const SAFE_ERROR_KIND_COUNT: usize = 4;

#[test]
fn preserves_the_four_safe_error_kinds_and_messages() {
    let safe_errors = [
        Error::AgentTooling { reason: AgentToolingRejection::StaleGrant },
        Error::RepositoryNotInSession { path: None },
        Error::RepositoryPathUnavailable { path: PathBuf::from("/repo") },
        Error::RepositoryNotFound { path: PathBuf::from("/repo") },
    ];

    let mut admitted_error_count = 0;
    for error in safe_errors {
        let message = error.to_string();
        let redacted = redact_agent_tooling_error(error);
        assert_eq!(redacted.to_string(), message);
        let is_admitted = matches!(
            redacted,
            Error::AgentTooling { .. }
                | Error::RepositoryNotInSession { .. }
                | Error::RepositoryPathUnavailable { .. }
                | Error::RepositoryNotFound { .. }
        );
        assert!(is_admitted, "safe error kind was redacted");
        admitted_error_count += usize::from(is_admitted);
    }

    assert_eq!(admitted_error_count, SAFE_ERROR_KIND_COUNT);
}

#[test]
fn redacts_other_errors_to_denied() {
    let redacted = redact_agent_tooling_error(Error::Git {
        operation: "agent tool",
        detail: "internal failure".to_owned(),
    });

    assert!(matches!(&redacted, Error::AgentTooling { reason: AgentToolingRejection::Denied }));
    assert_eq!(redacted.to_string(), "agent tooling refused: agent tool call was denied");
}
