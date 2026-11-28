use super::ls_files::{push_quoted, quoted};
use crate::reply::{Failure, OperationResult, Output};
use crate::target::Target;
use workspace_runtime::reads::ReadOperation;

const COMMAND: &str = "grep";
const NEWLINE: char = '\n';
const SEPARATOR: char = ':';

pub async fn run(
    target: &Target,
    pattern: String,
    revision: Option<String>,
    pathspecs: Vec<String>,
) -> Result<Output, Failure> {
    let report = target
        .read(ReadOperation::GrepTree { pattern, revision, pathspecs })
        .await?
        .into_grep_tree()?;
    let mut text = String::new();
    for found in &report.matches {
        push_quoted(&mut text, &found.path);
        text.push_str(&format!(
            "{SEPARATOR}{}{SEPARATOR}{}{NEWLINE}",
            found.line,
            quoted(&found.text)
        ));
    }
    Output::new(COMMAND, &OperationResult { operation: COMMAND, data: report }, text)
}
