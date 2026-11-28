use crate::reply::{Failure, OperationResult, Output};
use crate::target::Target;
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
    let written = file
        .write_all(bytes)
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::rename(&temporary, output));
    if let Err(error) = written {
        let detail = match fs::remove_file(&temporary) {
            Ok(()) => error.to_string(),
            Err(cleanup) => format!("{error}; {CLEANUP_FAILED}: {cleanup}"),
        };
        return Err(write_error(output, detail));
    }
    Ok(())
}

pub async fn run(
    target: &Target,
    revision: String,
    format: git_engine::ArchiveFormat,
    output: String,
) -> Result<Output, Failure> {
    let archive =
        target.read(ReadOperation::ArchiveTree { revision: revision.clone(), format }).await?;
    let bytes = archive.into_archive_tree()?;
    write_atomically(Path::new(&output), &bytes)?;
    let text = format!("{output}{NEWLINE}");
    let data = ArchiveWritten { revision, output, bytes: bytes.len() };
    Output::new(COMMAND, &OperationResult { operation: COMMAND, data }, text)
}
