use crate::GlobalArgs;
use crate::reply::{Failure, Output};
use clap::{Args, ValueEnum};
use shared_errors::Error;
use std::path::PathBuf;
use workspace_runtime::repository_init::{
    InitRepositoryOptions, RepositoryObjectFormat, init_repository,
};

const COMMAND: &str = "init";
const CURRENT_DIRECTORY: &str = ".";
const PATH_HELP: &str = "Directory for the new repository";
const FORMAT_HELP: &str = "Object hash algorithm";
const BRANCH_HELP: &str = "Initial branch name";
const BARE_HELP: &str = "Create a repository without a working directory";
const LOCAL_ONLY: &str = "init requires a local destination without --remote or --daemon";
const INITIALIZED: &str = "Initialized repository";

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ObjectFormatArg {
    Sha1,
    Sha256,
}

#[derive(Debug, PartialEq, Eq, Args)]
pub struct InitArgs {
    #[arg(default_value = CURRENT_DIRECTORY, value_parser = crate::parse_path, help = PATH_HELP)]
    path: PathBuf,
    #[arg(long, value_enum, default_value_t = ObjectFormatArg::Sha1, help = FORMAT_HELP)]
    object_format: ObjectFormatArg,
    #[arg(long, value_parser = crate::parse_text, help = BRANCH_HELP)]
    initial_branch: Option<String>,
    #[arg(long, help = BARE_HELP)]
    bare: bool,
}

pub async fn run(args: InitArgs, global: &GlobalArgs) -> Result<Output, Failure> {
    if global.remote.is_some() || global.daemon.is_some() {
        return Err(Error::Validation { reason: LOCAL_ONLY.to_owned() }.into());
    }
    let options = InitRepositoryOptions {
        object_format: match args.object_format {
            ObjectFormatArg::Sha1 => RepositoryObjectFormat::Sha1,
            ObjectFormatArg::Sha256 => RepositoryObjectFormat::Sha256,
        },
        initial_branch: args.initial_branch,
        bare: args.bare,
    };
    let path = init_repository(args.path, options).await?;
    Output::new(COMMAND, &path, format!("{INITIALIZED} {}\n", path.display()))
}
