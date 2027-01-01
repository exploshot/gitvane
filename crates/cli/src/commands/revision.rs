use crate::reply::{
    EXIT_GIT_NOT_ANCESTOR, Failure, OperationResult, Output, expect_read, result_mismatch,
};
use crate::target::Target;
use clap::{ArgGroup, Args};
use git_engine::RepositoryPathQuery;
use shared_errors::Error;
use workspace_runtime::reads::{ReadOperation, ReadResult};

pub async fn resolve_revision(
    target: &Target,
    command: &'static str,
    revision: &str,
) -> Result<String, Failure> {
    let result =
        target.read(ReadOperation::ResolveRevision { revision: revision.to_owned() }).await?;
    match result {
        ReadResult::ResolveRevision(oid) => Ok(oid),
        _ => Err(result_mismatch(command)),
    }
}

const REV_PARSE_COMMAND: &str = "rev-parse";
const TREE_PEEL: &str = "^{tree}";
const SHOW_TOPLEVEL_OPERATION: &str = "showToplevel";
const COMMON_DIRECTORY_OPERATION: &str = "gitCommonDir";
const GIT_PATH_OPERATION: &str = "gitPath";
const REVISION_HELP: &str = "Revision to resolve";
const SHOW_TOPLEVEL_HELP: &str = "Print the root of the working tree";
const COMMON_DIRECTORY_HELP: &str = "Print the Git directory shared by all worktrees";
const GIT_PATH_HELP: &str = "Print where Git keeps NAME, such as hooks or MERGE_HEAD";
const TARGET_REQUIRED: &str = "rev-parse needs a revision or one path option";

#[derive(Debug, Args, PartialEq, Eq)]
#[command(group(
    ArgGroup::new("rev_parse_target")
        .required(true)
        .multiple(false)
        .args(["revision", "show_toplevel", "git_common_dir", "git_path"])
))]
pub struct RevParseArgs {
    #[arg(help = REVISION_HELP, value_parser = crate::parse_text)]
    pub revision: Option<String>,
    #[arg(long, help = SHOW_TOPLEVEL_HELP)]
    pub show_toplevel: bool,
    #[arg(long, help = COMMON_DIRECTORY_HELP)]
    pub git_common_dir: bool,
    #[arg(long, value_name = "NAME", help = GIT_PATH_HELP, value_parser = crate::parse_text)]
    pub git_path: Option<String>,
}

pub async fn rev_parse(target: &Target, args: RevParseArgs) -> Result<Output, Failure> {
    let (operation, data) = match args {
        RevParseArgs { revision: Some(revision), .. } if revision.ends_with(TREE_PEEL) => {
            let repository = target.local()?.repository_path()?;
            (REV_PARSE_COMMAND, git_engine::resolve_object_id(repository, &revision)?)
        }
        RevParseArgs { revision: Some(revision), .. } => {
            (REV_PARSE_COMMAND, resolve_revision(target, REV_PARSE_COMMAND, &revision).await?)
        }
        RevParseArgs { show_toplevel: true, .. } => {
            (SHOW_TOPLEVEL_OPERATION, repository_path(target, &RepositoryPathQuery::Toplevel)?)
        }
        RevParseArgs { git_common_dir: true, .. } => (
            COMMON_DIRECTORY_OPERATION,
            repository_path(target, &RepositoryPathQuery::CommonDirectory)?,
        ),
        RevParseArgs { git_path: Some(name), .. } => {
            (GIT_PATH_OPERATION, repository_path(target, &RepositoryPathQuery::GitPath(name))?)
        }
        RevParseArgs { .. } => {
            return Err(Error::Validation { reason: TARGET_REQUIRED.to_owned() }.into());
        }
    };
    let text = format!("{data}\n");
    Output::new(REV_PARSE_COMMAND, &OperationResult { operation, data }, text)
}

fn repository_path(target: &Target, query: &RepositoryPathQuery) -> Result<String, Failure> {
    let path = git_engine::repository_path_of(target.local()?.repository_path()?, query)?;
    match path.to_str() {
        Some(path) => Ok(path.to_owned()),
        None => Err(Error::RepositoryPathUnavailable { path }.into()),
    }
}

const MERGE_BASE_COMMAND: &str = "merge-base";

pub async fn is_ancestor(
    target: &Target,
    ancestor: &str,
    descendant: &str,
) -> Result<Output, Failure> {
    let ancestor_sha = resolve_revision(target, MERGE_BASE_COMMAND, ancestor).await?;
    let descendant_sha = resolve_revision(target, MERGE_BASE_COMMAND, descendant).await?;
    let result = target.read(ReadOperation::IsAncestor { ancestor_sha, descendant_sha }).await?;
    expect_read!(result, IsAncestor(is_ancestor), MERGE_BASE_COMMAND);
    let output = Output::new(
        MERGE_BASE_COMMAND,
        &OperationResult { operation: MERGE_BASE_COMMAND, data: is_ancestor },
        String::new(),
    )?;
    Ok(if is_ancestor { output } else { output.with_exit_status(EXIT_GIT_NOT_ANCESTOR) })
}
