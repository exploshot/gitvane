use crate::reply::{EXIT_INTERNAL, Failure, OperationResult, Output, result_mismatch};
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

const MERGE_BASE_COMMAND: &str = "merge-base";
const EXIT_NOT_ANCESTOR: u8 = EXIT_INTERNAL;

pub async fn is_ancestor(
    target: &Target,
    ancestor: &str,
    descendant: &str,
) -> Result<Output, Failure> {
    let ancestor_sha = resolve_revision(target, MERGE_BASE_COMMAND, ancestor).await?;
    let descendant_sha = resolve_revision(target, MERGE_BASE_COMMAND, descendant).await?;
    let result = target.read(ReadOperation::IsAncestor { ancestor_sha, descendant_sha }).await?;
    let ReadResult::IsAncestor(is_ancestor) = result else {
        return Err(result_mismatch(MERGE_BASE_COMMAND));
    };
    let output = Output::new(
        MERGE_BASE_COMMAND,
        &OperationResult { operation: MERGE_BASE_COMMAND, data: is_ancestor },
        String::new(),
    )?;
    Ok(if is_ancestor { output } else { output.with_exit_status(EXIT_NOT_ANCESTOR) })
}
