use shared_errors::Error;

fn settlement() -> Error {
    Error::LeaseSettlement {
        operation: "repository_mutation",
        primary: Box::new(Error::Git {
            operation: "primary_operation",
            detail: "primary detail".to_owned(),
        }),
        cleanup: Box::new(Error::Git {
            operation: "cleanup_operation",
            detail: "cleanup detail".to_owned(),
        }),
    }
}

#[test]
fn settlement_retains_both_typed_failures_and_primary_source() {
    let error = settlement();
    assert!(matches!(error.primary(), Some(Error::Git { operation: "primary_operation", .. })));
    assert!(matches!(error.cleanup(), Some(Error::Git { operation: "cleanup_operation", .. })));
    assert!(
        matches!(std::error::Error::source(&error), Some(source) if source.to_string().contains("primary detail"))
    );
    let rendered = error.to_string();
    assert!(rendered.contains("primary detail"));
    assert!(rendered.contains("cleanup detail"));
}

#[test]
fn non_settlement_errors_do_not_expose_nested_accessors() {
    let error = Error::Validation { reason: "ordinary".to_owned() };
    assert!(error.primary().is_none());
    assert!(error.cleanup().is_none());
}
