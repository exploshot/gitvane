use std::str;

use git2::{Commit, ErrorCode, ObjectType, Oid, Reference, Repository, Signature, Time};
use serde::{Deserialize, Serialize};
use shared_errors::Error;

use crate::{
    remote_guard::sanitized_rejected_ref_name,
    repository::{git_err, open_repository},
    validation::validated_oid,
};

pub const LOCAL_PULL_REQUEST_REF_PREFIX: &str = "refs/local-prs/";
pub const MAX_LOCAL_PULL_REQUEST_ID_BYTES: usize = 64;
pub const MAX_LOCAL_PULL_REQUEST_TITLE_BYTES: usize = 1024;
pub const MAX_LOCAL_PULL_REQUESTS: usize = 1024;
pub const MAX_LOCAL_PR_MANIFEST_BYTES: usize = 16 * 1024;
pub const MAX_LOCAL_PR_METADATA_TREE_BYTES: usize = 4 * 1024;
pub const MAX_LOCAL_PR_METADATA_COMMIT_BYTES: usize = 16 * 1024;
pub const MAX_LOCAL_PR_METADATA_PARENTS: usize = 3;

const SCHEMA_VERSION: u32 = 1;
const MANIFEST_NAME: &str = "manifest.json";
const MANIFEST_MODE: i32 = 0o100644;
const INITIAL_REVISION: u64 = 0;
const METADATA_AUTHOR: &str = "GitVane";
const METADATA_EMAIL: &str = "local-pr@gitvane.invalid";
const METADATA_MESSAGE: &str = "GitVane Local PR metadata";
const REFLOG_MESSAGE: &str = "GitVane Local PR update";
const STATE_OPEN: &str = "open";
const STATE_MERGED: &str = "merged";
const OBJECT_METADATA_COMMIT: &str = "metadata commit";
const OBJECT_METADATA_TREE: &str = "metadata tree";
const OBJECT_MANIFEST: &str = "manifest blob";
const OBJECT_BASE: &str = "base commit";
const OBJECT_HEAD: &str = "head commit";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalPullRequestId(String);

