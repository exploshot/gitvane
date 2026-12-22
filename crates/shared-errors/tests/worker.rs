use shared_errors::{Error, LeaseError, WorkerError};
use std::error::Error as StdError;

const OPERATION: &str = "owned_worker_fixture";
const DETAIL: &str = "populated operation failure";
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
