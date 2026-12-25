use git2::Repository;
use shared_errors::{Error, ProgramRole};

use crate::GitEnvironmentPolicy;
use crate::operation_state::quote_shell;
use crate::programs::{Invocation, Program, ProgramLimits, run};

const OPERATION: &str = "run_merge_driver";
const TEMP_FILE_PREFIX: &str = ".merge_file_";
const DRIVER_OUTPUT_LIMIT_BYTES: usize = 64 * 1024 * 1024;
const CONFLICT_EXIT_CEILING: i32 = 128;
const DRIVER_KILLED_DETAIL: &str = "the merge driver was terminated by a signal";

pub(crate) struct DriverRequest<'a> {
    pub(crate) name: &'a str,
    pub(crate) command: &'a str,
    pub(crate) path: &'a [u8],
    pub(crate) ancestor: &'a [u8],
    pub(crate) ours: &'a [u8],
    pub(crate) theirs: &'a [u8],
    pub(crate) marker_size: u16,
    pub(crate) labels: [&'a str; 3],
    pub(crate) recursive: bool,
}

pub(crate) enum DriverOutcome {
    Clean(Vec<u8>),
    Conflict(Vec<u8>),
}

struct DriverFiles {
    ancestor: std::path::PathBuf,
    ours: std::path::PathBuf,
    theirs: std::path::PathBuf,
}

impl Drop for DriverFiles {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.ancestor);
        let _ = std::fs::remove_file(&self.ours);
        let _ = std::fs::remove_file(&self.theirs);
    }
}

fn write_temp_file(
    directory: &std::path::Path,
    label: &str,
    content: &[u8],
) -> Result<std::path::PathBuf, Error> {
    let path = directory.join(format!("{TEMP_FILE_PREFIX}{}-{}", std::process::id(), label));
    std::fs::write(&path, content)
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    Ok(path)
}

fn shell_quoted(bytes: &[u8]) -> String {
    String::from_utf8_lossy(&quote_shell(bytes)).into_owned()
}

fn substitute(command: &str, files: &DriverFiles, request: &DriverRequest<'_>) -> String {
    let mut result = String::with_capacity(command.len());
    let mut characters = command.chars();
    while let Some(character) = characters.next() {
        if character != '%' {
            result.push(character);
            continue;
        }
        match characters.next() {
            Some('O') => {
                result.push_str(&shell_quoted(files.ancestor.to_string_lossy().as_bytes()))
            }
            Some('A') => result.push_str(&shell_quoted(files.ours.to_string_lossy().as_bytes())),
            Some('B') => result.push_str(&shell_quoted(files.theirs.to_string_lossy().as_bytes())),
            Some('L') => result.push_str(&request.marker_size.to_string()),
            Some('P') => result.push_str(&shell_quoted(request.path)),
            Some('S') => result.push_str(&shell_quoted(request.labels[0].as_bytes())),
            Some('X') => result.push_str(&shell_quoted(request.labels[1].as_bytes())),
            Some('Y') => result.push_str(&shell_quoted(request.labels[2].as_bytes())),
            Some('%') => result.push('%'),
            Some(other) => {
                result.push('%');
                result.push(other);
            }
            None => result.push('%'),
        }
    }
    result
}

pub(crate) fn run_driver(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    request: DriverRequest<'_>,
    checkpoint: Option<&dyn Fn() -> Result<(), Error>>,
) -> Result<DriverOutcome, Error> {
    let directory = match repo.workdir() {
        Some(directory) => directory,
        None => repo.path(),
    };
    let files = DriverFiles {
        ancestor: write_temp_file(directory, "O", request.ancestor)?,
        ours: write_temp_file(directory, "A", request.ours)?,
        theirs: write_temp_file(directory, "B", request.theirs)?,
    };
    let script = substitute(request.command, &files, &request);
    let outcome = run(
        repo,
        policy,
        Program {
            role: ProgramRole::MergeDriver,
            configured_by: format!("merge.{}.driver", request.name),
            invocation: Invocation::Shell { script: &script, arguments: Vec::new() },
            directory,
            environment: Vec::new(),
            input: None,
            limits: ProgramLimits {
                stdout: DRIVER_OUTPUT_LIMIT_BYTES,
                stderr: DRIVER_OUTPUT_LIMIT_BYTES,
                time: None,
            },
        },
        checkpoint,
    );
    let result = match outcome {
        Ok(output) => match output.status.code() {
            Some(0) => std::fs::read(&files.ours)
                .map(DriverOutcome::Clean)
                .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() }),
            Some(code) if code > 0 && code <= CONFLICT_EXIT_CEILING => std::fs::read(&files.ours)
                .map(DriverOutcome::Conflict)
                .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() }),
            Some(code) => Err(Error::MergeDriverFailed {
                driver: request.name.to_owned(),
                path: String::from_utf8_lossy(request.path).into_owned(),
                detail: format!("exit code {code}"),
            }),
            None => Err(Error::MergeDriverFailed {
                driver: request.name.to_owned(),
                path: String::from_utf8_lossy(request.path).into_owned(),
                detail: DRIVER_KILLED_DETAIL.to_owned(),
            }),
        },
        Err(error) => Err(error),
    };
    drop(files);
    let _ = request.recursive;
    result
}
