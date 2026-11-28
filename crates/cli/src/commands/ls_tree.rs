use super::ls_files::{push_quoted, quoted};
use crate::reply::{Failure, OperationResult, Output};
use crate::target::Target;
use workspace_runtime::reads::ReadOperation;

const COMMAND: &str = "ls-tree";
const NEWLINE: char = '\n';
const TAB: char = '\t';

pub async fn run(
    target: &Target,
    revision: String,
    path: Option<String>,
    recursive: bool,
    name_only: bool,
) -> Result<Output, Failure> {
    let entries = target
        .read(ReadOperation::ListTree { revision, path, recursive })
        .await?
        .into_list_tree()?;
    let mut text = String::new();
    for entry in &entries {
        if !name_only {
            text.push_str(&format!(
                "{} {} {}{TAB}",
                quoted(&entry.mode),
                quoted(&entry.kind),
                quoted(&entry.oid)
            ));
        }
        push_quoted(&mut text, &entry.path);
        text.push(NEWLINE);
    }
    Output::new(COMMAND, &OperationResult { operation: COMMAND, data: entries }, text)
}
