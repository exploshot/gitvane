use crate::parse_text;
use crate::reply::{Failure, Output};
use crate::target::Target;
use crate::views;
use clap::Args;
use workspace_runtime::mutations::MutationOperation;

const STAGE_COMMAND: &str = "stage";
const UNSTAGE_COMMAND: &str = "unstage";
const PATH_HELP: &str = "Repository-relative file path";

#[derive(Debug, Args, PartialEq, Eq)]
pub struct PathsArgs {
    #[arg(required = true, value_name = "PATH", help = PATH_HELP, value_parser = parse_text)]
    pub paths: Vec<String>,
}

#[derive(Debug, serde::Serialize)]
struct StageOutcome {
    paths: Vec<String>,
}

pub async fn stage(args: PathsArgs, target: &Target) -> Result<Output, Failure> {
    let paths = apply(args, target, |path| MutationOperation::StageFile { path }).await?;
    let text = views::staged(&paths);
    Output::new(STAGE_COMMAND, &StageOutcome { paths }, text)
}

pub async fn unstage(args: PathsArgs, target: &Target) -> Result<Output, Failure> {
    let paths = apply(args, target, |path| MutationOperation::UnstageFile { path }).await?;
    let text = views::unstaged(&paths);
    Output::new(UNSTAGE_COMMAND, &StageOutcome { paths }, text)
}

async fn apply(
    args: PathsArgs,
    target: &Target,
    operation: impl Fn(String) -> MutationOperation,
) -> Result<Vec<String>, Failure> {
    let mut applied = Vec::with_capacity(args.paths.len());
    for path in args.paths {
        target.mutate(operation(path.clone())).await?;
        applied.push(path);
    }
    Ok(applied)
}
