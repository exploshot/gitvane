use crate::reply::{Failure, OperationResult, Output, result_mismatch};
use crate::target::Target;
use std::io::IsTerminal;
use workspace_runtime::reads::{ReadOperation, ReadResult};

const COMMAND: &str = "ls-files";
const NUL: char = '\0';
const NEWLINE: char = '\n';
const QUOTE: char = '"';
const BACKSLASH: char = '\\';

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
    let mut text = String::new();
    for path in &paths {
        text.push_str(&if nul { path.clone() } else { quoted(path) });
        text.push(separator);
    }
    let mut output =
        Output::new(COMMAND, &OperationResult { operation: COMMAND, data: paths }, text)?;
    output.raw_text = nul && !std::io::stdout().is_terminal();
    Ok(output)
}

fn quoted(path: &str) -> String {
    if !path.chars().any(|c| c.is_control() || c == QUOTE || c == BACKSLASH) {
        return path.to_owned();
    }
    let escaped = path
        .chars()
        .flat_map(|c| {
            if c.is_control() || c == QUOTE || c == BACKSLASH {
                c.escape_default().collect::<Vec<_>>()
            } else {
                vec![c]
            }
        })
        .collect::<String>();
    format!("{QUOTE}{escaped}{QUOTE}")
}
