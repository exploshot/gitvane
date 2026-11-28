use super::ls_files::quoted;
use crate::reply::{Failure, OperationResult, Output};
use crate::target::Target;
use workspace_runtime::reads::ReadOperation;

const COMMAND: &str = "cat-file";
const NEWLINE: char = '\n';

pub async fn run(target: &Target, object: String, kind_only: bool) -> Result<Output, Failure> {
    let read = target
        .read(ReadOperation::ReadObject { object, content: !kind_only })
        .await?
        .into_read_object()?;
    if kind_only {
        let text = format!("{}{NEWLINE}", quoted(&read.kind));
        return Output::new(
            COMMAND,
            &OperationResult { operation: COMMAND, data: read.kind },
            text,
        );
    }
    let text = read.pretty.clone();
    Output::new(COMMAND, &OperationResult { operation: COMMAND, data: read }, text)
}
