use crate::reply::{Failure, OperationResult, Output};
use crate::target::Target;
use clap::Args;
use shared_errors::Error;
use std::io;
use workspace_runtime::reads::ReadOperation;

const COMMAND: &str = "cat-file";
const NEWLINE: char = '\n';
const CAT_FILE_OBJECT_HELP: &str = "Object ID or revision";
const CAT_FILE_PRETTY_HELP: &str = "Pretty-print the object";
const CAT_FILE_TYPE_HELP: &str = "Print the object type";
const CAT_FILE_BATCH_HELP: &str =
    "Read object names from standard input and print each object with its ID, type and size";
const BATCH_ARGUMENT: &str = "batch";
const BATCH_WITHOUT_TEXT: &str =
    "--batch writes raw objects; --json and MCP are unavailable for it";

#[derive(Debug, Args, PartialEq, Eq)]
pub struct CatFileArgs {
    #[arg(short = 't', help = CAT_FILE_TYPE_HELP)]
    pub kind_only: bool,
    #[arg(short = 'p', help = CAT_FILE_PRETTY_HELP)]
    pub pretty: bool,
    #[arg(long, help = CAT_FILE_BATCH_HELP)]
    pub batch: bool,
    #[arg(
        value_name = "OBJECT",
        help = CAT_FILE_OBJECT_HELP,
        value_parser = crate::parse_text,
        required_unless_present = BATCH_ARGUMENT,
        conflicts_with = BATCH_ARGUMENT
    )]
    pub object: Option<String>,
}

fn batch(target: &Target, structured: bool) -> Result<Output, Failure> {
    if structured {
        return Err(Error::Validation { reason: BATCH_WITHOUT_TEXT.to_owned() }.into());
    }
    let repository = target.local()?.repository_path()?;
    engine_git::read_object_batch(repository, io::stdin().lock(), io::stdout().lock())?;
    Output::new(COMMAND, &(), String::new())
}

pub async fn run(target: &Target, args: CatFileArgs, structured: bool) -> Result<Output, Failure> {
    let CatFileArgs { kind_only, object, .. } = args;
    let Some(object) = object else {
        return batch(target, structured);
    };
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
