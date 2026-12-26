use std::ffi::{OsStr, OsString};
use std::io::Write;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::Path;

use git2::Repository;
use shared_errors::{Error, ProgramRole};
use tempfile::NamedTempFile;

use crate::GitEnvironmentPolicy;
use crate::git_environment::optional_config;
use crate::operation_state::quote_shell;
use crate::programs::{Invocation, Program, ProgramLimits, SHELL_FLAG, SHELL_PROGRAM, run};

const OPERATION: &str = "run_merge_driver";
const TEMP_FILE_PREFIX: &str = ".merge_file_";
const DRIVER_OUTPUT_LIMIT_BYTES: usize = 64 * 1024 * 1024;
const CONFLICT_EXIT_CEILING: i32 = 128;
const UNNAMED_DRIVER_FILE: &str = "a merge driver file has no name";
const DRIVER_KILLED_DETAIL: &str = "the merge driver was terminated by a signal";

pub(crate) struct DriverRequest<'a> {
    pub(crate) name: &'a str,
    pub(crate) command: &'a str,
    pub(crate) path: &'a [u8],
    pub(crate) ancestor: &'a [u8],
    pub(crate) ours: &'a [u8],
    pub(crate) theirs: &'a [u8],
    pub(crate) marker_size: u16,
    pub(crate) labels: [&'a [u8]; 3],
    pub(crate) recursive: bool,
}

pub(crate) enum DriverOutcome {
    Clean(Vec<u8>),
    Conflict(Vec<u8>),
}

struct DriverFiles {
    ancestor: NamedTempFile,
    ours: NamedTempFile,
    theirs: NamedTempFile,
}

impl DriverFiles {
    fn write(directory: &Path, request: &DriverRequest<'_>) -> Result<Self, Error> {
        Ok(Self {
            ancestor: temporary_file(directory, request.ancestor)?,
            ours: temporary_file(directory, request.ours)?,
            theirs: temporary_file(directory, request.theirs)?,
        })
    }

    fn remove(self) {
        for file in [self.ancestor, self.ours, self.theirs] {
            let path = file.path().to_path_buf();
            if let Err(error) = file.close()
                && error.kind() != std::io::ErrorKind::NotFound
            {
                tracing::warn!(%error, path = %path.display(), "a merge driver file was left");
            }
        }
    }
}

fn io_failure(error: std::io::Error) -> Error {
    Error::Git { operation: OPERATION, detail: error.to_string() }
}

fn temporary_file(directory: &Path, content: &[u8]) -> Result<NamedTempFile, Error> {
    let mut file = tempfile::Builder::new()
        .prefix(TEMP_FILE_PREFIX)
        .tempfile_in(directory)
        .map_err(io_failure)?;
    file.write_all(content).map_err(io_failure)?;
    Ok(file)
}

fn file_name(file: &NamedTempFile) -> Result<&[u8], Error> {
    file.path()
        .file_name()
        .map(OsStr::as_bytes)
        .ok_or_else(|| Error::Git { operation: OPERATION, detail: UNNAMED_DRIVER_FILE.to_owned() })
}

fn substitute(
    command: &str,
    files: &DriverFiles,
    request: &DriverRequest<'_>,
) -> Result<OsString, Error> {
    let mut script = Vec::with_capacity(command.len());
    let mut bytes = command.bytes();
    while let Some(byte) = bytes.next() {
        if byte != b'%' {
            script.push(byte);
            continue;
        }
        match bytes.next() {
            Some(b'O') => script.extend_from_slice(file_name(&files.ancestor)?),
            Some(b'A') => script.extend_from_slice(file_name(&files.ours)?),
            Some(b'B') => script.extend_from_slice(file_name(&files.theirs)?),
            Some(b'L') => script.extend_from_slice(request.marker_size.to_string().as_bytes()),
            Some(b'P') => script.extend(quote_shell(request.path)),
            Some(b'S') => script.extend(quote_shell(request.labels[0])),
            Some(b'X') => script.extend(quote_shell(request.labels[1])),
            Some(b'Y') => script.extend(quote_shell(request.labels[2])),
            Some(b'%') => script.push(b'%'),
            Some(other) => script.extend_from_slice(&[b'%', other]),
            None => script.push(b'%'),
        }
    }
    Ok(OsString::from_vec(script))
}

fn recursive_driver(
    repo: &Repository,
    policy: GitEnvironmentPolicy,
    name: &str,
) -> Result<Option<(String, String)>, Error> {
    let config = crate::caller_config::load(Some(repo), policy)?;
    let value = |key: String| optional_config(config.get_string(&key), OPERATION);
    let Some(replacement) = value(format!("merge.{name}.recursive"))? else {
        return Ok(None);
    };
    let command = value(format!("merge.{replacement}.driver"))?;
    Ok(command.map(|command| (replacement, command)))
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
    let replacement =
        if request.recursive { recursive_driver(repo, policy, request.name)? } else { None };
    let (name, command) = match &replacement {
        Some((name, command)) => (name.as_str(), command.as_str()),
        None => (request.name, request.command),
    };
    let files = DriverFiles::write(directory, &request)?;
    let script = substitute(command, &files, &request)?;
    let program = Program {
        role: ProgramRole::MergeDriver,
        configured_by: format!("merge.{name}.driver"),
        invocation: Invocation::Direct {
            program: OsStr::new(SHELL_PROGRAM),
            arguments: vec![SHELL_FLAG.into(), script],
        },
        directory,
        environment: Vec::new(),
        input: None,
        limits: ProgramLimits {
            stdout: DRIVER_OUTPUT_LIMIT_BYTES,
            stderr: DRIVER_OUTPUT_LIMIT_BYTES,
            time: None,
        },
        force_index_file: false,
        merge_stdout_into_stderr: false,
    };
    let failed = |detail: String| Error::MergeDriverFailed {
        driver: name.to_owned(),
        path: String::from_utf8_lossy(request.path).into_owned(),
        detail,
    };
    let result = run(repo, policy, program, checkpoint).and_then(|output| {
        let merged = || std::fs::read(files.ours.path()).map_err(io_failure);
        match output.status.code() {
            Some(0) => merged().map(DriverOutcome::Clean),
            Some(1..=CONFLICT_EXIT_CEILING) => merged().map(DriverOutcome::Conflict),
            Some(code) => Err(failed(format!("exit code {code}"))),
            None => Err(failed(DRIVER_KILLED_DETAIL.to_owned())),
        }
    });
    files.remove();
    result
}
