use crate::copy;
use crate::reply::{Failure, OperationResult, Output};
use crate::target::Target;
use crate::views;
use clap::Args;
use serde::Serialize;
use shared_errors::Error;
use std::fs::{self, File};
use std::io::{self, BufWriter, Seek, Write};
use std::path::{Path, PathBuf};
use workspace_runtime::reads::ReadOperation;

const COMMAND: &str = "archive";
const WRITE_OPERATION: &str = "archive_write";
const TEMPORARY_SUFFIX: &str = "partial";
const CLEANUP_FAILED: &str = "temporary file cleanup failed";
const INTERRUPTED: &str = "interrupted";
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
    bytes: u64,
}

fn write_error(path: &Path, detail: String) -> Error {
    Error::Repo { operation: WRITE_OPERATION, path: Some(path.to_path_buf()), detail }
}

struct UntilEnding<'file>(&'file mut File);

impl Write for UntilEnding<'_> {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        if git_engine::is_ending() {
            return Err(io::Error::other(INTERRUPTED));
        }
        self.0.write(buffer)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

fn write_atomically(
    output: &Path,
    write: impl FnOnce(UntilEnding<'_>) -> Result<(), Failure>,
) -> Result<u64, Failure> {
    let temporary =
        PathBuf::from(format!("{}.{}.{TEMPORARY_SUFFIX}", output.display(), std::process::id()));
    let failed = |error: std::io::Error| Failure::from(write_error(output, error.to_string()));
    let change = git_engine::OpenChange::begin(WRITE_OPERATION)?;
    let mut file = File::create_new(&temporary).map_err(failed)?;
    let written = write(UntilEnding(&mut file)).and_then(|()| {
        let bytes = file.stream_position().map_err(failed)?;
        file.sync_all().and_then(|()| fs::rename(&temporary, output)).map_err(failed)?;
        Ok(bytes)
    });
    match written {
        Ok(bytes) => {
            change.complete();
            Ok(bytes)
        }
        Err(failure) => match fs::remove_file(&temporary) {
            Ok(()) => Err(failure),
            Err(cleanup) => {
                let detail = format!("{}; {CLEANUP_FAILED}: {cleanup}", failure.message());
                Err(write_error(output, detail).into())
            }
        },
    }
}

pub async fn run(target: &Target, args: ArchiveArgs) -> Result<Output, Failure> {
    let ArchiveArgs { rev: revision, format, output } = args;
    let mut kept_unknown = Vec::new();
    let bytes = match target {
        Target::Local(local) => {
            let repository = local.repository_path()?;
            write_atomically(Path::new(&output), |file| {
                let (mut sink, kept) = git_engine::archive_tree_into(
                    repository,
                    &revision,
                    format,
                    BufWriter::new(file),
                )?;
                kept_unknown = kept;
                Ok(sink
                    .flush()
                    .map_err(|error| write_error(Path::new(&output), error.to_string()))?)
            })?
        }
        Target::Remote(_) => {
            let read = ReadOperation::ArchiveTree { revision: revision.clone(), format };
            let archive = target.read(read).await?.into_archive()?;
            kept_unknown = archive.kept_unknown;
            write_atomically(Path::new(&output), |mut file| {
                Ok(file
                    .write_all(&archive.bytes)
                    .map_err(|error| write_error(Path::new(&output), error.to_string()))?)
            })?
        }
    };
    let text = format!("{output}{NEWLINE}");
    let data = ArchiveWritten { revision, output, bytes };
    let notes: Vec<_> = kept_unknown
        .iter()
        .map(|path| copy::git_files_placeholder_kept(views::sanitize(path)))
        .collect();
    let warning = (!notes.is_empty()).then(|| notes.join("\n"));
    let reply = OperationResult { operation: COMMAND, data };
    Ok(Output::new(COMMAND, &reply, text)?.with_warning(warning))
}
