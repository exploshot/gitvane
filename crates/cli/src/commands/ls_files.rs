use crate::quote::{display_names, push_path};
use crate::reply::{Failure, OperationResult, Output};
use crate::target::Target;
use clap::Args;
use serde::Serialize;
use std::collections::BTreeMap;
use std::io::IsTerminal;
use workspace_runtime::reads::ReadOperation;

const COMMAND: &str = "ls-files";
const NUL: char = '\0';
const NEWLINE: char = '\n';
const PATHSPEC_MAGIC: char = ':';
const LS_FILES_NUL_HELP: &str = "Separate paths with NUL instead of newline";
const LS_FILES_PATHSPEC_HELP: &str = "Only list paths equal to or under these paths";
const LS_FILES_REV_HELP: &str = "List the tree of this revision instead of the index";

#[derive(Debug, Args, PartialEq, Eq)]
pub struct LsFilesArgs {
    #[arg(long, value_name = "REV", help = LS_FILES_REV_HELP, value_parser = crate::parse_text)]
    pub rev: Option<String>,
    #[arg(short = 'z', help = LS_FILES_NUL_HELP)]
    pub nul: bool,
    #[arg(value_name = "PATHSPEC", help = LS_FILES_PATHSPEC_HELP, value_parser = crate::parse_text)]
    pub pathspecs: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Listing<'a> {
    #[serde(flatten)]
    result: OperationResult<&'a [String]>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    display_names: BTreeMap<&'a str, String>,
}

pub async fn run(target: &Target, args: LsFilesArgs) -> Result<Output, Failure> {
    let LsFilesArgs { rev: revision, nul, pathspecs } = args;
    let pathspecs = from_current_directory(target, pathspecs)?;
    let paths =
        target.read(ReadOperation::ListFiles { revision, pathspecs }).await?.into_list_files()?;
    let separator = if nul { NUL } else { NEWLINE };
    let mut text = String::new();
    for path in &paths {
        if nul {
            text.push_str(path);
        } else {
            let shown = match git_engine::readable_path(path) {
                Some(name) => git_engine::marked_name(path, &name),
                None => path.clone(),
            };
            push_path(&mut text, path, &shown, false);
        }
        text.push(separator);
    }
    let result = OperationResult { operation: COMMAND, data: paths.as_slice() };
    let listing = Listing { result, display_names: display_names(&paths) };
    let mut output = Output::new(COMMAND, &listing, text)?;
    output.raw_text = nul && !std::io::stdout().is_terminal();
    Ok(output)
}

fn from_current_directory(target: &Target, pathspecs: Vec<String>) -> Result<Vec<String>, Failure> {
    let resolved = pathspecs
        .into_iter()
        .map(|pathspec| {
            if pathspec.starts_with(PATHSPEC_MAGIC) {
                Ok(pathspec)
            } else {
                target.path_argument(&pathspec)
            }
        })
        .collect::<Result<Vec<_>, _>>()?;
    if resolved.iter().any(String::is_empty) { Ok(Vec::new()) } else { Ok(resolved) }
}
