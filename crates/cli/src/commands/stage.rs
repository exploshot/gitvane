use crate::parse_text;
use crate::reply::{Failure, Output};
use crate::target::Target;
use crate::views;
use clap::Args;
use shared_types::DiffTarget;
use workspace_runtime::hunk_id::{parse_hunk_id, resolve_selection};
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, ReadResult};

const STAGE_COMMAND: &str = "stage";
const UNSTAGE_COMMAND: &str = "unstage";
const PATH_HELP: &str = "File path relative to the current directory";
const HUNK_HELP: &str = "Digest-checked hunk id from gv diff --hunks";
pub const FORCE_HELP: &str = "Stage the path even if ignored by .gitignore";

#[derive(Debug, Args, PartialEq, Eq)]
#[group(required = true, multiple = false)]
pub struct PathsArgs {
    #[arg(value_name = "PATH", help = PATH_HELP, value_parser = parse_text)]
    pub paths: Vec<String>,
    #[arg(long, value_name = "ID", help = HUNK_HELP, conflicts_with = "paths", value_parser = parse_text)]
    pub hunk: Option<String>,
}

#[derive(Debug, serde::Serialize)]
struct StageOutcome {
    paths: Vec<String>,
}

pub async fn stage(args: PathsArgs, force: bool, target: &Target) -> Result<Output, Failure> {
    let PathsArgs { paths, hunk } = args;
    if let Some(id) = hunk {
        return apply_hunk(id, target, false).await;
    }
    let pathspecs =
        paths.iter().map(|path| target.path_argument(path)).collect::<Result<Vec<_>, _>>()?;
    let paths = stage_pathspecs(pathspecs, force, target).await?;
    let text = views::staged(&paths);
    Output::new(STAGE_COMMAND, &StageOutcome { paths }, text)
}

async fn stage_pathspecs(
    pathspecs: Vec<String>,
    force: bool,
    target: &Target,
) -> Result<Vec<String>, Failure> {
    let result =
        target.mutate(MutationOperation::StagePathspec { paths: pathspecs, force }).await?;
    let MutationResult::StagePathspec(touched) = result else {
        return Err(crate::reply::result_mismatch(STAGE_COMMAND));
    };
    Ok(touched)
}

pub async fn unstage(args: PathsArgs, target: &Target) -> Result<Output, Failure> {
    let PathsArgs { paths, hunk } = args;
    if let Some(id) = hunk {
        return apply_hunk(id, target, true).await;
    }
    let paths =
        paths.iter().map(|path| target.path_argument(path)).collect::<Result<Vec<_>, _>>()?;
    let paths = apply(paths, target, |path| MutationOperation::UnstageFile { path }).await?;
    let text = views::unstaged(&paths);
    Output::new(UNSTAGE_COMMAND, &StageOutcome { paths }, text)
}

async fn apply_hunk(id: String, target: &Target, staged: bool) -> Result<Output, Failure> {
    let parsed = parse_hunk_id(&id)?;
    let path = parsed.path.to_owned();
    let diff_target = if staged { DiffTarget::IndexToHead } else { DiffTarget::WorkdirToIndex };
    let result =
        target.read(ReadOperation::DiffFile { target: diff_target, path: path.clone() }).await?;
    let command = if staged { UNSTAGE_COMMAND } else { STAGE_COMMAND };
    let ReadResult::DiffFile(file) = result else {
        return Err(crate::reply::result_mismatch(command));
    };
    let selection = resolve_selection(&id, &file)?;
    let operation = if staged {
        MutationOperation::UnstageHunk { selection }
    } else {
        MutationOperation::StageHunk { selection }
    };
    target.mutate(operation).await?;
    let paths = vec![path];
    let text = if staged { views::unstaged(&paths) } else { views::staged(&paths) };
    Output::new(command, &StageOutcome { paths }, text)
}

async fn apply(
    paths: Vec<String>,
    target: &Target,
    operation: impl Fn(String) -> MutationOperation,
) -> Result<Vec<String>, Failure> {
    let mut applied = Vec::with_capacity(paths.len());
    for path in paths {
        target.mutate(operation(path.clone())).await?;
        applied.push(path);
    }
    Ok(applied)
}
