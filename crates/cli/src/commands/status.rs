use crate::reply::{Failure, Output, result_mismatch};
use crate::target::Target;
use crate::views;
use workspace_runtime::reads::{ReadOperation, ReadResult};

const COMMAND: &str = "status";

pub async fn run(target: &Target) -> Result<Output, Failure> {
    let result = target.read(ReadOperation::Status {}).await?;
    let ReadResult::Status(status) = &result else {
        return Err(result_mismatch(COMMAND));
    };
    Output::new(COMMAND, &result, views::status(status, &target.path_display()?)?)
}
