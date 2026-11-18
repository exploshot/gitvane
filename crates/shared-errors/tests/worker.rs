use shared_errors::{Error, LeaseError, WorkerError, WorkerProcessWaitError, WorkerResult};
use std::error::Error as StdError;
use std::io;

const OPERATION: &str = "owned_worker_fixture";
const DETAIL: &str = "populated operation failure";
const SPAWN_DETAIL: &str = "populated thread spawn failure";

#[test]
fn process_wait_error_keeps_outcome_and_worker_source() {
    let error =
        WorkerProcessWaitError { outcome: Some(0_u8), error: Box::new(WorkerError::JoinFailed) };
    assert_eq!(error.outcome, Some(0));
    let source = error.source().unwrap().downcast_ref::<Box<WorkerError>>().unwrap();
    assert!(matches!(**source, WorkerError::JoinFailed));
}

#[test]
fn conversions_preserve_typed_sources() {
    let failures: Vec<WorkerResult<()>> = vec![
        Err(LeaseError::Fenced.into()),
        Err(Error::Git { operation: OPERATION, detail: DETAIL.to_owned() }.into()),
        Err(io::Error::new(io::ErrorKind::PermissionDenied, SPAWN_DETAIL).into()),
    ];
    let errors: Vec<_> = failures.into_iter().map(Result::unwrap_err).collect();
    assert_eq!(errors.len(), 3);
    assert!(matches!(&errors[0], WorkerError::Lease(LeaseError::Fenced)));
    assert!(matches!(&errors[1], WorkerError::Operation(Error::Git { operation, detail })
        if *operation == OPERATION && detail == DETAIL));
    assert!(matches!(&errors[2], WorkerError::Spawn(source)
        if source.kind() == io::ErrorKind::PermissionDenied && source.to_string() == SPAWN_DETAIL));
    assert!(matches!(
        errors[0].source().unwrap().downcast_ref::<LeaseError>(),
        Some(LeaseError::Fenced)
    ));
    assert!(matches!(errors[1].source().unwrap().downcast_ref::<Error>(),
        Some(Error::Git { operation, detail }) if *operation == OPERATION && detail == DETAIL));
    let source = errors[2].source().unwrap().downcast_ref::<io::Error>().unwrap();
    assert_eq!(source.kind(), io::ErrorKind::PermissionDenied);
    assert_eq!(source.to_string(), SPAWN_DETAIL);
}

#[test]
fn stopping_failure_preserves_both_causes_and_primary_source_chain() {
    let error = WorkerError::StoppingFailed {
        cause: Box::new(LeaseError::AuthorityRefused.into()),
        completion: Box::new(Error::Git { operation: OPERATION, detail: DETAIL.to_owned() }.into()),
    };
    let source = error.source().unwrap().downcast_ref::<Box<WorkerError>>().unwrap().as_ref();
    assert!(matches!(source, WorkerError::Lease(LeaseError::AuthorityRefused)));
    assert!(matches!(
        source.source().unwrap().downcast_ref::<LeaseError>(),
        Some(LeaseError::AuthorityRefused)
    ));
    match &error {
        WorkerError::StoppingFailed { cause, completion } => {
            assert!(matches!(cause.as_ref(), WorkerError::Lease(LeaseError::AuthorityRefused)));
            assert!(matches!(completion.as_ref(), WorkerError::Operation(Error::Git {
                operation, detail,
            }) if *operation == OPERATION && detail == DETAIL));
            assert!(completion.source().unwrap().is::<Error>());
        }
        other => panic!("expected two retained typed failures: {other:?}"),
    }
    let rendered = error.to_string();
    assert!(rendered.contains(&LeaseError::AuthorityRefused.to_string()));
    assert!(rendered.contains(DETAIL));
}

#[test]
fn terminal_control_errors_have_fixed_diagnostics_and_no_hidden_source() {
    let cases = [
        (WorkerError::JoinFailed, "owned worker or supervisor failed to join"),
        (WorkerError::Cancelled, "owned worker was cancelled"),
        (WorkerError::AlreadyObserved, "owned worker completion was already observed"),
    ];
    let outcomes: Vec<_> = cases
        .into_iter()
        .map(|(error, expected)| (error.to_string(), error.source().is_none(), expected))
        .collect();
    assert_eq!(outcomes.len(), 3);
    for (rendered, source_absent, expected) in outcomes {
        assert_eq!(rendered, expected);
        assert!(source_absent);
    }
}
