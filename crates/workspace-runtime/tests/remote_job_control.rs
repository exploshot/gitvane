use serde_json::json;
use shared_types::remote_protocol::{RpcMethod, RpcOperation};
use shared_types::{JobCancelRequest, JobCancellationReason, JobId, JobPhase, JobProgress};
use workspace_runtime::repository_operation::{RepositoryOperation, RepositoryResult};

const QUERY_KEY: &str = "remote:job:one";
const SEQUENCE: u32 = 3;

#[test]
fn remote_job_operations_use_distinct_methods_and_match_only_the_requested_job() {
    let job = JobId { query_key: QUERY_KEY.to_owned(), sequence: SEQUENCE };
    let request =
        JobCancelRequest { job: job.clone(), reason: JobCancellationReason::RequestedByUser };
    let read = RepositoryOperation::JobProgress(job.clone());
    let cancel = RepositoryOperation::JobCancel(request.clone());
    assert_eq!(read.method(), RpcMethod::RepositoryJobProgress);
    assert_eq!(cancel.method(), RpcMethod::RepositoryJobCancel);
    assert_eq!(serde_json::to_value(&read).unwrap()["kind"], "jobProgress");
    assert_eq!(serde_json::to_value(&cancel).unwrap()["kind"], "jobCancel");
    assert_eq!(serde_json::to_value(&cancel).unwrap()["request"]["reason"], "requestedByUser");

    let progress = JobProgress {
        job: job.clone(),
        phase: JobPhase::Running,
        completed_units: 1,
        total_units: Some(2),
    };
    let read_result = RepositoryResult::JobProgress(progress.clone());
    let cancel_result = RepositoryResult::JobCancel(progress);
    assert!(read_result.matches(&read));
    assert!(cancel_result.matches(&cancel));
    assert!(!read_result.matches(&cancel));
    assert!(!cancel_result.matches(&read));
    assert!(!read_result.matches(&RepositoryOperation::JobProgress(JobId {
        query_key: QUERY_KEY.to_owned(),
        sequence: SEQUENCE + 1,
    })));
    assert_eq!(
        serde_json::to_value(&cancel_result).unwrap()["result"]["phase"],
        json!({"kind": "running"})
    );
}
