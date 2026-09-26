use crate::reply::{result_mismatch, Failure};
use crate::target::Target;
use workspace_runtime::reads::{ReadOperation, ReadResult};

pub async fn resolve_revision(
    target: &Target,
    command: &'static str,
    revision: &str,
) -> Result<String, Failure> {
    let result = target
        .read(ReadOperation::ResolveRevision {
            revision: revision.to_owned(),
            allow_missing_object: false,
        })
        .await?;
    match result {
        ReadResult::ResolveRevision(oid) => Ok(oid),
        _ => Err(result_mismatch(command)),
    }
}

pub async fn resolve_log_revision_for_resume(
    target: &Target,
    revision: &str,
) -> Result<String, Failure> {
    let result = target
        .read(ReadOperation::ResolveRevision {
            revision: revision.to_owned(),
            allow_missing_object: true,
        })
        .await?;
    match result {
        ReadResult::ResolveRevision(oid) => Ok(oid),
        _ => Err(result_mismatch("log")),
    }
}
