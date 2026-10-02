use ngg::error::{IpcError, IpcErrorCode};
use shared_errors::Error;

fn settlement() -> Error {
    Error::LeaseSettlement {
        operation: "repository_mutation",
        primary: Box::new(Error::Git {
            operation: "primary_operation",
            detail: "/private/secret/provider payload".to_owned(),
        }),
        cleanup: Box::new(Error::Git {
            operation: "cleanup_operation",
            detail: "/private/cleanup payload".to_owned(),
        }),
    }
}

#[test]
fn settlement_has_a_dedicated_sanitized_ipc_mapping() {
    let error = IpcError::from(settlement());
    assert_eq!(error.code, IpcErrorCode::LeaseSettlement);
    assert_eq!(error.message, "repository lease settlement failed");
    assert!(error.refusal.is_none());
    assert!(!error.message.contains("secret"));
    assert!(!error.message.contains("cleanup"));
}

#[test]
fn ordinary_primary_and_cleanup_errors_keep_their_existing_codes() {
    let primary = IpcError::from(Error::Git {
        operation: "primary_operation",
        detail: "primary detail".to_owned(),
    });
    let cleanup = IpcError::from(Error::Git {
        operation: "cleanup_operation",
        detail: "cleanup detail".to_owned(),
    });
    assert_eq!(primary.code, IpcErrorCode::Git);
    assert_eq!(cleanup.code, IpcErrorCode::Git);
}
