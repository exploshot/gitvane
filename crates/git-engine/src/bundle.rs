use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use git2::{AutotagOption, Direction, FetchOptions, Remote, Repository};
use shared_errors::Error;
use shared_types::{BundleCreateRequest, BundleFetchRequest, BundleHead, BundleReport};

use crate::bundle_file;
use crate::repository::open_repository;

const FORCE_PREFIX: char = '+';
const REFSPEC_SEPARATOR: char = ':';
const DESTINATION_PREFIX: &str = "refs/remotes/bundle/";
const DESTINATION_ESCAPE: &str = "..";
const DEFAULT_REFSPEC: &str = "+refs/heads/*:refs/remotes/bundle/*";
const MAX_ARGUMENT_BYTES: usize = 4096;
const MAX_ARGUMENTS: usize = 256;
const PATH_NOT_ABSOLUTE: &str = "bundle path must be absolute";
const PATH_TRAVERSAL: &str = "bundle path must not contain parent components";
const PATH_INVALID: &str = "bundle path contains a NUL byte";
const ARGUMENT_INVALID: &str =
    "revision or refspec must be non-empty, free of control characters and must not start with '-'";
const REVISION_FLAG_INVALID: &str = "revision must be non-empty, free of control characters, and any '-' prefixed revision must be one of --all, --branches[=pattern], --tags[=pattern], --remotes[=pattern]";
const REVISION_FLAGS: [&str; 4] = ["--all", "--branches", "--tags", "--remotes"];
const FORCE_REFSPEC: &str = "refspecs must not force-update; drop the leading '+'";
const EMPTY_SOURCE: &str = "refspec source must not be empty";
const ARGUMENT_COUNT: &str = "too many revisions or refspecs";
const NO_REVISIONS: &str = "pass at least one revision range or all";
const ALREADY_EXISTS: &str = "bundle file already exists";
const PARENT_MISSING: &str = "bundle directory does not exist";
const NOT_A_FILE: &str = "bundle path is not a regular file";
const MALFORMED_HEAD: &str = "bundle lists a malformed head";

pub fn bundle_create(
    repo_path: &str,
    request: &BundleCreateRequest,
) -> Result<BundleReport, Error> {
    let file = absolute_path(&request.file)?;
    if request.revisions.is_empty() && !request.all {
        return Err(Error::Validation { reason: NO_REVISIONS.to_owned() });
    }
    require_revision_arguments(&request.revisions)?;
    require_absent_file(&file, &request.file)?;
    let repository = open_repository(repo_path)?;
    bundle_file::create(&repository, request, &file)?;
    read_back(&repository, &file, &request.file)
}

pub fn bundle_verify(repo_path: &str, file: &str) -> Result<BundleReport, Error> {
    let path = absolute_path(file)?;
    require_regular_file(&path, file)?;
    let repository = open_repository(repo_path)?;
    read_back(&repository, &path, file)
}

pub fn bundle_fetch(repo_path: &str, request: &BundleFetchRequest) -> Result<BundleReport, Error> {
    let path = absolute_path(&request.file)?;
    require_regular_file(&path, &request.file)?;
    require_arguments(&request.refspecs)?;
    request.refspecs.iter().try_for_each(|refspec| require_bundle_destination(refspec))?;
    let repository = open_repository(repo_path)?;
    read_back(&repository, &path, &request.file)?;
    let url = bundle_url(&path, &request.file)?;
    let mut remote = repository
        .remote_anonymous(url)
        .map_err(|error| refused(&request.file, error.to_string()))?;
    let refspecs: Vec<&str> = if request.refspecs.is_empty() {
        vec![DEFAULT_REFSPEC]
    } else {
        request.refspecs.iter().map(String::as_str).collect()
    };
    let mut options = FetchOptions::new();
    options.download_tags(AutotagOption::None);
    options.update_fetchhead(false);
    remote
        .fetch(&refspecs, Some(&mut options), None)
        .map_err(|error| refused(&request.file, error.to_string()))?;
    read_back(&repository, &path, &request.file)
}

fn bundle_url<'path>(path: &'path Path, file: &str) -> Result<&'path str, Error> {
    path.to_str().ok_or_else(|| refused(file, PATH_INVALID))
}

fn read_back(repository: &Repository, path: &Path, file: &str) -> Result<BundleReport, Error> {
    let url = bundle_url(path, file)?;
    let mut remote =
        repository.remote_anonymous(url).map_err(|error| refused(file, error.to_string()))?;
    remote.connect(Direction::Fetch).map_err(|error| refused(file, error.to_string()))?;
    let heads = collect_heads(&remote, file);
    let disconnect = remote.disconnect();
    let heads = heads?;
    disconnect.map_err(|error| refused(file, error.to_string()))?;
    Ok(BundleReport { file: file.to_owned(), heads })
}

fn collect_heads(remote: &Remote<'_>, file: &str) -> Result<Vec<BundleHead>, Error> {
    let advertised = remote.list().map_err(|error| refused(file, error.to_string()))?;
    let mut heads = Vec::with_capacity(advertised.len());
    for head in advertised {
        let Some(name_bytes) = head.name_bytes() else { continue };
        let name = std::str::from_utf8(name_bytes).map_err(|_| refused(file, MALFORMED_HEAD))?;
        heads.push(BundleHead { ref_name: name.to_owned(), oid: head.oid().to_string() });
    }
    Ok(heads)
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

fn is_allowed_revision_flag(argument: &str) -> bool {
    REVISION_FLAGS.iter().any(|flag| {
        argument == *flag || argument.strip_prefix(flag).is_some_and(|rest| rest.starts_with('='))
    })
}

fn require_revision_arguments(arguments: &[String]) -> Result<(), Error> {
    if arguments.len() > MAX_ARGUMENTS {
        return Err(Error::Validation { reason: ARGUMENT_COUNT.to_owned() });
    }
    let valid = arguments.iter().all(|argument| {
        !argument.is_empty()
            && argument.len() <= MAX_ARGUMENT_BYTES
            && !argument.chars().any(char::is_control)
            && (!argument.starts_with('-') || is_allowed_revision_flag(argument))
    });
    if valid { Ok(()) } else { Err(Error::Validation { reason: REVISION_FLAG_INVALID.to_owned() }) }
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

fn refused(file: &str, detail: impl Into<String>) -> Error {
    Error::BundleRefused { file: file.to_owned(), detail: detail.into() }
}

fn require_absent_file(path: &Path, file: &str) -> Result<(), Error> {
    match fs::symlink_metadata(path) {
        Ok(_) => return Err(refused(file, ALREADY_EXISTS)),
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(refused(file, error.to_string())),
    }
    match path.parent().map(fs::metadata) {
        Some(Ok(metadata)) if metadata.is_dir() => Ok(()),
        Some(Err(error)) if error.kind() != ErrorKind::NotFound => {
            Err(refused(file, error.to_string()))
        }
        _ => Err(refused(file, PARENT_MISSING)),
    }
}

fn require_regular_file(path: &Path, file: &str) -> Result<(), Error> {
    let metadata = fs::metadata(path).map_err(|error| refused(file, error.to_string()))?;
    if metadata.is_file() { Ok(()) } else { Err(refused(file, NOT_A_FILE)) }
}
