use crate::reply::{Failure, OperationResult, Output};
use crate::target::Target;
use clap::Args;
use serde::Serialize;
use shared_errors::Error;
use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use workspace_runtime::reads::ReadOperation;

const COMMAND: &str = "archive";
const WRITE_OPERATION: &str = "archive_write";
const TEMPORARY_SUFFIX: &str = "partial";
const CLEANUP_FAILED: &str = "temporary file cleanup failed";
const NEWLINE: char = '\n';
const ARCHIVE_FORMAT_HELP: &str = "Archive format: tar or tar.gz";
const ARCHIVE_OUTPUT_HELP: &str = "File to write the archive to";
const ARCHIVE_REVISION_HELP: &str = "Revision whose tree is archived";

#[derive(Debug, Args, PartialEq, Eq)]
pub struct ArchiveArgs {
    #[arg(value_name = "REV", help = ARCHIVE_REVISION_HELP, value_parser = crate::parse_text)]
    pub rev: String,
    #[arg(long, help = ARCHIVE_FORMAT_HELP, value_parser = git_engine::ArchiveFormat::parse)]
    pub format: git_engine::ArchiveFormat,
    #[arg(short = 'o', long, value_name = "FILE", help = ARCHIVE_OUTPUT_HELP, value_parser = crate::parse_text)]
    pub output: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ArchiveWritten {
    revision: String,
    output: String,
    bytes: usize,
}

fn write_error(path: &Path, detail: String) -> Error {
    Error::Repo { operation: WRITE_OPERATION, path: Some(path.to_path_buf()), detail }
}

fn write_atomically(output: &Path, bytes: &[u8]) -> Result<(), Error> {
    let temporary =
        PathBuf::from(format!("{}.{}.{TEMPORARY_SUFFIX}", output.display(), std::process::id()));
    let mut file =
        File::create_new(&temporary).map_err(|error| write_error(output, error.to_string()))?;
    file.write_all(bytes)
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::rename(&temporary, output))
        .map_err(|error| {
            let detail = match fs::remove_file(&temporary) {
                Ok(()) => error.to_string(),
                Err(cleanup) => format!("{error}; {CLEANUP_FAILED}: {cleanup}"),
            };
            write_error(output, detail)
        })
}

pub async fn run(target: &Target, args: ArchiveArgs) -> Result<Output, Failure> {
    let ArchiveArgs { rev: revision, format, output } = args;
    let read = ReadOperation::ArchiveTree { revision: revision.clone(), format };
    let bytes = target.read(read).await?.into_file_at_revision()?;
    write_atomically(Path::new(&output), &bytes)?;
    let text = format!("{output}{NEWLINE}");
    let data = ArchiveWritten { revision, output, bytes: bytes.len() };
    Output::new(COMMAND, &OperationResult { operation: COMMAND, data }, text)
}
