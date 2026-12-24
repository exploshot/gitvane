use crate::reply::{Failure, Output, expect_read};
use crate::target::Target;
use crate::views;
use shared_errors::Error;
use workspace_runtime::reads::ReadOperation;

const LIST_COMMAND: &str = "undo.list";
const NO_ACTION: &str = "specify --list";

pub async fn run(target: &Target, list: bool) -> Result<Output, Failure> {
    if !list {
        return Err(Failure::Local(Error::Validation { reason: NO_ACTION.to_owned() }));
    }
    let result = target.read(ReadOperation::ListUndoSteps {}).await?;
    expect_read!(&result, ListUndoSteps(listing), LIST_COMMAND);
    Output::new(LIST_COMMAND, &result, views::undo_steps(listing))
}
