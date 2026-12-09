use crate::reply::{Failure, OperationResult, Output, expect_mutation};
use crate::target::Target;
use crate::views::sanitize;
use clap::Subcommand;
use shared_errors::Error;
use shared_types::{BundleCreateRequest, BundleFetchRequest, BundleReport};
use std::path::{Path, PathBuf};
use workspace_runtime::mutations::MutationOperation;
use workspace_runtime::reads::ReadOperation;

const CREATE_ABOUT: &str = "Write a bundle file holding the given revision range";
const VERIFY_ABOUT: &str = "Check that a bundle file is complete against this repository";
const FETCH_ABOUT: &str = "Fetch refs from a bundle file as if it were a remote";
const CREATE_COMMAND: &str = "bundle.create";
const VERIFY_COMMAND: &str = "bundle.verify";
const FETCH_COMMAND: &str = "bundle.fetch";
const PATH_OPERATION: &str = "bundle_path";
const FILE_HELP: &str = "Bundle file";
const REVISIONS_HELP: &str = "Revision ranges to include, such as main or base..topic";
const ALL_HELP: &str = "Include every reference";
const REFSPECS_HELP: &str = "Refspecs to fetch; defaults to +refs/heads/*:refs/remotes/bundle/*";
const NO_PARENT: &str = "bundle path has no file name";
const NOT_UTF8: &str = "bundle path is not valid UTF-8";
const HEAD_SEPARATOR: char = '\t';

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum BundleCommand {
    #[command(about = CREATE_ABOUT)]
    Create {
        #[arg(help = FILE_HELP, value_parser = crate::parse_path)]
        file: PathBuf,
        #[arg(help = REVISIONS_HELP, value_parser = crate::parse_text)]
        revisions: Vec<String>,
        #[arg(help = ALL_HELP, long)]
        all: bool,
    },
    #[command(about = VERIFY_ABOUT)]
    Verify {
        #[arg(help = FILE_HELP, value_parser = crate::parse_path)]
        file: PathBuf,
    },
    #[command(about = FETCH_ABOUT)]
    Fetch {
        #[arg(help = FILE_HELP, value_parser = crate::parse_path)]
        file: PathBuf,
        #[arg(help = REFSPECS_HELP, value_parser = crate::parse_text)]
        refspecs: Vec<String>,
    },
}

pub async fn run(command: BundleCommand, target: &Target) -> Result<Output, Failure> {
    target.local()?;
    match command {
        BundleCommand::Create { file, revisions, all } => {
            let file = new_file_path(&file)?;
            let request = BundleCreateRequest { file, revisions, all };
            let result = target.mutate(MutationOperation::BundleCreate { request }).await?;
            expect_mutation!(&result, BundleCreate(report), CREATE_COMMAND);
            Output::new(CREATE_COMMAND, &result, render(report))
        }
        BundleCommand::Verify { file } => {
            let file = existing_file_path(&file)?;
            let report =
                target.read(ReadOperation::BundleVerify { file }).await?.into_bundle_verify()?;
            let text = render(&report);
            Output::new(
                VERIFY_COMMAND,
                &OperationResult { operation: VERIFY_COMMAND, data: report },
                text,
            )
        }
        BundleCommand::Fetch { file, refspecs } => {
            let file = existing_file_path(&file)?;
            let request = BundleFetchRequest { file, refspecs };
            let result = target.mutate(MutationOperation::BundleFetch { request }).await?;
            expect_mutation!(&result, BundleFetch(report), FETCH_COMMAND);
            Output::new(FETCH_COMMAND, &result, render(report))
        }
    }
}

fn render(report: &BundleReport) -> String {
    report
        .heads
        .iter()
        .map(|head| {
            format!("{}{HEAD_SEPARATOR}{}\n", sanitize(&head.oid), sanitize(&head.ref_name))
        })
        .collect()
}

fn path_error(path: &Path, detail: String) -> Error {
    Error::Repo { operation: PATH_OPERATION, path: Some(path.to_path_buf()), detail }
}

fn existing_file_path(file: &Path) -> Result<String, Error> {
    let resolved = file.canonicalize().map_err(|error| path_error(file, error.to_string()))?;
    path_text(file, resolved)
}

fn new_file_path(file: &Path) -> Result<String, Error> {
    let name = file.file_name().ok_or_else(|| path_error(file, NO_PARENT.to_owned()))?;
    let directory = match file.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    let resolved =
        directory.canonicalize().map_err(|error| path_error(file, error.to_string()))?.join(name);
    path_text(file, resolved)
}

fn path_text(original: &Path, resolved: PathBuf) -> Result<String, Error> {
    resolved.into_os_string().into_string().map_err(|_| path_error(original, NOT_UTF8.to_owned()))
}