impl LocalPullRequestId {
    pub fn parse(value: &str) -> Result<Self, Error> {
        if !valid_id(value) {
            return Err(Error::Validation {
                reason: "local pull request id is not canonical".to_string(),
            });
        }
        Ok(Self(value.to_string()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateLocalPullRequestRequest {
    pub id: LocalPullRequestId,
    pub title: String,
    pub base: String,
    pub head: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AdvanceLocalPullRequestHeadRequest {
    pub id: LocalPullRequestId,
    pub expected_revision_oid: String,
    pub head: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalPullRequestState {
    Open,
    Merged,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalPullRequest {
    pub id: LocalPullRequestId,
    pub title: String,
    pub state: LocalPullRequestState,
    pub base_oid: String,
    pub head_oid: String,
    pub revision: u64,
    pub revision_oid: String,
    pub merge_oid: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocalPullRequestCreateRefusal {
    AlreadyExists { observed_revision_oid: Option<String> },
    Busy,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CreateLocalPullRequestOutcome {
    Created(LocalPullRequest),
    Refused(LocalPullRequestCreateRefusal),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocalPullRequestCorruption {
    MalformedReference { reference: String },
    SymbolicReference { reference: String },
    MissingTarget { reference: String },
    MissingObject { object: &'static str },
    WrongObjectKind { object: &'static str },
    ObjectTooLarge { object: &'static str, size: usize, max: usize },
    InvalidTreeShape,
    InvalidManifest,
    UnsupportedSchema { version: u32 },
    UnsupportedState,
    BrokenParentLayout,
    MissingComparisonCommit { object: &'static str },
    InconsistentId,
    InconsistentPredecessor,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocalPullRequestReadRefusal {
    NamespaceLimit { observed_at_least: usize, max: usize },
    Corrupt(LocalPullRequestCorruption),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenLocalPullRequestOutcome {
    Found(LocalPullRequest),
    Missing,
    Refused(LocalPullRequestReadRefusal),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListLocalPullRequestsOutcome {
    Listed(Vec<LocalPullRequest>),
    Refused(LocalPullRequestReadRefusal),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocalPullRequestAdvanceRefusal {
    Changed { expected_revision_oid: String, observed_revision_oid: Option<String> },
    Busy,
    Missing,
    RevisionExhausted,
    Corrupt(LocalPullRequestCorruption),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdvanceLocalPullRequestHeadOutcome {
    Advanced(LocalPullRequest),
    Refused(LocalPullRequestAdvanceRefusal),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema_version: u32,
    id: String,
    title: String,
    state: String,
    base_oid: String,
    head_oid: String,
    revision: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    merge_oid: Option<String>,
}

pub(crate) enum LocalPullRequestForMerge {
    Found(LocalPullRequest),
    Missing,
    Corrupt(LocalPullRequestCorruption),
}

pub(crate) enum MarkLocalPullRequestMergedOutcome {
    Marked,
    Changed,
    Busy,
    Missing,
    RevisionExhausted,
}

struct MetadataRevision {
    manifest: Manifest,
    oid: Oid,
    base_oid: Oid,
}

enum ReadFailure {
    Unexpected(Error),
    Corrupt(LocalPullRequestCorruption),
}

pub fn create_local_pull_request(
    repo_path: &str,
    request: &CreateLocalPullRequestRequest,
) -> Result<CreateLocalPullRequestOutcome, Error> {
    validate_title(&request.title)?;
    let repository = open_repository(repo_path)?;
    let base = resolve_input_commit(&repository, &request.base, OBJECT_BASE)?;
    let head = resolve_input_commit(&repository, &request.head, OBJECT_HEAD)?;
    let manifest = Manifest {
        schema_version: SCHEMA_VERSION,
        id: request.id.as_str().to_string(),
        title: request.title.clone(),
        state: STATE_OPEN.to_string(),
        base_oid: base.id().to_string(),
        head_oid: head.id().to_string(),
        revision: INITIAL_REVISION,
        merge_oid: None,
    };
    let parent_oids = unique_oids(&[base.id(), head.id()]);
    let metadata_oid = write_metadata_commit(&repository, &manifest, &parent_oids)?;
    let ref_name = ref_name(&request.id);
    let reference_result =
        repository.reference(&ref_name, metadata_oid, false, REFLOG_MESSAGE).map(|_| ());
    match reference_result {
        Ok(_) => Ok(CreateLocalPullRequestOutcome::Created(record(&manifest, metadata_oid)?)),
        Err(error) if error.code() == ErrorCode::Exists => Ok(
            CreateLocalPullRequestOutcome::Refused(LocalPullRequestCreateRefusal::AlreadyExists {
                observed_revision_oid: observed_ref_oid(&repository, &ref_name)?,
            }),
        ),
        Err(error) if error.code() == ErrorCode::Locked => {
            Ok(CreateLocalPullRequestOutcome::Refused(LocalPullRequestCreateRefusal::Busy))
        }
        Err(error) => Err(git_err("create_local_pull_request_ref", error)),
    }
}

pub fn open_local_pull_request(
    repo_path: &str,
    id: &LocalPullRequestId,
) -> Result<OpenLocalPullRequestOutcome, Error> {
    let repository = open_repository(repo_path)?;
    let name = ref_name(id);
    let reference = match repository.find_reference(&name) {
        Ok(reference) => reference,
        Err(error) if error.code() == ErrorCode::NotFound => {
            return Ok(OpenLocalPullRequestOutcome::Missing)
        }
        Err(error) => return Err(git_err("open_local_pull_request_ref", error)),
    };
    match read_reference(&repository, &reference, id) {
        Ok(found) => Ok(OpenLocalPullRequestOutcome::Found(found)),
        Err(ReadFailure::Corrupt(cause)) => {
            Ok(OpenLocalPullRequestOutcome::Refused(LocalPullRequestReadRefusal::Corrupt(cause)))
        }
        Err(ReadFailure::Unexpected(error)) => Err(error),
    }
}

pub fn list_local_pull_requests(repo_path: &str) -> Result<ListLocalPullRequestsOutcome, Error> {
    let repository = open_repository(repo_path)?;
    let references =
        repository.references().map_err(|error| git_err("list_local_pull_request_refs", error))?;
    let mut names = Vec::new();
    for reference in references {
        let reference = match reference {
            Ok(reference) => reference,
            Err(_) => {
                return Ok(corrupt_list(LocalPullRequestCorruption::MalformedReference {
                    reference: sanitized_rejected_ref_name(LOCAL_PULL_REQUEST_REF_PREFIX),
                }))
            }
        };
        let name = reference.name_bytes();
        if !name.starts_with(LOCAL_PULL_REQUEST_REF_PREFIX.as_bytes()) {
            continue;
        }
        names.push(name.to_vec());
        if names.len() > MAX_LOCAL_PULL_REQUESTS {
            return Ok(ListLocalPullRequestsOutcome::Refused(
                LocalPullRequestReadRefusal::NamespaceLimit {
                    observed_at_least: names.len(),
                    max: MAX_LOCAL_PULL_REQUESTS,
                },
            ));
        }
    }
    names.sort();
    let mut records = Vec::with_capacity(names.len());
    for raw_name in names {
        let name = match str::from_utf8(&raw_name) {
            Ok(name) => name,
            Err(_) => {
                return Ok(corrupt_list(LocalPullRequestCorruption::MalformedReference {
                    reference: sanitized_rejected_ref_name(&String::from_utf8_lossy(&raw_name)),
                }))
            }
        };
        let suffix = match name.strip_prefix(LOCAL_PULL_REQUEST_REF_PREFIX) {
            Some(suffix) => suffix,
            None => {
                return Ok(corrupt_list(LocalPullRequestCorruption::MalformedReference {
                    reference: sanitized_rejected_ref_name(name),
                }))
            }
        };
        if !valid_id(suffix) {
            return Ok(corrupt_list(LocalPullRequestCorruption::MalformedReference {
                reference: sanitized_rejected_ref_name(name),
            }));
        }
        let id = LocalPullRequestId(suffix.to_string());
        let reference = match repository.find_reference(name) {
            Ok(reference) => reference,
            Err(error) if error.code() == ErrorCode::NotFound => {
                return Ok(corrupt_list(LocalPullRequestCorruption::MissingTarget {
                    reference: sanitized_rejected_ref_name(name),
                }))
            }
            Err(error) => return Err(git_err("read_local_pull_request_ref", error)),
        };
        match read_reference(&repository, &reference, &id) {
            Ok(record) => records.push(record),
            Err(ReadFailure::Corrupt(cause)) => return Ok(corrupt_list(cause)),
            Err(ReadFailure::Unexpected(error)) => return Err(error),
        }
    }
    Ok(ListLocalPullRequestsOutcome::Listed(records))
}

pub fn advance_local_pull_request_head(
    repo_path: &str,
    request: &AdvanceLocalPullRequestHeadRequest,
) -> Result<AdvanceLocalPullRequestHeadOutcome, Error> {
    advance_local_pull_request_head_with_rendezvous(repo_path, request, || Ok(()))
}

fn advance_local_pull_request_head_with_rendezvous<F>(
    repo_path: &str,
    request: &AdvanceLocalPullRequestHeadRequest,
    rendezvous: F,
) -> Result<AdvanceLocalPullRequestHeadOutcome, Error>
where
    F: FnOnce() -> Result<(), Error>,
{
    let expected = canonical_expected_oid(&request.expected_revision_oid)?;
    let repository = open_repository(repo_path)?;
    let name = ref_name(&request.id);
    let observed = match repository.find_reference(&name) {
        Ok(reference) => {
            if reference.symbolic_target_bytes().is_some() {
                return Ok(AdvanceLocalPullRequestHeadOutcome::Refused(
                    LocalPullRequestAdvanceRefusal::Corrupt(
                        LocalPullRequestCorruption::SymbolicReference {
                            reference: sanitized_rejected_ref_name(&name),
                        },
                    ),
                ));
            }
            match reference.target() {
                Some(oid) => oid,
                None => {
                    return Ok(AdvanceLocalPullRequestHeadOutcome::Refused(
                        LocalPullRequestAdvanceRefusal::Corrupt(
                            LocalPullRequestCorruption::MissingTarget {
                                reference: sanitized_rejected_ref_name(&name),
                            },
                        ),
                    ))
                }
            }
        }
        Err(error) if error.code() == ErrorCode::NotFound => {
            return Ok(AdvanceLocalPullRequestHeadOutcome::Refused(
                LocalPullRequestAdvanceRefusal::Missing,
            ))
        }
        Err(error) => return Err(git_err("open_local_pull_request_ref", error)),
    };
    if observed != expected {
        return Ok(AdvanceLocalPullRequestHeadOutcome::Refused(
            LocalPullRequestAdvanceRefusal::Changed {
                expected_revision_oid: expected.to_string(),
                observed_revision_oid: Some(observed.to_string()),
            },
        ));
    }
    let current = match read_metadata_revision(&repository, expected, &request.id, true) {
        Ok(current) => current,
        Err(ReadFailure::Corrupt(cause)) => {
            return Ok(AdvanceLocalPullRequestHeadOutcome::Refused(
                LocalPullRequestAdvanceRefusal::Corrupt(cause),
            ))
        }
        Err(ReadFailure::Unexpected(error)) => return Err(error),
    };
    if current.manifest.state != STATE_OPEN {
        return Ok(AdvanceLocalPullRequestHeadOutcome::Refused(
            LocalPullRequestAdvanceRefusal::Corrupt(LocalPullRequestCorruption::UnsupportedState),
        ));
    }
    let revision = match current.manifest.revision.checked_add(1) {
        Some(revision) => revision,
        None => {
            return Ok(AdvanceLocalPullRequestHeadOutcome::Refused(
                LocalPullRequestAdvanceRefusal::RevisionExhausted,
            ))
        }
    };
    let head = resolve_input_commit(&repository, &request.head, OBJECT_HEAD)?;
    let base_oid = current.base_oid;
    let manifest = Manifest {
        schema_version: SCHEMA_VERSION,
        id: current.manifest.id,
        title: current.manifest.title,
        state: current.manifest.state,
        base_oid: base_oid.to_string(),
        head_oid: head.id().to_string(),
        revision,
        merge_oid: current.manifest.merge_oid,
    };
    let parents = unique_oids(&[expected, base_oid, head.id()]);
    let metadata_oid = write_metadata_commit(&repository, &manifest, &parents)?;
    rendezvous()?;
    let reference_result = repository
        .reference_matching(&name, metadata_oid, true, expected, REFLOG_MESSAGE)
        .map(|_| ());
    match reference_result {
        Ok(_) => Ok(AdvanceLocalPullRequestHeadOutcome::Advanced(record(&manifest, metadata_oid)?)),
        Err(error) if error.code() == ErrorCode::Modified => Ok(
            AdvanceLocalPullRequestHeadOutcome::Refused(LocalPullRequestAdvanceRefusal::Changed {
                expected_revision_oid: expected.to_string(),
                observed_revision_oid: observed_ref_oid(&repository, &name)?,
            }),
        ),
        Err(error) if error.code() == ErrorCode::Locked => {
            Ok(AdvanceLocalPullRequestHeadOutcome::Refused(LocalPullRequestAdvanceRefusal::Busy))
        }
        Err(error) if error.code() == ErrorCode::NotFound => {
            Ok(AdvanceLocalPullRequestHeadOutcome::Refused(LocalPullRequestAdvanceRefusal::Missing))
        }
        Err(error) => Err(git_err("advance_local_pull_request_ref", error)),
    }
}

fn valid_id(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.is_empty() || bytes.len() > MAX_LOCAL_PULL_REQUEST_ID_BYTES {
        return false;
    }
    let first = bytes[0];
    if !first.is_ascii_lowercase() && !first.is_ascii_digit() {
        return false;
    }
    if !bytes.iter().all(|byte| {
        byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'-')
    }) {
        return false;
    }
    let name = format!("{LOCAL_PULL_REQUEST_REF_PREFIX}{value}");
    Reference::is_valid_name(&name)
}

fn validate_title(title: &str) -> Result<(), Error> {
    if title.is_empty()
        || title.len() > MAX_LOCAL_PULL_REQUEST_TITLE_BYTES
        || title.as_bytes().contains(&0)
        || title.chars().any(char::is_control)
    {
        return Err(Error::Validation {
            reason: "local pull request title is invalid".to_string(),
        });
    }
    Ok(())
}

fn ref_name(id: &LocalPullRequestId) -> String {
    format!("{LOCAL_PULL_REQUEST_REF_PREFIX}{}", id.as_str())
}

fn canonical_expected_oid(value: &str) -> Result<Oid, Error> {
    let oid = validated_oid(value)?;
    if oid.is_zero() || oid.to_string() != value {
        return Err(Error::Validation {
            reason: "local pull request revision oid is not canonical".to_string(),
        });
    }
    Ok(oid)
}

fn resolve_input_commit<'repo>(
    repository: &'repo Repository,
    input: &str,
    object: &'static str,
) -> Result<Commit<'repo>, Error> {
    if input.is_empty() || input.as_bytes().contains(&0) || input.chars().any(char::is_control) {
        return Err(Error::Validation { reason: format!("{object} input is invalid") });
    }
    let resolved = repository
        .revparse_single(input)
        .map_err(|error| git_err("resolve_local_pull_request_commit", error))?;
    let oid = resolved.id();
    if resolved.as_commit().is_none() {
        return Err(Error::Validation { reason: format!("{object} must resolve to a commit") });
    }
    repository.find_commit(oid).map_err(|error| git_err("find_local_pull_request_commit", error))
}

fn fixed_signature() -> Result<Signature<'static>, Error> {
    Signature::new(METADATA_AUTHOR, METADATA_EMAIL, &Time::new(0, 0))
        .map_err(|error| git_err("local_pull_request_signature", error))
}

fn write_metadata_commit(
    repository: &Repository,
    manifest: &Manifest,
    parent_oids: &[Oid],
) -> Result<Oid, Error> {
    if parent_oids.len() > MAX_LOCAL_PR_METADATA_PARENTS {
        return Err(Error::Validation {
            reason: "local pull request metadata has too many parents".to_string(),
        });
    }
    let bytes = serde_json::to_vec(manifest).map_err(|error| Error::Validation {
        reason: format!("local pull request manifest cannot be serialized: {error}"),
    })?;
    if bytes.len() > MAX_LOCAL_PR_MANIFEST_BYTES {
        return Err(Error::Validation {
            reason: "local pull request manifest exceeds its size limit".to_string(),
        });
    }
    let blob_oid = repository
        .blob(&bytes)
        .map_err(|error| git_err("write_local_pull_request_manifest", error))?;
    let mut builder = repository
        .treebuilder(None)
        .map_err(|error| git_err("build_local_pull_request_tree", error))?;
    builder
        .insert(MANIFEST_NAME, blob_oid, MANIFEST_MODE)
        .map_err(|error| git_err("insert_local_pull_request_manifest", error))?;
    let tree_oid =
        builder.write().map_err(|error| git_err("write_local_pull_request_tree", error))?;
    let tree = repository
        .find_tree(tree_oid)
        .map_err(|error| git_err("find_local_pull_request_tree", error))?;
    let mut parents = Vec::with_capacity(parent_oids.len());
    for oid in parent_oids {
        parents.push(
            repository
                .find_commit(*oid)
                .map_err(|error| git_err("find_local_pull_request_parent", error))?,
        );
    }
    let parent_refs: Vec<&Commit<'_>> = parents.iter().collect();
    let signature = fixed_signature()?;
    let oid = repository
        .commit(None, &signature, &signature, METADATA_MESSAGE, &tree, &parent_refs)
        .map_err(|error| git_err("write_local_pull_request_commit", error))?;
    validate_written_object(
        repository,
        tree_oid,
        ObjectType::Tree,
        MAX_LOCAL_PR_METADATA_TREE_BYTES,
        OBJECT_METADATA_TREE,
    )?;
    validate_written_object(
        repository,
        oid,
        ObjectType::Commit,
        MAX_LOCAL_PR_METADATA_COMMIT_BYTES,
        OBJECT_METADATA_COMMIT,
    )?;
    Ok(oid)
}

fn validate_written_object(
    repository: &Repository,
    oid: Oid,
    expected: ObjectType,
    max: usize,
    object: &'static str,
) -> Result<(), Error> {
    let database =
        repository.odb().map_err(|error| git_err("open_local_pull_request_odb", error))?;
    let (size, kind) = database
        .read_header(oid)
        .map_err(|error| git_err("read_local_pull_request_object_header", error))?;
    if kind != expected || size > max {
        return Err(Error::Validation {
            reason: format!("generated {object} violates the v1 object bounds"),
        });
    }
    Ok(())
}

fn unique_oids(candidates: &[Oid]) -> Vec<Oid> {
    let mut unique = Vec::with_capacity(candidates.len());
    for oid in candidates {
        if !unique.contains(oid) {
            unique.push(*oid);
        }
    }
    unique
}

fn observed_ref_oid(repository: &Repository, name: &str) -> Result<Option<String>, Error> {
    match repository.find_reference(name) {
        Ok(reference) => Ok(reference.target().map(|oid| oid.to_string())),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
        Err(error) => Err(git_err("observe_local_pull_request_ref", error)),
    }
}

fn corrupt_list(cause: LocalPullRequestCorruption) -> ListLocalPullRequestsOutcome {
    ListLocalPullRequestsOutcome::Refused(LocalPullRequestReadRefusal::Corrupt(cause))
}

fn read_reference(
    repository: &Repository,
    reference: &Reference<'_>,
    id: &LocalPullRequestId,
) -> Result<LocalPullRequest, ReadFailure> {
    let name = reference.name().map(sanitized_rejected_ref_name).map_err(|_| {
        ReadFailure::Corrupt(LocalPullRequestCorruption::MalformedReference {
            reference: sanitized_rejected_ref_name(&String::from_utf8_lossy(
                reference.name_bytes(),
            )),
        })
    })?;
    if reference.symbolic_target_bytes().is_some() {
        return Err(ReadFailure::Corrupt(LocalPullRequestCorruption::SymbolicReference {
            reference: name,
        }));
    }
    let oid = reference.target().ok_or(ReadFailure::Corrupt(
        LocalPullRequestCorruption::MissingTarget { reference: name },
    ))?;
    let metadata = read_metadata_revision(repository, oid, id, true)?;
    record(&metadata.manifest, metadata.oid).map_err(ReadFailure::Unexpected)
}

fn read_metadata_revision(
    repository: &Repository,
    oid: Oid,
    expected_id: &LocalPullRequestId,
    validate_predecessor: bool,
) -> Result<MetadataRevision, ReadFailure> {
    require_bounded_object(
        repository,
        oid,
        ObjectType::Commit,
        MAX_LOCAL_PR_METADATA_COMMIT_BYTES,
        OBJECT_METADATA_COMMIT,
    )?;
    let commit = repository.find_commit(oid).map_err(|_| {
        ReadFailure::Corrupt(LocalPullRequestCorruption::MissingObject {
            object: OBJECT_METADATA_COMMIT,
        })
    })?;
    if !valid_metadata_headers(&commit) {
        return Err(ReadFailure::Corrupt(LocalPullRequestCorruption::InvalidManifest));
    }
    if commit.parent_count() > MAX_LOCAL_PR_METADATA_PARENTS {
        return Err(ReadFailure::Corrupt(LocalPullRequestCorruption::BrokenParentLayout));
    }
    require_bounded_object(
        repository,
        commit.tree_id(),
        ObjectType::Tree,
        MAX_LOCAL_PR_METADATA_TREE_BYTES,
        OBJECT_METADATA_TREE,
    )?;
    let tree = commit.tree().map_err(|_| {
        ReadFailure::Corrupt(LocalPullRequestCorruption::MissingObject {
            object: OBJECT_METADATA_TREE,
        })
    })?;
    if tree.len() != 1 {
        return Err(ReadFailure::Corrupt(LocalPullRequestCorruption::InvalidTreeShape));
    }
    let entry = tree
        .get_name(MANIFEST_NAME)
        .ok_or(ReadFailure::Corrupt(LocalPullRequestCorruption::InvalidTreeShape))?;
    if entry.filemode() != MANIFEST_MODE || entry.kind() != Some(ObjectType::Blob) {
        return Err(ReadFailure::Corrupt(LocalPullRequestCorruption::InvalidTreeShape));
    }
    require_bounded_object(
        repository,
        entry.id(),
        ObjectType::Blob,
        MAX_LOCAL_PR_MANIFEST_BYTES,
        OBJECT_MANIFEST,
    )?;
    let blob = repository.find_blob(entry.id()).map_err(|_| {
        ReadFailure::Corrupt(LocalPullRequestCorruption::MissingObject { object: OBJECT_MANIFEST })
    })?;
    let manifest: Manifest = serde_json::from_slice(blob.content())
        .map_err(|_| ReadFailure::Corrupt(LocalPullRequestCorruption::InvalidManifest))?;
    let canonical = serde_json::to_vec(&manifest).map_err(|error| {
        ReadFailure::Unexpected(Error::Validation {
            reason: format!("local pull request manifest cannot be serialized: {error}"),
        })
    })?;
    if canonical != blob.content() {
        return Err(ReadFailure::Corrupt(LocalPullRequestCorruption::InvalidManifest));
    }
    if manifest.schema_version != SCHEMA_VERSION {
        return Err(ReadFailure::Corrupt(LocalPullRequestCorruption::UnsupportedSchema {
            version: manifest.schema_version,
        }));
    }
    if manifest.state != STATE_OPEN && manifest.state != STATE_MERGED {
        return Err(ReadFailure::Corrupt(LocalPullRequestCorruption::UnsupportedState));
    }
    let merge_oid = match (&manifest.state[..], &manifest.merge_oid) {
        (STATE_OPEN, None) => None,
        (STATE_MERGED, Some(value)) => Some(canonical_manifest_oid(value)?),
        _ => return Err(ReadFailure::Corrupt(LocalPullRequestCorruption::InvalidManifest)),
    };
    if !valid_id(&manifest.id) || manifest.id != expected_id.as_str() {
        return Err(ReadFailure::Corrupt(LocalPullRequestCorruption::InconsistentId));
    }
    validate_title(&manifest.title)
        .map_err(|_| ReadFailure::Corrupt(LocalPullRequestCorruption::InvalidManifest))?;
    let base_oid = canonical_manifest_oid(&manifest.base_oid)?;
    let head_oid = canonical_manifest_oid(&manifest.head_oid)?;
    require_comparison_commit(repository, base_oid, OBJECT_BASE)?;
    require_comparison_commit(repository, head_oid, OBJECT_HEAD)?;
    if let Some(merge_oid) = merge_oid {
        require_comparison_commit(repository, merge_oid, "merge commit")?;
    }
    let mut parents = Vec::with_capacity(commit.parent_count());
    for position in 0..commit.parent_count() {
        parents.push(
            commit.parent_id(position).map_err(|_| {
                ReadFailure::Corrupt(LocalPullRequestCorruption::BrokenParentLayout)
            })?,
        );
    }
    if manifest.revision == INITIAL_REVISION {
        if manifest.state != STATE_OPEN || parents != unique_oids(&[base_oid, head_oid]) {
            return Err(ReadFailure::Corrupt(LocalPullRequestCorruption::BrokenParentLayout));
        }
    } else {
        let predecessor_oid = *parents
            .first()
            .ok_or(ReadFailure::Corrupt(LocalPullRequestCorruption::BrokenParentLayout))?;
        if parents != unique_oids(&[predecessor_oid, base_oid, head_oid]) {
            return Err(ReadFailure::Corrupt(LocalPullRequestCorruption::BrokenParentLayout));
        }
        if validate_predecessor {
            require_bounded_object(
                repository,
                predecessor_oid,
                ObjectType::Commit,
                MAX_LOCAL_PR_METADATA_COMMIT_BYTES,
                OBJECT_METADATA_COMMIT,
            )?;
        }
    }
    if !valid_canonical_metadata_commit(repository, &commit, tree.id(), &parents)? {
        return Err(ReadFailure::Corrupt(LocalPullRequestCorruption::InvalidManifest));
    }
    if manifest.revision != INITIAL_REVISION {
        let predecessor_oid = parents[0];
        if validate_predecessor {
            let predecessor =
                read_metadata_revision(repository, predecessor_oid, expected_id, false)?;
            let expected_revision =
                predecessor.manifest.revision.checked_add(1).ok_or(ReadFailure::Corrupt(
                    LocalPullRequestCorruption::InconsistentPredecessor,
                ))?;
            if expected_revision != manifest.revision
                || predecessor.manifest.base_oid != manifest.base_oid
                || predecessor.manifest.title != manifest.title
                || !valid_state_transition(&predecessor.manifest, &manifest)
            {
                return Err(ReadFailure::Corrupt(
                    LocalPullRequestCorruption::InconsistentPredecessor,
                ));
            }
        }
    }
    Ok(MetadataRevision { manifest, oid, base_oid })
}

fn valid_metadata_headers(commit: &Commit<'_>) -> bool {
    let author = commit.author();
    let committer = commit.committer();
    let author_time = author.when();
    let committer_time = committer.when();
    commit.message_bytes() == METADATA_MESSAGE.as_bytes()
        && author.name_bytes() == METADATA_AUTHOR.as_bytes()
        && author.email_bytes() == METADATA_EMAIL.as_bytes()
        && committer.name_bytes() == METADATA_AUTHOR.as_bytes()
        && committer.email_bytes() == METADATA_EMAIL.as_bytes()
        && author_time.seconds() == 0
        && author_time.offset_minutes() == 0
        && committer_time.seconds() == 0
        && committer_time.offset_minutes() == 0
}

fn valid_canonical_metadata_commit(
    repository: &Repository,
    commit: &Commit<'_>,
    tree: Oid,
    parents: &[Oid],
) -> Result<bool, ReadFailure> {
    let canonical = canonical_metadata_commit_bytes(tree, parents);
    let database = repository
        .odb()
        .map_err(|error| ReadFailure::Unexpected(git_err("open_local_pull_request_odb", error)))?;
    let object = database.read(commit.id()).map_err(|_| {
        ReadFailure::Corrupt(LocalPullRequestCorruption::MissingObject {
            object: OBJECT_METADATA_COMMIT,
        })
    })?;
    Ok(object.data() == canonical.as_slice())
}

fn canonical_metadata_commit_bytes(tree: Oid, parents: &[Oid]) -> Vec<u8> {
    let parents = parents.iter().map(|parent| format!("parent {parent}\n")).collect::<String>();
    format!(
        "tree {tree}\n{parents}author {METADATA_AUTHOR} <{METADATA_EMAIL}> 0 +0000\ncommitter {METADATA_AUTHOR} <{METADATA_EMAIL}> 0 +0000\n\n{METADATA_MESSAGE}"
    )
    .into_bytes()
}

fn require_bounded_object(
    repository: &Repository,
    oid: Oid,
    expected: ObjectType,
    max: usize,
    object: &'static str,
) -> Result<(), ReadFailure> {
    let database = repository
        .odb()
        .map_err(|error| ReadFailure::Unexpected(git_err("open_local_pull_request_odb", error)))?;
    let (size, kind) = database
        .read_header(oid)
        .map_err(|_| ReadFailure::Corrupt(LocalPullRequestCorruption::MissingObject { object }))?;
    if kind != expected {
        return Err(ReadFailure::Corrupt(LocalPullRequestCorruption::WrongObjectKind { object }));
    }
    if size > max {
        return Err(ReadFailure::Corrupt(LocalPullRequestCorruption::ObjectTooLarge {
            object,
            size,
            max,
        }));
    }
    Ok(())
}

fn require_comparison_commit(
    repository: &Repository,
    oid: Oid,
    object: &'static str,
) -> Result<(), ReadFailure> {
    let database = repository
        .odb()
        .map_err(|error| ReadFailure::Unexpected(git_err("open_local_pull_request_odb", error)))?;
    match database.read_header(oid) {
        Ok((_, ObjectType::Commit)) => {}
        Ok(_) => {
            return Err(ReadFailure::Corrupt(LocalPullRequestCorruption::WrongObjectKind {
                object,
            }))
        }
        Err(_) => {
            return Err(ReadFailure::Corrupt(LocalPullRequestCorruption::MissingComparisonCommit {
                object,
            }))
        }
    }
    repository.find_commit(oid).map_err(|_| {
        ReadFailure::Corrupt(LocalPullRequestCorruption::MissingComparisonCommit { object })
    })?;
    Ok(())
}

fn canonical_manifest_oid(value: &str) -> Result<Oid, ReadFailure> {
    let oid = Oid::from_str(value)
        .map_err(|_| ReadFailure::Corrupt(LocalPullRequestCorruption::InvalidManifest))?;
    if oid.is_zero() || oid.to_string() != value {
        return Err(ReadFailure::Corrupt(LocalPullRequestCorruption::InvalidManifest));
    }
    Ok(oid)
}

fn record(manifest: &Manifest, oid: Oid) -> Result<LocalPullRequest, Error> {
    let id = LocalPullRequestId::parse(&manifest.id)?;
    let state = match manifest.state.as_str() {
        STATE_OPEN => LocalPullRequestState::Open,
        STATE_MERGED => LocalPullRequestState::Merged,
        _ => {
            return Err(Error::Validation {
                reason: "local pull request state is unsupported".to_string(),
            })
        }
    };
    Ok(LocalPullRequest {
        id,
        title: manifest.title.clone(),
        state,
        base_oid: manifest.base_oid.clone(),
        head_oid: manifest.head_oid.clone(),
        revision: manifest.revision,
        revision_oid: oid.to_string(),
        merge_oid: manifest.merge_oid.clone(),
    })
}

fn valid_state_transition(previous: &Manifest, current: &Manifest) -> bool {
    match (previous.state.as_str(), current.state.as_str()) {
        (STATE_OPEN, STATE_OPEN) => previous.merge_oid.is_none() && current.merge_oid.is_none(),
        (STATE_OPEN, STATE_MERGED) => previous.merge_oid.is_none() && current.merge_oid.is_some(),
        _ => false,
    }
}

pub(crate) fn local_pull_request_for_merge(
    repository: &Repository,
    id: &LocalPullRequestId,
) -> Result<LocalPullRequestForMerge, Error> {
    let name = ref_name(id);
    let reference = match repository.find_reference(&name) {
        Ok(reference) => reference,
        Err(error) if error.code() == ErrorCode::NotFound => {
            return Ok(LocalPullRequestForMerge::Missing)
        }
        Err(error) => return Err(git_err("open_local_pull_request_ref", error)),
    };
    match read_reference(repository, &reference, id) {
        Ok(value) => Ok(LocalPullRequestForMerge::Found(value)),
        Err(ReadFailure::Corrupt(cause)) => Ok(LocalPullRequestForMerge::Corrupt(cause)),
        Err(ReadFailure::Unexpected(error)) => Err(error),
    }
}

pub(crate) fn mark_local_pull_request_merged(
    repository: &Repository,
    current: &LocalPullRequest,
    merge_oid: Oid,
) -> Result<MarkLocalPullRequestMergedOutcome, Error> {
    let revision = match current.revision.checked_add(1) {
        Some(revision) => revision,
        None => return Ok(MarkLocalPullRequestMergedOutcome::RevisionExhausted),
    };
    let expected = canonical_expected_oid(&current.revision_oid)?;
    let manifest = Manifest {
        schema_version: SCHEMA_VERSION,
        id: current.id.as_str().to_owned(),
        title: current.title.clone(),
        state: STATE_MERGED.to_owned(),
        base_oid: current.base_oid.clone(),
        head_oid: current.head_oid.clone(),
        revision,
        merge_oid: Some(merge_oid.to_string()),
    };
    let base_oid = canonical_expected_oid(&current.base_oid)?;
    let head_oid = canonical_expected_oid(&current.head_oid)?;
    let parents = unique_oids(&[expected, base_oid, head_oid]);
    let metadata_oid = write_metadata_commit(repository, &manifest, &parents)?;
    let name = ref_name(&current.id);
    let result = repository.reference_matching(&name, metadata_oid, true, expected, REFLOG_MESSAGE);
    match result {
        Ok(_) => Ok(MarkLocalPullRequestMergedOutcome::Marked),
        Err(error) if error.code() == ErrorCode::Modified => {
            Ok(MarkLocalPullRequestMergedOutcome::Changed)
        }
        Err(error) if error.code() == ErrorCode::Locked => {
            Ok(MarkLocalPullRequestMergedOutcome::Busy)
        }
        Err(error) if error.code() == ErrorCode::NotFound => {
            Ok(MarkLocalPullRequestMergedOutcome::Missing)
        }
        Err(error) => Err(git_err("merge_local_pull_request_metadata_ref", error)),
    }
}

#[cfg(test)]
#[path = "../tests/unit/local_pull_request.rs"]
mod local_pull_request_tests;
