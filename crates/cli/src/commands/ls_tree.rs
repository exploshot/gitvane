use crate::quote::push_quoted;
use crate::reply::{Failure, OperationResult, Output};
use crate::target::Target;
use clap::Args;
use workspace_runtime::reads::ReadOperation;

const COMMAND: &str = "ls-tree";
const NEWLINE: char = '\n';
const TAB: char = '\t';
const LS_TREE_NAME_ONLY_HELP: &str = "Print only the path of each entry";
const LS_TREE_PATH_HELP: &str = "Directory inside the tree to list";
const LS_TREE_RECURSIVE_HELP: &str = "Descend into subtrees and list only files";
const LS_TREE_REVISION_HELP: &str = "Revision whose tree is listed";

#[derive(Debug, Args, PartialEq, Eq)]
pub struct LsTreeArgs {
    #[arg(value_name = "REV", help = LS_TREE_REVISION_HELP, value_parser = crate::parse_text)]
    pub rev: String,
    #[arg(value_name = "PATH", help = LS_TREE_PATH_HELP, value_parser = crate::parse_text)]
    pub path: Option<String>,
    #[arg(short = 'r', help = LS_TREE_RECURSIVE_HELP)]
    pub recursive: bool,
    #[arg(long, help = LS_TREE_NAME_ONLY_HELP)]
    pub name_only: bool,
}

pub async fn run(target: &Target, args: LsTreeArgs) -> Result<Output, Failure> {
    let LsTreeArgs { rev: revision, path, recursive, name_only } = args;
    let entries = target
        .read(ReadOperation::ListTree { revision, path, recursive })
        .await?
        .into_list_tree()?;
    let mut text = String::new();
    for entry in &entries {
        if !name_only {
            text.push_str(&format!("{} {} {}{TAB}", entry.mode, entry.kind, entry.oid));
        }
        push_quoted(&mut text, &entry.path, false);
        text.push(NEWLINE);
    }
    Output::new(COMMAND, &OperationResult { operation: COMMAND, data: entries }, text)
}
