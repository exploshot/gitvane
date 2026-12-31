use crate::reply::{Failure, OperationResult, Output};
use crate::target::Target;
use clap::Args;
use workspace_runtime::reads::ReadOperation;

const COMMAND: &str = "cat-file";
const NEWLINE: char = '\n';
const CAT_FILE_OBJECT_HELP: &str = "Object ID or revision";
const CAT_FILE_PRETTY_HELP: &str = "Pretty-print the object";
const CAT_FILE_TYPE_HELP: &str = "Print the object type";

#[derive(Debug, Args, PartialEq, Eq)]
pub struct CatFileArgs {
    #[arg(short = 't', help = CAT_FILE_TYPE_HELP)]
    pub kind_only: bool,
    #[arg(short = 'p', help = CAT_FILE_PRETTY_HELP)]
    pub pretty: bool,
    #[arg(value_name = "OBJECT", help = CAT_FILE_OBJECT_HELP, value_parser = crate::parse_text)]
    pub object: String,
}

pub async fn run(target: &Target, args: CatFileArgs) -> Result<Output, Failure> {
    let CatFileArgs { kind_only, object, .. } = args;
    let read = target
        .read(ReadOperation::ReadObject { object, content: !kind_only })
        .await?
        .into_read_object()?;
    if kind_only {
        let text = format!("{}{NEWLINE}", read.kind);
        return Output::new(
            COMMAND,
            &OperationResult { operation: COMMAND, data: read.kind },
            text,
        );
    }
    let text = read.pretty.clone();
    Output::new(COMMAND, &OperationResult { operation: COMMAND, data: read }, text)
}
