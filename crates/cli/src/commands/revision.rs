use crate::reply::{Failure, OperationResult, Output, result_mismatch};
use crate::target::Target;
use workspace_runtime::reads::{ReadOperation, ReadResult};

pub async fn resolve_revision(
    target: &Target,
    command: &'static str,
    revision: &str,
) -> Result<String, Failure> {
    let result =
        target.read(ReadOperation::ResolveRevision { revision: revision.to_owned() }).await?;
    match result {
        ReadResult::ResolveRevision(oid) => Ok(oid),
        _ => Err(result_mismatch(command)),
    }
}

const REV_PARSE_COMMAND: &str = "rev-parse";

pub async fn rev_parse(target: &Target, revision: &str) -> Result<Output, Failure> {
    let oid = resolve_revision(target, REV_PARSE_COMMAND, revision).await?;
    let text = format!("{oid}\n");
    Output::new(
        REV_PARSE_COMMAND,
        &OperationResult { operation: REV_PARSE_COMMAND, data: oid },
        text,
    )
}
