use std::collections::BTreeMap;
use std::fs;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use git2::{ObjectFormat, ObjectType, Odb, Oid, Reference, Repository};
use shared_errors::Error;
use shared_types::{BundleCreateRequest, BundleFetchRequest, BundleHead, BundleReport};
use tempfile::TempPath;

use crate::GitEnvironmentPolicy;
use crate::bundle_file::{
    self, BundleHeader, head_target, parse_bundle_oid, peeled_commit, refusal, refused,
    selected_commits, tag_chain,
};
use crate::purge_repack::{Walker, is_partial_clone, sync_path};
use crate::ref_transaction::{RefTransaction, transaction};
use crate::remotes::excluded_by_refspecs;
use crate::repository::{git_err, open_repository};

const OPERATION: &str = "bundle";
const BUNDLE_FETCH_MESSAGE: &str = "bundle: fetch";
const FORCE_PREFIX: char = '+';
const REFSPEC_SEPARATOR: char = ':';
const DESTINATION_PREFIX: &str = "refs/remotes/bundle/";
const DESTINATION_ESCAPE: &str = "..";
const DEFAULT_REFSPEC: &str = "refs/heads/*:refs/remotes/bundle/*";
const NEGATIVE_PREFIX: char = '^';
const WILDCARD: char = '*';
const QUARANTINE_PREFIX: &str = "tmp_objdir-bundle-";
const ALTERNATE_OF_QUARANTINE: &str = "..\n";
const REFS_PER_TRANSACTION: usize = 128;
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
    let header = bundle_file::create(&repository, request, &file)?;
    Ok(report(&request.file, header))
}

pub fn bundle_verify(repo_path: &str, file: &str) -> Result<BundleReport, Error> {
    let path = absolute_path(file)?;
    require_regular_file(&path, file)?;
    let repository = open_repository(repo_path)?;
    let header = bundle_file::read_header(&path, file)?;
    verify_header(&repository, &header, file)?;
    Ok(report(file, header))
}

pub fn bundle_fetch(
    repo_path: &str,
    request: &BundleFetchRequest,
    environment: GitEnvironmentPolicy,
) -> Result<BundleReport, Error> {
    let path = absolute_path(&request.file)?;
    let file = request.file.as_str();
    require_regular_file(&path, file)?;
    require_arguments(&request.refspecs)?;
    request.refspecs.iter().try_for_each(|refspec| require_bundle_destination(refspec))?;
    let repository = open_repository(repo_path)?;
    let header = bundle_file::read_header(&path, file)?;
    verify_header(&repository, &header, file)?;
    let updates = resolve_refspec_updates(&header, &request.refspecs, file)?;

    let objects = repository.commondir().join("objects");
    let quarantine = quarantine_in(&objects).map_err(|error| refused(file, error.to_string()))?;
    let quarantine_pack = quarantine.path().join("pack");
    let name =
        bundle_file::index_pack(&repository, &path, header.pack_offset, &quarantine_pack, file)
            .map_err(|error| refusal(file, error))?;
    let incoming =
        Repository::open(repository.path()).map_err(|error| git_err(OPERATION, error))?;
    let odb = Odb::open_ext(quarantine.path(), repository.object_format())
        .map_err(|error| git_err(OPERATION, error))?;
    incoming.set_odb(&odb).map_err(|error| git_err(OPERATION, error))?;
    let tips: Vec<Oid> = header
        .heads
        .iter()
        .map(|(_, oid)| *oid)
        .chain(updates.iter().map(|update| update.oid))
        .collect();
    verify_connected(&incoming, &tips).map_err(|error| refusal(file, error))?;
    let mut pending = Vec::new();
    for update in updates {
        if moves_reference(&incoming, &update, file)? {
            pending.push(update);
        }
    }

    let mut installed = install_pack(&quarantine_pack, &objects.join("pack"), &name)
        .map_err(|error| refused(file, error.to_string()))?;
    sync_path(&objects.join("pack")).map_err(|error| refusal(file, error))?;
    for updates in pending.chunks(REFS_PER_TRANSACTION) {
        let refs = prepare_updates(&repository, &incoming, updates, environment, file)?;
        if let Err(error) = keep_files(std::mem::take(&mut installed), file) {
            return Err(refs.abort(error));
        }
        refs.finish()?;
    }
    keep_files(installed, file)?;
    Ok(report(file, header))
}

