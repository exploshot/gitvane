use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use git2::{ObjectFormat, Oid, Repository};
use shared_errors::Error;
use shared_types::{BundleCreateRequest, BundleFetchRequest, BundleHead, BundleReport};

use crate::GitEnvironmentPolicy;
use crate::bundle_file::{self, BundleHeader};
use crate::purge_repack::{Walker, is_partial_clone, shallow_boundaries};
use crate::ref_transaction::transaction;
use crate::repository::{git_err, open_repository};

const OPERATION: &str = "bundle";
const BUNDLE_FETCH_MESSAGE: &str = "bundle: fetch";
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
    let header = bundle_file::read_header(&file, &request.file)?;
    Ok(BundleReport { file: request.file.clone(), heads: header_to_heads(&header, &request.file)? })
}

pub fn bundle_verify(repo_path: &str, file: &str) -> Result<BundleReport, Error> {
    let path = absolute_path(file)?;
    require_regular_file(&path, file)?;
    let repository = open_repository(repo_path)?;
    let header = bundle_file::read_header(&path, file)?;
    require_matching_object_format(&repository, &header, file)?;
    verify_prerequisites(&repository, &header, file)?;
    let scratch = tempfile::tempdir().map_err(|error| refused(file, error.to_string()))?;
    bundle_file::index_pack(&repository, &path, header.pack_offset, scratch.path(), file)?;
    Ok(BundleReport { file: file.to_owned(), heads: header_to_heads(&header, file)? })
}

pub fn bundle_fetch(
    repo_path: &str,
    request: &BundleFetchRequest,
    environment: GitEnvironmentPolicy,
) -> Result<BundleReport, Error> {
    let path = absolute_path(&request.file)?;
    let file = &request.file;
    require_regular_file(&path, file)?;
    require_arguments(&request.refspecs)?;
    request.refspecs.iter().try_for_each(|refspec| require_bundle_destination(refspec))?;
    let repository = open_repository(repo_path)?;
    let header = bundle_file::read_header(&path, file)?;
    require_matching_object_format(&repository, &header, file)?;
    verify_prerequisites(&repository, &header, file)?;
    let pack_directory = repository.path().join("objects").join("pack");
    bundle_file::index_pack(&repository, &path, header.pack_offset, &pack_directory, file)?;
    let odb = repository.odb().map_err(|error| git_err(OPERATION, error))?;
    odb.refresh().map_err(|error| git_err(OPERATION, error))?;
    let updates = resolve_refspec_updates(&header, &request.refspecs);
    if !updates.is_empty() {
        let tips: Vec<Oid> = updates.iter().map(|(_, oid)| *oid).collect();
        verify_reachable_from_tips(&repository, &tips, file)?;
        apply_ref_updates(&repository, &updates, environment)?;
    }
    Ok(BundleReport { file: file.clone(), heads: header_to_heads(&header, file)? })
}

fn header_to_heads(header: &BundleHeader, file: &str) -> Result<Vec<BundleHead>, Error> {
    let mut heads = Vec::with_capacity(header.heads.len());
    for (name_bytes, oid) in &header.heads {
        let name = std::str::from_utf8(name_bytes).map_err(|_| refused(file, MALFORMED_HEAD))?;
        heads.push(BundleHead { ref_name: name.to_owned(), oid: oid.to_string() });
    }
    Ok(heads)
}

fn require_matching_object_format(
    repo: &Repository,
    header: &BundleHeader,
    file: &str,
) -> Result<(), Error> {
    let repo_sha256 = repo.object_format() == ObjectFormat::Sha256;
    if repo_sha256 == header.sha256 {
        Ok(())
    } else {
        Err(refused(file, "bundle object format does not match the repository"))
    }
}

fn verify_prerequisites(repo: &Repository, header: &BundleHeader, file: &str) -> Result<(), Error> {
    let odb = repo.odb().map_err(|error| git_err(OPERATION, error))?;
    for oid in &header.prerequisites {
        if !odb.exists(*oid) {
            return Err(refused(file, format!("missing prerequisite {oid}")));
        }
    }
    Ok(())
}

fn verify_reachable_from_tips(repo: &Repository, tips: &[Oid], file: &str) -> Result<(), Error> {
    let wrap = |error: Error| refused(file, error.to_string());
    let shallow = shallow_boundaries(repo).map_err(wrap)?;
    let partial_clone = is_partial_clone(repo).map_err(wrap)?;
    let mut walker = Walker::with_partial_clone(repo, shallow, partial_clone);
    for tip in tips {
        walker.enqueue(*tip).map_err(wrap)?;
    }
    walker.drain(&|| Ok(())).map_err(wrap)
}

fn strip_force(refspec: &str) -> &str {
    refspec.strip_prefix(FORCE_PREFIX).unwrap_or(refspec)
}

fn expand_refspec(
    bundle_name: &str,
    source_pattern: &str,
    destination_pattern: &str,
) -> Option<String> {
    match (source_pattern.strip_suffix('*'), destination_pattern.strip_suffix('*')) {
        (Some(source_prefix), Some(destination_prefix)) => bundle_name
            .strip_prefix(source_prefix)
            .map(|suffix| format!("{destination_prefix}{suffix}")),
        (None, None) => (bundle_name == source_pattern).then(|| destination_pattern.to_owned()),
        _ => None,
    }
}

fn resolve_refspec_updates(header: &BundleHeader, refspecs: &[String]) -> Vec<(String, Oid)> {
    let effective: Vec<&str> = if refspecs.is_empty() {
        vec![DEFAULT_REFSPEC]
    } else {
        refspecs.iter().map(String::as_str).collect()
    };
    let mut updates: BTreeMap<String, Oid> = BTreeMap::new();
    for refspec in effective {
        let refspec = strip_force(refspec);
        let Some((source, destination)) = refspec.split_once(REFSPEC_SEPARATOR) else { continue };
        for (name_bytes, oid) in &header.heads {
            let Ok(name) = std::str::from_utf8(name_bytes) else { continue };
            if let Some(destination_name) = expand_refspec(name, source, destination) {
                updates.insert(destination_name, *oid);
            }
        }
    }
    updates.into_iter().collect()
}

fn apply_ref_updates(
    repo: &Repository,
    updates: &[(String, Oid)],
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let mut txn = transaction(repo, environment, OPERATION)?;
    for (name, oid) in updates {
        txn.lock_ref(name)?;
        txn.set_target(name, *oid, None, BUNDLE_FETCH_MESSAGE)?;
    }
    txn.finish()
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
