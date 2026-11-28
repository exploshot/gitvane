use crate::reply::{Failure, OperationResult, Output};
use crate::target::Target;
use std::io::IsTerminal;
use workspace_runtime::reads::ReadOperation;

const COMMAND: &str = "ls-files";
const NUL: char = '\0';
const NEWLINE: char = '\n';

pub async fn run(
    target: &Target,
    revision: Option<String>,
    pathspecs: Vec<String>,
    nul: bool,
) -> Result<Output, Failure> {
    let paths =
        target.read(ReadOperation::ListFiles { revision, pathspecs }).await?.into_list_files()?;
    let separator = if nul { NUL } else { NEWLINE };
    let mut text = String::new();
    for path in &paths {
        if nul {
            text.push_str(path);
        } else {
            push_quoted(&mut text, path);
        }
        text.push(separator);
    }
    let mut output =
        Output::new(COMMAND, &OperationResult { operation: COMMAND, data: paths }, text)?;
    output.raw_text = nul && !std::io::stdout().is_terminal();
    Ok(output)
}

pub(crate) fn quoted(value: &str) -> String {
    let mut text = String::new();
    push_quoted(&mut text, value);
    text
}

pub(crate) fn push_quoted(text: &mut String, path: &str) {
    let start = text.len();
    for byte in path.bytes() {
        match byte {
            b'"' | b'\\' => text.extend(['\\', char::from(byte)]),
            b' '..=b'~' => text.push(char::from(byte)),
            _ => text.push_str(&format!("\\{byte:03o}")),
        }
    }
    if text[start..] != *path {
        text.insert(start, '"');
        text.push('"');
    }
}
