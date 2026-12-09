use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use shared_errors::Error;
use shared_types::{BundleCreateRequest, BundleFetchRequest, BundleHead, BundleReport};

use crate::git_environment::{
    GitEnvironmentPolicy, capture_capped_output, select_repository_location_with_optional_worktree,
};
use crate::repository::open_repository;
use crate::validation::validated_oid;

const BUNDLE_CREATE: &str = "bundle_create";
const BUNDLE_VERIFY: &str = "bundle_verify";
const BUNDLE_FETCH: &str = "bundle_fetch";
const BUNDLE_LIST_HEADS: &str = "bundle_list_heads";
const GIT_PROGRAM: &str = "git";
const GIT_BUNDLE: &str = "bundle";
const GIT_CREATE: &str = "create";
const GIT_VERIFY: &str = "verify";
const GIT_LIST_HEADS: &str = "list-heads";
const GIT_FETCH: &str = "fetch";
const GIT_ALL: &str = "--all";
const GIT_QUIET: &str = "--quiet";
const GIT_NO_RECURSE_SUBMODULES: &str = "--no-recurse-submodules";
const GIT_NO_WRITE_FETCH_HEAD: &str = "--no-write-fetch-head";
const GIT_NO_TAGS: &str = "--no-tags";
const GIT_CONFIG_FLAG: &str = "-c";
const GIT_NO_AUTO_MAINTENANCE: &str = "maintenance.auto=false";
const FORCE_PREFIX: char = '+';
const REFSPEC_SEPARATOR: char = ':';
const DESTINATION_PREFIX: &str = "refs/remotes/bundle/";
const DESTINATION_ESCAPE: &str = "..";
const END_OF_OPTIONS: &str = "--";
const DEFAULT_REFSPEC: &str = "+refs/heads/*:refs/remotes/bundle/*";
const HEAD_FIELD_SEPARATOR: char = ' ';
const MAX_HEADS_BYTES: usize = 8 * 1024 * 1024;
const MAX_ERROR_BYTES: usize = 16 * 1024;
const MAX_ERROR_CHARS: usize = 4096;
const MAX_ARGUMENT_BYTES: usize = 4096;
const MAX_ARGUMENTS: usize = 256;
const PATH_NOT_ABSOLUTE: &str = "bundle path must be absolute";
const PATH_TRAVERSAL: &str = "bundle path must not contain parent components";
const PATH_INVALID: &str = "bundle path contains a NUL byte";
const ARGUMENT_INVALID: &str =
    "revision or refspec must be non-empty, free of control characters and must not start with '-'";
const HOST_PATH_REFUSED: &str =
    "bundle files are read and written only by the invoking local caller, not a host runtime";
const FORCE_REFSPEC: &str = "refspecs must not force-update; drop the leading '+'";
const EMPTY_SOURCE: &str = "refspec source must not be empty";
const ARGUMENT_COUNT: &str = "too many revisions or refspecs";
const NO_REVISIONS: &str = "pass at least one revision range or all";
const ALREADY_EXISTS: &str = "bundle file already exists";
const PARENT_MISSING: &str = "bundle directory does not exist";
const NOT_A_FILE: &str = "bundle path is not a regular file";
const GIT_FAILED: &str = "git exited without diagnostic output";
const MALFORMED_HEAD: &str = "bundle lists a malformed head";

pub fn bundle_create(
    repo_path: &str,
    request: &BundleCreateRequest,
    environment: GitEnvironmentPolicy,
) -> Result<BundleReport, Error> {
    require_local_caller(&request.file, environment)?;
    let file = absolute_path(&request.file)?;
    if request.revisions.is_empty() && !request.all {
        return Err(Error::Validation { reason: NO_REVISIONS.to_owned() });
    }
    require_arguments(&request.revisions)?;
    require_absent_file(&file, &request.file)?;
    let repository = open_repository(repo_path)?;
    let mut command = git_command(&repository, environment)?;
    command.arg(GIT_BUNDLE).arg(GIT_CREATE).arg(GIT_QUIET).arg(&file);
    if request.all {
        command.arg(GIT_ALL);
    }
    command.args(&request.revisions);
    run(&mut command, BUNDLE_CREATE, &request.file)?;
    list_heads(&repository, &file, &request.file, environment)
}

pub fn bundle_verify(
    repo_path: &str,
    file: &str,
    environment: GitEnvironmentPolicy,
) -> Result<BundleReport, Error> {
    require_local_caller(file, environment)?;
    let path = absolute_path(file)?;
    require_regular_file(&path, file)?;
    let repository = open_repository(repo_path)?;
    verify(&repository, &path, file, environment)?;
    list_heads(&repository, &path, file, environment)
}

pub fn bundle_fetch(
    repo_path: &str,
    request: &BundleFetchRequest,
    environment: GitEnvironmentPolicy,
) -> Result<BundleReport, Error> {
    require_local_caller(&request.file, environment)?;
    let path = absolute_path(&request.file)?;
    require_regular_file(&path, &request.file)?;
    require_arguments(&request.refspecs)?;
    request.refspecs.iter().try_for_each(|refspec| require_bundle_destination(refspec))?;
    let repository = open_repository(repo_path)?;
    verify(&repository, &path, &request.file, environment)?;
    let mut command = git_command(&repository, environment)?;
    command
        .arg(GIT_FETCH)
        .arg(GIT_NO_TAGS)
        .arg(GIT_QUIET)
        .arg(GIT_NO_RECURSE_SUBMODULES)
        .arg(GIT_NO_WRITE_FETCH_HEAD)
        .arg(END_OF_OPTIONS)
        .arg(&path);
    if request.refspecs.is_empty() {
        command.arg(DEFAULT_REFSPEC);
    }
    command.args(&request.refspecs);
    run(&mut command, BUNDLE_FETCH, &request.file)?;
    list_heads(&repository, &path, &request.file, environment)
}

