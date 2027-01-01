use shared_errors::{Error, LoreRefusal, Result};
use shared_types::endpoint::{REMOTE_SCHEME, parse_repository_endpoint};
use shared_types::remote_protocol::{RpcFailureCode, RpcResponse};
use shared_types::{JobId, RepositoryEndpoint};
use workspace_runtime::jobs::JobLane;
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, ReadResult};
use workspace_runtime::repository_operation::{RepositoryOperation, RepositoryResult};
use workspace_runtime::transport::{TransportOperation, TransportResult};

use crate::live_jobs::rpc_failure;
use crate::remote_connections::remote_code;

const RESULT_MISMATCH: &str = "remote result mismatch";
const PULL_JOB_REQUIRED: &str = "remote pulls require a job identity";

pub fn unsupported() -> Error {
    Error::RepositoryEndpointUnsupported { scheme: REMOTE_SCHEME }
}

pub(crate) fn mismatch() -> Error {
    Error::RemoteTransport { reason: RESULT_MISMATCH }
}

pub fn is_remote(repo_path: &str) -> Result<bool> {
    Ok(matches!(parse_repository_endpoint(repo_path)?, RepositoryEndpoint::Remote { .. }))
}

pub fn settle_response(response: RpcResponse<RepositoryResult>) -> Result<RepositoryResult> {
    match response {
        RpcResponse::Success(success) => Ok(success.result),
        RpcResponse::Failure(failure) => Err(rpc_failure(failure)),
    }
}

pub fn read_request(operation: &ReadOperation, lane: JobLane) -> Result<RepositoryOperation> {
    Ok(RepositoryOperation::ReadInLane { operation: operation.remote_history_request()?, lane })
}

pub fn settle_read(result: RepositoryResult, operation: &ReadOperation) -> Result<ReadResult> {
    match result {
        RepositoryResult::Read(value) => value.settle_remote_history(operation),
        _ => Err(mismatch()),
    }
}

pub fn mutation_request(operation: &MutationOperation) -> Result<RepositoryOperation> {
    match operation {
        MutationOperation::PromoteBranch { .. } => {
            Err(Error::Flow { reason: shared_errors::FlowRejection::ReleaseNotAvailableHere })
        }
        MutationOperation::StoreLfsObject { .. }
        | MutationOperation::StageFile { .. }
        | MutationOperation::UnstageFile { .. }
        | MutationOperation::UnstagePaths { .. }
        | MutationOperation::IntentToAddPaths { .. }
        | MutationOperation::StagePathspec { .. }
        | MutationOperation::StageHunk { .. }
        | MutationOperation::UnstageHunk { .. }
        | MutationOperation::CreateSplitCommits { .. }
        | MutationOperation::CreateCommit { .. }
        | MutationOperation::AmendCommit { .. } => {
            Ok(RepositoryOperation::Mutation(operation.clone()))
        }
        MutationOperation::KeepConflictMarkers { operation: inner } => {
            mutation_request(inner)?;
            Ok(RepositoryOperation::Mutation(operation.clone()))
        }
        _ => Err(unsupported()),
    }
}

pub fn settle_mutation(
    result: RepositoryResult,
    operation: &MutationOperation,
) -> Result<MutationResult> {
    match result {
        RepositoryResult::Mutation(value) if value.matches(operation) => Ok(value),
        _ => Err(mismatch()),
    }
}

pub fn is_outcome_unknown(error: &Error) -> bool {
    matches!(
        error,
        Error::RemoteCall { code, .. } if *code == remote_code(RpcFailureCode::OutcomeUnknown).0
    ) || matches!(error, Error::Lore { refusal: LoreRefusal::OutcomeUnknown, .. })
}

pub fn transport_request(
    operation: &TransportOperation,
    job: Option<&JobId>,
) -> Result<RepositoryOperation> {
    let pull = matches!(
        operation,
        TransportOperation::Pull { .. }
            | TransportOperation::PullAbortingConflicts { .. }
            | TransportOperation::PullWithChanges { .. }
    );
    if pull && job.is_none() {
        return Err(Error::Validation { reason: PULL_JOB_REQUIRED.to_owned() });
    }
    Ok(RepositoryOperation::Transport(operation.clone()))
}

pub fn settle_transport(
    result: RepositoryResult,
    operation: &TransportOperation,
) -> Result<TransportResult> {
    match result {
        RepositoryResult::Transport(value) if value.matches(operation) => Ok(value),
        _ => Err(mismatch()),
    }
}
