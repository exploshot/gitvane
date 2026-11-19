use std::future::Future;

use shared_errors::Result;
use shared_types::BranchRef;

use crate::reads::{ReadOperation, ReadResult};

pub async fn branch_refs<R, F>(read: &R) -> Result<Vec<BranchRef>>
where
    R: Fn(ReadOperation) -> F,
    F: Future<Output = Result<ReadResult>>,
{
    read(ReadOperation::BranchRefs {}).await?.into_branch_refs()
}