fn verify(
    repository: &git2::Repository,
    path: &Path,
    file: &str,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let mut command = git_command(repository, environment)?;
    command.arg(GIT_BUNDLE).arg(GIT_VERIFY).arg(GIT_QUIET).arg(path);
    run(&mut command, BUNDLE_VERIFY, file).map(drop)
}

fn require_local_caller(file: &str, environment: GitEnvironmentPolicy) -> Result<(), Error> {
    match environment {
        GitEnvironmentPolicy::HonourCaller => Ok(()),
        GitEnvironmentPolicy::ScrubInherited => Err(refused(file, HOST_PATH_REFUSED)),
    }
}

fn git_command(
    repository: &git2::Repository,
    environment: GitEnvironmentPolicy,
) -> Result<Command, Error> {
    let mut command = Command::new(GIT_PROGRAM);
    select_repository_location_with_optional_worktree(&mut command, repository, environment)?;
    command.arg(GIT_CONFIG_FLAG).arg(GIT_NO_AUTO_MAINTENANCE);
    Ok(command)
}

fn run(command: &mut Command, operation: &'static str, file: &str) -> Result<Vec<u8>, Error> {
    let output = capture_capped_output(command, operation, Some(MAX_HEADS_BYTES), MAX_ERROR_BYTES)?;
    if output.status.success() {
        return Ok(output.stdout);
    }
    let detail: String =
        String::from_utf8_lossy(&output.stderr).trim().chars().take(MAX_ERROR_CHARS).collect();
    Err(Error::BundleRefused {
        file: file.to_owned(),
        detail: if detail.is_empty() { GIT_FAILED.to_owned() } else { detail },
    })
}

fn list_heads(
    repository: &git2::Repository,
    path: &Path,
    file: &str,
    environment: GitEnvironmentPolicy,
) -> Result<BundleReport, Error> {
    let mut command = git_command(repository, environment)?;
    command.arg(GIT_BUNDLE).arg(GIT_LIST_HEADS).arg(path);
    let stdout = run(&mut command, BUNDLE_LIST_HEADS, file)?;
    let text = String::from_utf8(stdout).map_err(|_| refused(file, MALFORMED_HEAD))?;
    let heads = text
        .lines()
        .map(|line| {
            let (oid, ref_name) = line
                .split_once(HEAD_FIELD_SEPARATOR)
                .ok_or_else(|| refused(file, MALFORMED_HEAD))?;
            let oid = validated_oid(oid).map_err(|_| refused(file, MALFORMED_HEAD))?;
            Ok(BundleHead { ref_name: ref_name.to_owned(), oid: oid.to_string() })
        })
        .collect::<Result<Vec<_>, Error>>()?;
    Ok(BundleReport { file: file.to_owned(), heads })
}

fn absolute_path(file: &str) -> Result<PathBuf, Error> {
    let invalid = |reason: &str| Error::Validation { reason: reason.to_owned() };
    if file.contains('\0') {
        return Err(invalid(PATH_INVALID));
    }
    let path = PathBuf::from(file);
    if !path.is_absolute() {
        return Err(invalid(PATH_NOT_ABSOLUTE));
    }
    if path.components().any(|component| component == Component::ParentDir) {
        return Err(invalid(PATH_TRAVERSAL));
    }
    Ok(path)
}

fn require_arguments(arguments: &[String]) -> Result<(), Error> {
    if arguments.len() > MAX_ARGUMENTS {
        return Err(Error::Validation { reason: ARGUMENT_COUNT.to_owned() });
    }
    let valid = arguments.iter().all(|argument| {
        !argument.is_empty()
            && argument.len() <= MAX_ARGUMENT_BYTES
            && !argument.starts_with('-')
            && !argument.chars().any(char::is_control)
    });
    if valid { Ok(()) } else { Err(Error::Validation { reason: ARGUMENT_INVALID.to_owned() }) }
}

fn require_bundle_destination(refspec: &str) -> Result<(), Error> {
    if refspec.starts_with(FORCE_PREFIX) {
        return Err(Error::Validation { reason: FORCE_REFSPEC.to_owned() });
    }
    let Some((source, destination)) = refspec.split_once(REFSPEC_SEPARATOR) else {
        return Ok(());
    };
    if source.is_empty() {
        return Err(Error::Validation { reason: EMPTY_SOURCE.to_owned() });
    }
    if destination.starts_with(DESTINATION_PREFIX) && !destination.contains(DESTINATION_ESCAPE) {
        return Ok(());
    }
    Err(Error::BundleDestinationRefused { destination: destination.to_owned() })
}

fn refused(file: &str, detail: &str) -> Error {
    Error::BundleRefused { file: file.to_owned(), detail: detail.to_owned() }
}

fn require_absent_file(path: &Path, file: &str) -> Result<(), Error> {
    match fs::symlink_metadata(path) {
        Ok(_) => return Err(refused(file, ALREADY_EXISTS)),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(refused(file, &error.to_string())),
    }
    match path.parent().map(fs::metadata) {
        Some(Ok(metadata)) if metadata.is_dir() => Ok(()),
        Some(Err(error)) if error.kind() != ErrorKind::NotFound => {
            Err(refused(file, &error.to_string()))
        }
        _ => Err(refused(file, PARENT_MISSING)),
    }
}

fn require_regular_file(path: &Path, file: &str) -> Result<(), Error> {
    let metadata = fs::metadata(path).map_err(|error| refused(file, &error.to_string()))?;
    if metadata.is_file() { Ok(()) } else { Err(refused(file, NOT_A_FILE)) }
}
