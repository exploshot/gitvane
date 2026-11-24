use crate::reply::{Failure, Output, result_mismatch};
use crate::target::Target;
use serde::Serialize;
use workspace_runtime::reads::{ReadOperation, ReadResult};

const COMMAND: &str = "ls-files";
const NUL: &str = "\0";
const NEWLINE: &str = "\n";

#[derive(Serialize)]
struct Listing {
    operation: &'static str,
    data: Vec<String>,
}

pub async fn run(
    target: &Target,
    revision: Option<String>,
    pathspecs: Vec<String>,
    nul: bool,
) -> Result<Output, Failure> {
    let result = target.read(ReadOperation::ListFiles { revision, pathspecs }).await?;
    let ReadResult::ListFiles(paths) = result else {
        return Err(result_mismatch(COMMAND));
    };
    let separator = if nul { NUL } else { NEWLINE };
    let text = paths.iter().map(|path| format!("{path}{separator}")).collect::<String>();
    let output = Output::new(COMMAND, &Listing { operation: COMMAND, data: paths }, text)?;
    Ok(if nul { output.raw_text() } else { output })
}