fn report(file: &str, header: BundleHeader) -> BundleReport {
    let heads = header
        .heads
        .into_iter()
        .map(|(ref_name, oid)| BundleHead { ref_name, oid: oid.to_string() })
        .collect();
    BundleReport { file: file.to_owned(), heads }
}

fn verify_header(repo: &Repository, header: &BundleHeader, file: &str) -> Result<(), Error> {
    require_matching_object_format(repo, header, file)?;
    for oid in &header.prerequisites {
        repo.find_commit(*oid)
            .map_err(|error| refused(file, format!("missing prerequisite {oid}: {error}")))?;
    }
    verify_connected(repo, &header.prerequisites).map_err(|error| refusal(file, error))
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

fn reference_tips(repo: &Repository) -> Result<Vec<Oid>, Error> {
    let mut tips: Vec<Oid> = head_target(repo)?.into_iter().collect();
    for reference in repo.references().map_err(|error| git_err(OPERATION, error))? {
        tips.extend(reference.map_err(|error| git_err(OPERATION, error))?.target());
    }
    tips.sort_unstable();
    tips.dedup();
    Ok(tips)
}

fn verify_connected(repo: &Repository, tips: &[Oid]) -> Result<(), Error> {
    if tips.is_empty() {
        return Ok(());
    }
    let commits = selected_commits(repo, tips, &reference_tips(repo)?)?;
    let mut walker = Walker::with_partial_clone(repo, commits.clone(), is_partial_clone(repo)?);
    for oid in &commits {
        walker.enqueue(*oid)?;
    }
    for tip in tips {
        let (_, target) = tag_chain(repo, *tip)?;
        if target.kind() != Some(ObjectType::Commit) {
            walker.enqueue(target.id())?;
        }
    }
    walker.drain(&|| Ok(()))
}

struct RefUpdate {
    source: String,
    name: String,
    oid: Oid,
    force: bool,
}

fn resolve_source(header: &BundleHeader, source: &str, file: &str) -> Result<(String, Oid), Error> {
    for candidate in [
        source.to_owned(),
        format!("refs/{source}"),
        format!("refs/tags/{source}"),
        format!("refs/heads/{source}"),
        format!("refs/remotes/{source}"),
        format!("refs/remotes/{source}/HEAD"),
    ] {
        if let Some((_, oid)) = header.heads.iter().find(|(name, _)| *name == candidate) {
            return Ok((candidate, *oid));
        }
    }
    match parse_bundle_oid(source, header.sha256, file) {
        Ok(oid) => Ok((source.to_owned(), oid)),
        Err(_) => Err(refused(file, format!("bundle has no source {source}"))),
    }
}

fn expand_pattern(name: &str, source: &str, destination: &str) -> Option<String> {
    let (source_prefix, source_suffix) = source.split_once(WILDCARD)?;
    let (prefix, suffix) = destination.split_once(WILDCARD)?;
    let matched = name.strip_prefix(source_prefix)?.strip_suffix(source_suffix)?;
    Some(format!("{prefix}{matched}{suffix}"))
}

fn resolve_refspec_updates(
    header: &BundleHeader,
    refspecs: &[String],
    file: &str,
) -> Result<Vec<RefUpdate>, Error> {
    let force = refspecs.is_empty();
    let default = [DEFAULT_REFSPEC.to_owned()];
    let refspecs: &[String] = if force { &default } else { refspecs };
    let wildcards = |pattern: &str| pattern.matches(WILDCARD).count();
    let mut found = Vec::new();
    for refspec in refspecs {
        let (source, destination) = match refspec.split_once(REFSPEC_SEPARATOR) {
            Some((source, destination)) => (source, Some(destination)),
            None => (refspec.as_str(), None),
        };
        let is_negative = source.starts_with(NEGATIVE_PREFIX);
        match (wildcards(source), destination) {
            (0 | 1, None) if is_negative => {}
            (0, None) => {
                resolve_source(header, source, file)?;
            }
            (0, Some(destination)) if !is_negative && wildcards(destination) == 0 => {
                let (source, oid) = resolve_source(header, source, file)?;
                found.push(RefUpdate { source, name: destination.to_owned(), oid, force });
            }
            (1, Some(destination)) if !is_negative && wildcards(destination) == 1 => {
                found.extend(header.heads.iter().filter_map(|(head, oid)| {
                    let name = expand_pattern(head, source, destination)?;
                    Some(RefUpdate { source: head.clone(), name, oid: *oid, force })
                }));
            }
            _ => return Err(refused(file, format!("invalid refspec {refspec}"))),
        }
    }
    found.retain(|update| !excluded_by_refspecs(refspecs, &update.source));
    let mut updates: BTreeMap<String, RefUpdate> = BTreeMap::new();
    for update in found {
        if !Reference::is_valid_name(&update.name) {
            return Err(refused(file, format!("invalid destination {}", update.name)));
        }
        if let Some(other) = updates.get(&update.name)
            && other.source != update.source
        {
            return Err(refused(
                file,
                format!("{} and {} both go to {}", other.source, update.source, update.name),
            ));
        }
        updates.insert(update.name.clone(), update);
    }
    Ok(updates.into_values().collect())
}

fn moves_reference(repo: &Repository, update: &RefUpdate, file: &str) -> Result<bool, Error> {
    let reference = match repo.find_reference(&update.name) {
        Ok(reference) => reference,
        Err(error) if error.code() == git2::ErrorCode::NotFound => return Ok(true),
        Err(error) => return Err(git_err(OPERATION, error)),
    };
    let current = reference
        .target()
        .ok_or_else(|| refused(file, format!("destination {} is symbolic", update.name)))?;
    if current == update.oid {
        return Ok(false);
    }
    if update.force {
        return Ok(true);
    }
    if let (Some(old), Some(new)) =
        (peeled_commit(repo, current)?, peeled_commit(repo, update.oid)?)
        && old != new
        && !repo.graph_descendant_of(new, old).map_err(|error| git_err(OPERATION, error))?
    {
        return Err(refused(file, format!("non-fast-forward update of {}", update.name)));
    }
    Ok(true)
}

fn prepare_updates<'repo>(
    repo: &'repo Repository,
    incoming: &Repository,
    updates: &[RefUpdate],
    environment: GitEnvironmentPolicy,
    file: &str,
) -> Result<RefTransaction<'repo>, Error> {
    let mut refs = transaction(repo, environment, OPERATION)?;
    for update in updates {
        refs.lock_ref(&update.name)?;
        moves_reference(incoming, update, file)?;
        refs.set_target(&update.name, update.oid, None, BUNDLE_FETCH_MESSAGE)?;
    }
    refs.prepare()
}

fn quarantine_in(objects: &Path) -> std::io::Result<tempfile::TempDir> {
    let quarantine = tempfile::Builder::new().prefix(QUARANTINE_PREFIX).tempdir_in(objects)?;
    let info = quarantine.path().join("info");
    fs::create_dir(&info)?;
    fs::write(info.join("alternates"), ALTERNATE_OF_QUARANTINE)?;
    Ok(quarantine)
}

fn install_pack(source: &Path, directory: &Path, name: &str) -> std::io::Result<Vec<TempPath>> {
    fs::create_dir_all(directory)?;
    let mut installed = Vec::new();
    for extension in ["pack", "idx"] {
        let file_name = format!("pack-{name}.{extension}");
        let destination = directory.join(&file_name);
        if !destination.try_exists()? {
            fs::rename(source.join(file_name), &destination)?;
            installed.push(TempPath::try_from_path(destination)?);
        }
    }
    Ok(installed)
}

fn keep_files(files: Vec<TempPath>, file: &str) -> Result<(), Error> {
    for path in files {
        path.keep().map_err(|error| refused(file, error.to_string()))?;
    }
    Ok(())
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
