use std::process::{Command, Stdio};
use std::str;

use git2::{Commit, ErrorCode, ObjectType, Oid, Reference, Repository, Signature, Time};
use serde::{Deserialize, Serialize};
use shared_errors::Error;
use shared_types::{AnchorResolution, DiffLineOrigin, DiffSide, HeadTransition, ReviewAnchor};

use crate::{
    git_environment::{GitEnvironmentPolicy, select_repository_location_with_optional_worktree},
    remote_guard::sanitized_rejected_ref_name,
    repository::{git_err, open_repository},
    validation::canonical_oid,
};

pub const LOCAL_PULL_REQUEST_REF_PREFIX: &str = "refs/local-prs/";
pub const MAX_LOCAL_PULL_REQUEST_ID_BYTES: usize = 64;
pub const MAX_LOCAL_PULL_REQUEST_TITLE_BYTES: usize = 1024;
pub const MAX_LOCAL_PULL_REQUESTS: usize = 1024;
pub const MAX_LOCAL_PR_MANIFEST_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_LOCAL_PR_METADATA_TREE_BYTES: usize = 4 * 1024;
pub const MAX_LOCAL_PR_METADATA_COMMIT_BYTES: usize = 16 * 1024;
pub const MAX_LOCAL_PR_METADATA_PARENTS: usize = 3;
pub const MAX_LOCAL_REVIEW_THREADS: usize = 64;
pub const MAX_LOCAL_REVIEW_COMMENTS_PER_THREAD: usize = 32;
pub const MAX_LOCAL_REVIEW_COMMENT_BODY_BYTES: usize = 2 * 1024;
pub const MAX_LOCAL_REVIEW_ID_BYTES: usize = 64;
pub const MAX_LOCAL_REVIEW_AUTHOR_NAME_BYTES: usize = 128;

const PREVIOUS_SCHEMA_VERSION: u32 = 1;
const SCHEMA_VERSION: u32 = 2;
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
const CORRUPTION_MALFORMED_REFERENCE: &str = "malformed reference";
const CORRUPTION_SYMBOLIC_REFERENCE: &str = "symbolic reference";
const CORRUPTION_MISSING_TARGET: &str = "reference without a target";
const CORRUPTION_MISSING_OBJECT: &str = "missing object";
const CORRUPTION_WRONG_OBJECT_KIND: &str = "object of the wrong kind";
const CORRUPTION_OBJECT_TOO_LARGE: &str = "object too large";
const CORRUPTION_INVALID_TREE_SHAPE: &str = "unexpected metadata tree shape";
const CORRUPTION_INVALID_MANIFEST: &str = "invalid manifest";
const CORRUPTION_UNSUPPORTED_SCHEMA: &str = "unsupported schema version";
const CORRUPTION_UNSUPPORTED_STATE: &str = "unsupported state";
const CORRUPTION_BROKEN_PARENT_LAYOUT: &str = "unexpected metadata parent layout";
const CORRUPTION_MISSING_COMPARISON_COMMIT: &str = "missing comparison commit";
const CORRUPTION_INCONSISTENT_ID: &str = "inconsistent identifier";
const CORRUPTION_INCONSISTENT_PREDECESSOR: &str = "inconsistent predecessor";
const ORPHAN_FILE_REMOVED: &str = "FileRemoved";
const ORPHAN_TARGET_CONTENT_CHANGED: &str = "TargetContentChanged";
const ORPHAN_AMBIGUOUS_MATCH: &str = "AmbiguousMatch";
const NON_CANONICAL_REVISION_OID: &str = "local pull request revision oid is not canonical";
const NON_CANONICAL_MANIFEST_OID: &str = "local pull request manifest oid is not canonical";
const OBSERVE_REF_OPERATION: &str = "observe_local_pull_request_ref";
const GIT_PROGRAM: &str = "git";
const GIT_UPDATE_REF: &str = "update-ref";
const GIT_NO_DEREF: &str = "--no-deref";
const GIT_REFLOG_FLAG: &str = "-m";
const MAX_REF_ERROR_CHARS: usize = 4096;

enum RefUpdateOutcome {
    Updated,
    Changed(Option<String>),
    Busy,
}

fn update_local_pull_request_ref(
    repository: &Repository,
    name: &str,
    new_oid: Oid,
    expected: Option<Oid>,
    operation: &'static str,
    environment: GitEnvironmentPolicy,
) -> Result<RefUpdateOutcome, Error> {
    let mut command = Command::new(GIT_PROGRAM);
    select_repository_location_with_optional_worktree(&mut command, repository, environment)?;
    let old_oid = match expected {
        Some(oid) => oid,
        None => Oid::ZERO_SHA1,
    };
    let output = command
        .args([GIT_UPDATE_REF, GIT_NO_DEREF, GIT_REFLOG_FLAG, REFLOG_MESSAGE, name])
        .arg(new_oid.to_string())
        .arg(old_oid.to_string())
        .stdin(Stdio::null())
        .output()
        .map_err(|error| Error::Git { operation, detail: error.to_string() })?;
    if output.status.success() {
        return Ok(RefUpdateOutcome::Updated);
    }
    let observed_reference = match repository.find_reference(name) {
        Ok(reference) => Some(reference),
        Err(error) if error.code() == ErrorCode::NotFound => None,
        Err(error) => return Err(git_err(OBSERVE_REF_OPERATION, error)),
    };
    let observed = observed_reference.as_ref().and_then(|reference| reference.target());
    let expected_text = expected.map(|oid| oid.to_string());
    if observed_reference.is_some() != expected.is_some()
        || observed.map(|oid| oid.to_string()) != expected_text
    {
        return Ok(RefUpdateOutcome::Changed(observed.map(|oid| oid.to_string())));
    }
    let lock_path = repository.commondir().join(format!("{name}.lock"));
    if lock_path.try_exists().map_err(|error| Error::Repo {
        operation,
        path: Some(lock_path.clone()),
        detail: error.to_string(),
    })? {
        return Ok(RefUpdateOutcome::Busy);
    }
    let detail =
        String::from_utf8_lossy(&output.stderr).trim().chars().take(MAX_REF_ERROR_CHARS).collect();
    Err(Error::Git { operation, detail })
}

const _: () = assert!(PREVIOUS_SCHEMA_VERSION < SCHEMA_VERSION);
const _: () = assert!(
    MAX_LOCAL_REVIEW_THREADS
        * MAX_LOCAL_REVIEW_COMMENTS_PER_THREAD
        * MAX_LOCAL_REVIEW_COMMENT_BODY_BYTES
        <= MAX_LOCAL_PR_MANIFEST_BYTES
);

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalReviewThread {
    pub id: String,
    pub anchor: ReviewAnchor,
    pub anchor_outcome: LocalReviewAnchorOutcome,
    pub comments: Vec<LocalReviewComment>,
    pub resolved: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", rename_all_fields = "snake_case", tag = "kind")]
pub enum LocalReviewAnchorOutcome {
    Kept,
    Moved { previous: ReviewAnchor },
    Orphaned { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalReviewComment {
    pub id: String,
    pub author: LocalReviewAuthor,
    pub body: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", rename_all_fields = "snake_case", tag = "kind")]
pub enum LocalReviewAuthor {
    Human,
    Agent { name: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CreateLocalReviewThreadRequest {
    pub id: LocalPullRequestId,
    pub expected_revision_oid: String,
    pub thread_id: String,
    pub comment_id: String,
    pub author: LocalReviewAuthor,
    pub body: String,
    pub created_at: i64,
    pub file_path: String,
    pub side: DiffSide,
    pub line: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplyLocalReviewThreadRequest {
    pub id: LocalPullRequestId,
    pub expected_revision_oid: String,
    pub thread_id: String,
    pub comment_id: String,
    pub author: LocalReviewAuthor,
    pub body: String,
    pub created_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SetLocalReviewThreadResolutionRequest {
    pub id: LocalPullRequestId,
    pub expected_revision_oid: String,
    pub thread_id: String,
    pub resolved: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocalReviewThreadRefusal {
    Changed { expected_revision_oid: String, observed_revision_oid: Option<String> },
    PullRequestMissing,
    PullRequestNotOpen,
    ThreadMissing,
    DuplicateThread,
    DuplicateComment,
    ThreadLimit { max: usize },
    CommentLimit { max: usize },
    BodyTooLarge { max_bytes: usize },
    AnchorOutsideDiff,
    Busy,
    Corrupt(LocalPullRequestCorruption),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocalReviewThreadMutationOutcome {
    Updated { pull_request: LocalPullRequest, thread: Box<LocalReviewThread> },
    Refused(LocalReviewThreadRefusal),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListLocalReviewThreadsOutcome {
    Listed { revision_oid: String, threads: Vec<LocalReviewThread> },
    Refused(LocalReviewThreadRefusal),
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

impl std::fmt::Display for LocalPullRequestCorruption {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::MalformedReference { reference } => {
                write!(f, "{CORRUPTION_MALFORMED_REFERENCE}: {reference}")
            }
            Self::SymbolicReference { reference } => {
                write!(f, "{CORRUPTION_SYMBOLIC_REFERENCE}: {reference}")
            }
            Self::MissingTarget { reference } => {
                write!(f, "{CORRUPTION_MISSING_TARGET}: {reference}")
            }
            Self::MissingObject { object } => write!(f, "{CORRUPTION_MISSING_OBJECT}: {object}"),
            Self::WrongObjectKind { object } => {
                write!(f, "{CORRUPTION_WRONG_OBJECT_KIND}: {object}")
            }
            Self::ObjectTooLarge { object, size, max } => {
                write!(f, "{CORRUPTION_OBJECT_TOO_LARGE}: {object} ({size} of {max} bytes)")
            }
            Self::InvalidTreeShape => f.write_str(CORRUPTION_INVALID_TREE_SHAPE),
            Self::InvalidManifest => f.write_str(CORRUPTION_INVALID_MANIFEST),
            Self::UnsupportedSchema { version } => {
                write!(f, "{CORRUPTION_UNSUPPORTED_SCHEMA}: {version}")
            }
            Self::UnsupportedState => f.write_str(CORRUPTION_UNSUPPORTED_STATE),
            Self::BrokenParentLayout => f.write_str(CORRUPTION_BROKEN_PARENT_LAYOUT),
            Self::MissingComparisonCommit { object } => {
                write!(f, "{CORRUPTION_MISSING_COMPARISON_COMMIT}: {object}")
            }
            Self::InconsistentId => f.write_str(CORRUPTION_INCONSISTENT_ID),
            Self::InconsistentPredecessor => f.write_str(CORRUPTION_INCONSISTENT_PREDECESSOR),
        }
    }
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
    threads: Vec<LocalReviewThread>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    merge_oid: Option<String>,
}

pub(crate) enum LocalPullRequestForMerge {
    Found(LocalPullRequest),
    Missing,
    Corrupt(LocalPullRequestCorruption),
}

pub(crate) enum MarkLocalPullRequestMergedOutcome {
    Prepared(Oid),
    RevisionExhausted,
    Corrupt(LocalPullRequestCorruption),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ManifestV1 {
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
    environment: GitEnvironmentPolicy,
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
        threads: Vec::new(),
        merge_oid: None,
    };
    let parent_oids = unique_oids(&[base.id(), head.id()]);
    let metadata_oid = write_metadata_commit(&repository, &manifest, &parent_oids)?;
    let ref_name = ref_name(&request.id);
    match update_local_pull_request_ref(
        &repository,
        &ref_name,
        metadata_oid,
        None,
        "create_local_pull_request_ref",
        environment,
    )? {
        RefUpdateOutcome::Updated => {
            Ok(CreateLocalPullRequestOutcome::Created(record(&manifest, metadata_oid)?))
        }
        RefUpdateOutcome::Changed(observed_revision_oid) => {
            Ok(CreateLocalPullRequestOutcome::Refused(
                LocalPullRequestCreateRefusal::AlreadyExists { observed_revision_oid },
            ))
        }
        RefUpdateOutcome::Busy => {
            Ok(CreateLocalPullRequestOutcome::Refused(LocalPullRequestCreateRefusal::Busy))
        }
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
            return Ok(OpenLocalPullRequestOutcome::Missing);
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

pub fn open_local_pull_request_revision(
    repo_path: &str,
    id: &LocalPullRequestId,
    revision_oid: &str,
) -> Result<OpenLocalPullRequestOutcome, Error> {
    let repository = open_repository(repo_path)?;
    let oid = canonical_oid(revision_oid, NON_CANONICAL_REVISION_OID)?;
    match read_metadata_revision(&repository, oid, id, true) {
        Ok(metadata) => {
            Ok(OpenLocalPullRequestOutcome::Found(record(&metadata.manifest, metadata.oid)?))
        }
        Err(ReadFailure::Corrupt(cause)) => {
            Ok(OpenLocalPullRequestOutcome::Refused(LocalPullRequestReadRefusal::Corrupt(cause)))
        }
        Err(ReadFailure::Unexpected(error)) => Err(error),
    }
}

pub fn matches_local_pull_request_head_advance(
    repo_path: &str,
    id: &LocalPullRequestId,
    expected_revision_oid: &str,
    observed_revision_oid: &str,
) -> Result<bool, Error> {
    let repository = open_repository(repo_path)?;
    let expected_oid = canonical_oid(expected_revision_oid, NON_CANONICAL_REVISION_OID)?;
    let observed_oid = canonical_oid(observed_revision_oid, NON_CANONICAL_REVISION_OID)?;
    let previous = match read_metadata_revision(&repository, expected_oid, id, true) {
        Ok(value) => value,
        Err(ReadFailure::Corrupt(_)) => return Ok(false),
        Err(ReadFailure::Unexpected(error)) => return Err(error),
    };
    let observed = match read_metadata_revision(&repository, observed_oid, id, true) {
        Ok(value) => value,
        Err(ReadFailure::Corrupt(_)) => return Ok(false),
        Err(ReadFailure::Unexpected(error)) => return Err(error),
    };
    if previous.manifest.state != STATE_OPEN
        || observed.manifest.state != STATE_OPEN
        || previous.manifest.head_oid == observed.manifest.head_oid
    {
        return Ok(false);
    }
    let commit = repository
        .find_commit(observed_oid)
        .map_err(|error| git_err("find_local_pull_request_revision", error))?;
    if commit.parent_id(0).map_err(|error| git_err("read_local_pull_request_predecessor", error))?
        != expected_oid
    {
        return Ok(false);
    }
    let revision = match previous.manifest.revision.checked_add(1) {
        Some(value) => value,
        None => return Ok(false),
    };
    let threads = reconcile_threads(
        repo_path,
        &previous.manifest.base_oid,
        &previous.manifest.head_oid,
        &observed.manifest.head_oid,
        previous.manifest.threads.clone(),
    )?;
    let expected_manifest = Manifest {
        schema_version: SCHEMA_VERSION,
        id: previous.manifest.id,
        title: previous.manifest.title,
        state: previous.manifest.state,
        base_oid: previous.manifest.base_oid,
        head_oid: observed.manifest.head_oid.clone(),
        revision,
        threads,
        merge_oid: previous.manifest.merge_oid,
    };
    Ok(observed.manifest == expected_manifest)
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
                }));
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
                }));
            }
        };
        let suffix = match name.strip_prefix(LOCAL_PULL_REQUEST_REF_PREFIX) {
            Some(suffix) => suffix,
            None => {
                return Ok(corrupt_list(LocalPullRequestCorruption::MalformedReference {
                    reference: sanitized_rejected_ref_name(name),
                }));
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
                }));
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
    environment: GitEnvironmentPolicy,
) -> Result<AdvanceLocalPullRequestHeadOutcome, Error> {
    advance_local_pull_request_head_with_rendezvous(repo_path, request, environment, || Ok(()))
}

fn advance_local_pull_request_head_with_rendezvous<F>(
    repo_path: &str,
    request: &AdvanceLocalPullRequestHeadRequest,
    environment: GitEnvironmentPolicy,
    rendezvous: F,
) -> Result<AdvanceLocalPullRequestHeadOutcome, Error>
where
    F: FnOnce() -> Result<(), Error>,
{
    let expected = canonical_oid(&request.expected_revision_oid, NON_CANONICAL_REVISION_OID)?;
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
                    ));
                }
            }
        }
        Err(error) if error.code() == ErrorCode::NotFound => {
            return Ok(AdvanceLocalPullRequestHeadOutcome::Refused(
                LocalPullRequestAdvanceRefusal::Missing,
            ));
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
            ));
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
            ));
        }
    };
    let head = resolve_input_commit(&repository, &request.head, OBJECT_HEAD)?;
    let base_oid = current.base_oid;
    let threads = reconcile_threads(
        repo_path,
        &current.manifest.base_oid,
        &current.manifest.head_oid,
        &head.id().to_string(),
        current.manifest.threads,
    )?;
    let manifest = Manifest {
        schema_version: SCHEMA_VERSION,
        id: current.manifest.id,
        title: current.manifest.title,
        state: current.manifest.state,
        base_oid: base_oid.to_string(),
        head_oid: head.id().to_string(),
        revision,
        threads,
        merge_oid: current.manifest.merge_oid,
    };
    let parents = unique_oids(&[expected, base_oid, head.id()]);
    let metadata_oid = write_metadata_commit(&repository, &manifest, &parents)?;
    rendezvous()?;
    match update_local_pull_request_ref(
        &repository,
        &name,
        metadata_oid,
        Some(expected),
        "advance_local_pull_request_ref",
        environment,
    )? {
        RefUpdateOutcome::Updated => {
            Ok(AdvanceLocalPullRequestHeadOutcome::Advanced(record(&manifest, metadata_oid)?))
        }
        RefUpdateOutcome::Changed(None) => {
            Ok(AdvanceLocalPullRequestHeadOutcome::Refused(LocalPullRequestAdvanceRefusal::Missing))
        }
        RefUpdateOutcome::Changed(observed_revision_oid) => Ok(
            AdvanceLocalPullRequestHeadOutcome::Refused(LocalPullRequestAdvanceRefusal::Changed {
                expected_revision_oid: expected.to_string(),
                observed_revision_oid,
            }),
        ),
        RefUpdateOutcome::Busy => {
            Ok(AdvanceLocalPullRequestHeadOutcome::Refused(LocalPullRequestAdvanceRefusal::Busy))
        }
    }
}

pub fn create_local_review_thread(
    repo_path: &str,
    request: &CreateLocalReviewThreadRequest,
    environment: GitEnvironmentPolicy,
) -> Result<LocalReviewThreadMutationOutcome, Error> {
    validate_review_id(&request.thread_id)?;
    if request.body.len() > MAX_LOCAL_REVIEW_COMMENT_BODY_BYTES {
        return Ok(LocalReviewThreadMutationOutcome::Refused(
            LocalReviewThreadRefusal::BodyTooLarge {
                max_bytes: MAX_LOCAL_REVIEW_COMMENT_BODY_BYTES,
            },
        ));
    }
    let comment =
        validated_comment(&request.comment_id, &request.author, &request.body, request.created_at)?;
    let mut context =
        match thread_mutation_context(repo_path, &request.id, &request.expected_revision_oid)? {
            Ok(context) => context,
            Err(reason) => return Ok(LocalReviewThreadMutationOutcome::Refused(reason)),
        };
    if context.manifest.threads.len() >= MAX_LOCAL_REVIEW_THREADS {
        return Ok(LocalReviewThreadMutationOutcome::Refused(
            LocalReviewThreadRefusal::ThreadLimit { max: MAX_LOCAL_REVIEW_THREADS },
        ));
    }
    if context.manifest.threads.iter().any(|thread| thread.id == request.thread_id) {
        return Ok(LocalReviewThreadMutationOutcome::Refused(
            LocalReviewThreadRefusal::DuplicateThread,
        ));
    }
    let anchor = match build_local_review_anchor(
        repo_path,
        &context.manifest,
        &request.file_path,
        request.side,
        request.line,
    )? {
        Some(anchor) => anchor,
        None => {
            return Ok(LocalReviewThreadMutationOutcome::Refused(
                LocalReviewThreadRefusal::AnchorOutsideDiff,
            ));
        }
    };
    let thread = LocalReviewThread {
        id: request.thread_id.clone(),
        anchor,
        anchor_outcome: LocalReviewAnchorOutcome::Kept,
        comments: vec![comment],
        resolved: false,
    };
    context.manifest.threads.push(thread.clone());
    write_thread_mutation(context, thread, environment)
}

pub fn reply_local_review_thread(
    repo_path: &str,
    request: &ReplyLocalReviewThreadRequest,
    environment: GitEnvironmentPolicy,
) -> Result<LocalReviewThreadMutationOutcome, Error> {
    validate_review_id(&request.thread_id)?;
    if request.body.len() > MAX_LOCAL_REVIEW_COMMENT_BODY_BYTES {
        return Ok(LocalReviewThreadMutationOutcome::Refused(
            LocalReviewThreadRefusal::BodyTooLarge {
                max_bytes: MAX_LOCAL_REVIEW_COMMENT_BODY_BYTES,
            },
        ));
    }
    let comment =
        validated_comment(&request.comment_id, &request.author, &request.body, request.created_at)?;
    let mut context =
        match thread_mutation_context(repo_path, &request.id, &request.expected_revision_oid)? {
            Ok(context) => context,
            Err(reason) => return Ok(LocalReviewThreadMutationOutcome::Refused(reason)),
        };
    let thread =
        match context.manifest.threads.iter_mut().find(|thread| thread.id == request.thread_id) {
            Some(thread) => thread,
            None => {
                return Ok(LocalReviewThreadMutationOutcome::Refused(
                    LocalReviewThreadRefusal::ThreadMissing,
                ));
            }
        };
    if thread.comments.len() >= MAX_LOCAL_REVIEW_COMMENTS_PER_THREAD {
        return Ok(LocalReviewThreadMutationOutcome::Refused(
            LocalReviewThreadRefusal::CommentLimit { max: MAX_LOCAL_REVIEW_COMMENTS_PER_THREAD },
        ));
    }
    if thread.comments.iter().any(|existing| existing.id == request.comment_id) {
        return Ok(LocalReviewThreadMutationOutcome::Refused(
            LocalReviewThreadRefusal::DuplicateComment,
        ));
    }
    thread.comments.push(comment);
    let updated = thread.clone();
    write_thread_mutation(context, updated, environment)
}

pub fn set_local_review_thread_resolution(
    repo_path: &str,
    request: &SetLocalReviewThreadResolutionRequest,
    environment: GitEnvironmentPolicy,
) -> Result<LocalReviewThreadMutationOutcome, Error> {
    validate_review_id(&request.thread_id)?;
    let mut context =
        match thread_mutation_context(repo_path, &request.id, &request.expected_revision_oid)? {
            Ok(context) => context,
            Err(reason) => return Ok(LocalReviewThreadMutationOutcome::Refused(reason)),
        };
    let thread =
        match context.manifest.threads.iter_mut().find(|thread| thread.id == request.thread_id) {
            Some(thread) => thread,
            None => {
                return Ok(LocalReviewThreadMutationOutcome::Refused(
                    LocalReviewThreadRefusal::ThreadMissing,
                ));
            }
        };
    thread.resolved = request.resolved;
    let updated = thread.clone();
    write_thread_mutation(context, updated, environment)
}

pub fn list_local_review_threads(
    repo_path: &str,
    id: &LocalPullRequestId,
    expected_revision_oid: &str,
) -> Result<ListLocalReviewThreadsOutcome, Error> {
    let expected = canonical_oid(expected_revision_oid, NON_CANONICAL_REVISION_OID)?;
    let repository = open_repository(repo_path)?;
    let name = ref_name(id);
    let observed = match repository.find_reference(&name) {
        Ok(reference) => reference.target(),
        Err(error) if error.code() == ErrorCode::NotFound => {
            return Ok(ListLocalReviewThreadsOutcome::Refused(
                LocalReviewThreadRefusal::PullRequestMissing,
            ));
        }
        Err(error) => return Err(git_err("list_local_review_threads_ref", error)),
    };
    if observed != Some(expected) {
        return Ok(ListLocalReviewThreadsOutcome::Refused(LocalReviewThreadRefusal::Changed {
            expected_revision_oid: expected.to_string(),
            observed_revision_oid: observed.map(|oid| oid.to_string()),
        }));
    }
    let metadata = match read_metadata_revision(&repository, expected, id, true) {
        Ok(metadata) => metadata,
        Err(ReadFailure::Corrupt(cause)) => {
            return Ok(ListLocalReviewThreadsOutcome::Refused(LocalReviewThreadRefusal::Corrupt(
                cause,
            )));
        }
        Err(ReadFailure::Unexpected(error)) => return Err(error),
    };
    Ok(ListLocalReviewThreadsOutcome::Listed {
        revision_oid: expected.to_string(),
        threads: metadata.manifest.threads,
    })
}

pub fn unresolved_local_review_thread_count(
    repo_path: &str,
    id: &LocalPullRequestId,
) -> Result<usize, Error> {
    let repository = open_repository(repo_path)?;
    let name = ref_name(id);
    let reference = repository
        .find_reference(&name)
        .map_err(|error| git_err("count_local_review_threads_ref", error))?;
    let metadata = read_reference_metadata(&repository, &reference, id)?;
    Ok(metadata.manifest.threads.iter().filter(|thread| !thread.resolved).count())
}

struct ThreadMutationContext {
    repository: Repository,
    name: String,
    expected: Oid,
    base_oid: Oid,
    manifest: Manifest,
}

fn thread_mutation_context(
    repo_path: &str,
    id: &LocalPullRequestId,
    expected_revision_oid: &str,
) -> Result<Result<ThreadMutationContext, LocalReviewThreadRefusal>, Error> {
    let expected = canonical_oid(expected_revision_oid, NON_CANONICAL_REVISION_OID)?;
    let repository = open_repository(repo_path)?;
    let name = ref_name(id);
    let observed = match repository.find_reference(&name) {
        Ok(reference) => reference.target(),
        Err(error) if error.code() == ErrorCode::NotFound => {
            return Ok(Err(LocalReviewThreadRefusal::PullRequestMissing));
        }
        Err(error) => return Err(git_err("open_local_review_thread_ref", error)),
    };
    if observed != Some(expected) {
        return Ok(Err(LocalReviewThreadRefusal::Changed {
            expected_revision_oid: expected.to_string(),
            observed_revision_oid: observed.map(|oid| oid.to_string()),
        }));
    }
    let metadata = match read_metadata_revision(&repository, expected, id, true) {
        Ok(metadata) => metadata,
        Err(ReadFailure::Corrupt(cause)) => {
            return Ok(Err(LocalReviewThreadRefusal::Corrupt(cause)));
        }
        Err(ReadFailure::Unexpected(error)) => return Err(error),
    };
    if metadata.manifest.state != STATE_OPEN {
        return Ok(Err(LocalReviewThreadRefusal::PullRequestNotOpen));
    }
    let context = ThreadMutationContext {
        repository,
        name,
        expected,
        base_oid: metadata.base_oid,
        manifest: metadata.manifest,
    };
    Ok(Ok(context))
}

fn write_thread_mutation(
    mut context: ThreadMutationContext,
    thread: LocalReviewThread,
    environment: GitEnvironmentPolicy,
) -> Result<LocalReviewThreadMutationOutcome, Error> {
    context.manifest.schema_version = SCHEMA_VERSION;
    context.manifest.revision = match context.manifest.revision.checked_add(1) {
        Some(revision) => revision,
        None => {
            return Ok(LocalReviewThreadMutationOutcome::Refused(
                LocalReviewThreadRefusal::Corrupt(
                    LocalPullRequestCorruption::InconsistentPredecessor,
                ),
            ));
        }
    };
    validate_threads(&context.manifest.threads)?;
    let head_oid =
        canonical_manifest_oid(&context.manifest.head_oid).map_err(|failure| match failure {
            ReadFailure::Unexpected(error) => error,
            ReadFailure::Corrupt(cause) => Error::Validation { reason: cause.to_string() },
        })?;
    let parents = unique_oids(&[context.expected, context.base_oid, head_oid]);
    let metadata_oid = write_metadata_commit(&context.repository, &context.manifest, &parents)?;
    match update_local_pull_request_ref(
        &context.repository,
        &context.name,
        metadata_oid,
        Some(context.expected),
        "update_local_review_thread_ref",
        environment,
    )? {
        RefUpdateOutcome::Updated => Ok(LocalReviewThreadMutationOutcome::Updated {
            pull_request: record(&context.manifest, metadata_oid)?,
            thread: Box::new(thread),
        }),
        RefUpdateOutcome::Changed(None) => Ok(LocalReviewThreadMutationOutcome::Refused(
            LocalReviewThreadRefusal::PullRequestMissing,
        )),
        RefUpdateOutcome::Changed(observed_revision_oid) => {
            Ok(LocalReviewThreadMutationOutcome::Refused(LocalReviewThreadRefusal::Changed {
                expected_revision_oid: context.expected.to_string(),
                observed_revision_oid,
            }))
        }
        RefUpdateOutcome::Busy => {
            Ok(LocalReviewThreadMutationOutcome::Refused(LocalReviewThreadRefusal::Busy))
        }
    }
}

fn read_reference_metadata(
    repository: &Repository,
    reference: &Reference<'_>,
    id: &LocalPullRequestId,
) -> Result<MetadataRevision, Error> {
    let oid = reference.target().ok_or_else(|| Error::Validation {
        reason: "local pull request reference has no target".to_string(),
    })?;
    match read_metadata_revision(repository, oid, id, true) {
        Ok(metadata) => Ok(metadata),
        Err(ReadFailure::Unexpected(error)) => Err(error),
        Err(ReadFailure::Corrupt(cause)) => Err(Error::Validation {
            reason: format!("local pull request metadata is corrupt: {cause}"),
        }),
    }
}

fn build_local_review_anchor(
    repo_path: &str,
    manifest: &Manifest,
    file_path: &str,
    side: DiffSide,
    line: u32,
) -> Result<Option<ReviewAnchor>, Error> {
    let files = crate::diff::diff_tree_to_tree(repo_path, &manifest.base_oid, &manifest.head_oid)?;
    let in_diff = files.iter().any(|file| {
        let path_matches = match side {
            DiffSide::Old => file.old_path.as_deref() == Some(file_path),
            DiffSide::New => file.new_path.as_deref() == Some(file_path),
        };
        path_matches
            && file.hunks.iter().flat_map(|hunk| &hunk.lines).any(|candidate| match side {
                DiffSide::Old => {
                    candidate.origin != DiffLineOrigin::Addition
                        && candidate.old_lineno == Some(line)
                }
                DiffSide::New => {
                    candidate.origin != DiffLineOrigin::Deletion
                        && candidate.new_lineno == Some(line)
                }
            })
    });
    if !in_diff {
        return Ok(None);
    }
    let revision_oid = match side {
        DiffSide::Old => &manifest.base_oid,
        DiffSide::New => &manifest.head_oid,
    };
    let source = crate::RevisionBlobSource::open(repo_path)?;
    let text = match source.revision(revision_oid)?.read_blob_text(file_path)? {
        Some(text) => text,
        None => return Ok(None),
    };
    let revision = crate::RevisionText::from_text(&text)?;
    crate::build_anchor(
        &crate::AnchorRequest {
            file_path,
            side,
            line_start: line,
            line_end: line,
            base_oid: &manifest.base_oid,
            head_oid: &manifest.head_oid,
        },
        &revision,
    )
    .map(Some)
}

fn validated_comment(
    id: &str,
    author: &LocalReviewAuthor,
    body: &str,
    created_at: i64,
) -> Result<LocalReviewComment, Error> {
    validate_review_id(id)?;
    if body.len() > MAX_LOCAL_REVIEW_COMMENT_BODY_BYTES {
        return Err(Error::Validation {
            reason: "local review comment body exceeds its byte limit".to_string(),
        });
    }
    if body.is_empty() || body.as_bytes().contains(&0) || created_at < 0 {
        return Err(Error::Validation { reason: "local review comment is invalid".to_string() });
    }
    if let LocalReviewAuthor::Agent { name } = author
        && (name.is_empty()
            || name.len() > MAX_LOCAL_REVIEW_AUTHOR_NAME_BYTES
            || name.as_bytes().contains(&0)
            || name.chars().any(char::is_control))
    {
        return Err(Error::Validation { reason: "local review agent name is invalid".to_string() });
    }
    Ok(LocalReviewComment {
        id: id.to_string(),
        author: author.clone(),
        body: body.to_string(),
        created_at,
    })
}

fn validate_review_id(value: &str) -> Result<(), Error> {
    if value.is_empty()
        || value.len() > MAX_LOCAL_REVIEW_ID_BYTES
        || !value.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'_')
        })
    {
        return Err(Error::Validation { reason: "local review id is invalid".to_string() });
    }
    Ok(())
}

fn validate_threads(threads: &[LocalReviewThread]) -> Result<(), Error> {
    if threads.len() > MAX_LOCAL_REVIEW_THREADS {
        return Err(Error::Validation { reason: "local review thread limit exceeded".to_string() });
    }
    let mut thread_ids = std::collections::BTreeSet::new();
    for thread in threads {
        validate_review_id(&thread.id)?;
        crate::review_anchor::validate_anchor(&thread.anchor)?;
        match &thread.anchor_outcome {
            LocalReviewAnchorOutcome::Kept => {}
            LocalReviewAnchorOutcome::Moved { previous } => {
                crate::review_anchor::validate_anchor(previous)?;
            }
            LocalReviewAnchorOutcome::Orphaned { reason }
                if matches!(
                    reason.as_str(),
                    ORPHAN_FILE_REMOVED | ORPHAN_TARGET_CONTENT_CHANGED | ORPHAN_AMBIGUOUS_MATCH
                ) => {}
            LocalReviewAnchorOutcome::Orphaned { .. } => {
                return Err(Error::Validation {
                    reason: "local review orphan reason is invalid".to_string(),
                });
            }
        }
        if !thread_ids.insert(thread.id.as_str()) {
            return Err(Error::Validation {
                reason: "duplicate local review thread id".to_string(),
            });
        }
        if thread.comments.is_empty()
            || thread.comments.len() > MAX_LOCAL_REVIEW_COMMENTS_PER_THREAD
        {
            return Err(Error::Validation {
                reason: "local review comment count is invalid".to_string(),
            });
        }
        let mut comment_ids = std::collections::BTreeSet::new();
        for comment in &thread.comments {
            validated_comment(&comment.id, &comment.author, &comment.body, comment.created_at)?;
            if !comment_ids.insert(comment.id.as_str()) {
                return Err(Error::Validation {
                    reason: "duplicate local review comment id".to_string(),
                });
            }
        }
    }
    Ok(())
}

fn reconcile_threads(
    repo_path: &str,
    base_oid: &str,
    previous_head_oid: &str,
    next_head_oid: &str,
    mut threads: Vec<LocalReviewThread>,
) -> Result<Vec<LocalReviewThread>, Error> {
    let source = crate::RevisionBlobSource::open(repo_path)?;
    let base_reader = source.revision(base_oid)?;
    let previous_head_reader = source.revision(previous_head_oid)?;
    let next_head_reader = source.revision(next_head_oid)?;
    for thread in &mut threads {
        let previous_reader = match thread.anchor.side {
            DiffSide::Old => &base_reader,
            DiffSide::New => &previous_head_reader,
        };
        let next_reader = match thread.anchor.side {
            DiffSide::Old => &base_reader,
            DiffSide::New => &next_head_reader,
        };
        let previous_source =
            previous_reader.read_blob_text(&thread.anchor.file_path)?.ok_or_else(|| {
                Error::Validation { reason: "local review anchor source is missing".to_string() }
            })?;
        let previous = crate::RevisionText::from_text(&previous_source)?;
        let next = next_reader
            .read_blob_text(&thread.anchor.file_path)?
            .map(|text| crate::RevisionText::from_text(&text))
            .transpose()?;
        let transition = HeadTransition {
            previous_base_oid: base_oid.to_string(),
            previous_head_oid: previous_head_oid.to_string(),
            next_base_oid: base_oid.to_string(),
            next_head_oid: next_head_oid.to_string(),
            renames: Vec::new(),
        };
        let resolution = crate::reconcile_anchor(&crate::AnchorReconciliationRequest {
            anchor: &thread.anchor,
            transition: &transition,
            previous: &previous,
            next: next.as_ref(),
        })?;
        match resolution {
            AnchorResolution::Exact { anchor } => {
                thread.anchor = anchor;
                thread.anchor_outcome = LocalReviewAnchorOutcome::Kept;
            }
            AnchorResolution::Relocated { anchor, .. } => {
                let previous = std::mem::replace(&mut thread.anchor, anchor);
                thread.anchor_outcome = LocalReviewAnchorOutcome::Moved { previous };
            }
            AnchorResolution::Orphaned { previous, reason, .. } => {
                thread.anchor = previous;
                thread.anchor_outcome =
                    LocalReviewAnchorOutcome::Orphaned { reason: format!("{reason:?}") };
            }
        }
    }
    Ok(threads)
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
            reason: format!("generated {object} violates local PR object bounds"),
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
    let (manifest, canonical) = read_manifest(blob.content())?;
    if canonical != blob.content() {
        return Err(ReadFailure::Corrupt(LocalPullRequestCorruption::InvalidManifest));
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
    validate_threads(&manifest.threads)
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

fn read_manifest(bytes: &[u8]) -> Result<(Manifest, Vec<u8>), ReadFailure> {
    #[derive(Deserialize)]
    struct Version {
        schema_version: u32,
    }

    let version: Version = serde_json::from_slice(bytes)
        .map_err(|_| ReadFailure::Corrupt(LocalPullRequestCorruption::InvalidManifest))?;
    match version.schema_version {
        SCHEMA_VERSION => {
            let manifest: Manifest = serde_json::from_slice(bytes)
                .map_err(|_| ReadFailure::Corrupt(LocalPullRequestCorruption::InvalidManifest))?;
            let canonical = serialize_manifest(&manifest)?;
            Ok((manifest, canonical))
        }
        PREVIOUS_SCHEMA_VERSION => {
            let previous: ManifestV1 = serde_json::from_slice(bytes)
                .map_err(|_| ReadFailure::Corrupt(LocalPullRequestCorruption::InvalidManifest))?;
            let canonical = serde_json::to_vec(&previous).map_err(|error| {
                ReadFailure::Unexpected(Error::Validation {
                    reason: format!("local pull request manifest cannot be serialized: {error}"),
                })
            })?;
            let manifest = Manifest {
                schema_version: SCHEMA_VERSION,
                id: previous.id,
                title: previous.title,
                state: previous.state,
                base_oid: previous.base_oid,
                head_oid: previous.head_oid,
                revision: previous.revision,
                threads: Vec::new(),
                merge_oid: previous.merge_oid,
            };
            Ok((manifest, canonical))
        }
        version => {
            Err(ReadFailure::Corrupt(LocalPullRequestCorruption::UnsupportedSchema { version }))
        }
    }
}

fn serialize_manifest(manifest: &Manifest) -> Result<Vec<u8>, ReadFailure> {
    serde_json::to_vec(manifest).map_err(|error| {
        ReadFailure::Unexpected(Error::Validation {
            reason: format!("local pull request manifest cannot be serialized: {error}"),
        })
    })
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
            }));
        }
        Err(error) if error.code() == ErrorCode::NotFound => {
            return Err(ReadFailure::Corrupt(
                LocalPullRequestCorruption::MissingComparisonCommit { object },
            ));
        }
        Err(error) => {
            return Err(ReadFailure::Unexpected(git_err(
                "read_local_pull_request_comparison_header",
                error,
            )));
        }
    }
    repository.find_commit(oid).map_err(|error| match error.code() {
        ErrorCode::NotFound => {
            ReadFailure::Corrupt(LocalPullRequestCorruption::MissingComparisonCommit { object })
        }
        _ => ReadFailure::Unexpected(git_err("find_local_pull_request_comparison_commit", error)),
    })?;
    Ok(())
}

fn canonical_manifest_oid(value: &str) -> Result<Oid, ReadFailure> {
    canonical_oid(value, NON_CANONICAL_MANIFEST_OID)
        .map_err(|_| ReadFailure::Corrupt(LocalPullRequestCorruption::InvalidManifest))
}

fn record(manifest: &Manifest, oid: Oid) -> Result<LocalPullRequest, Error> {
    let id = LocalPullRequestId::parse(&manifest.id)?;
    let state = match manifest.state.as_str() {
        STATE_OPEN => LocalPullRequestState::Open,
        STATE_MERGED => LocalPullRequestState::Merged,
        _ => {
            return Err(Error::Validation {
                reason: "local pull request state is unsupported".to_string(),
            });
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
            return Ok(LocalPullRequestForMerge::Missing);
        }
        Err(error) => return Err(git_err("open_local_pull_request_ref", error)),
    };
    match read_reference(repository, &reference, id) {
        Ok(value) => Ok(LocalPullRequestForMerge::Found(value)),
        Err(ReadFailure::Corrupt(cause)) => Ok(LocalPullRequestForMerge::Corrupt(cause)),
        Err(ReadFailure::Unexpected(error)) => Err(error),
    }
}

pub(crate) fn prepare_local_pull_request_merge(
    repository: &Repository,
    current: &LocalPullRequest,
    merge_oid: Oid,
) -> Result<MarkLocalPullRequestMergedOutcome, Error> {
    let revision = match current.revision.checked_add(1) {
        Some(revision) => revision,
        None => return Ok(MarkLocalPullRequestMergedOutcome::RevisionExhausted),
    };
    let expected = canonical_oid(&current.revision_oid, NON_CANONICAL_REVISION_OID)?;
    let current_metadata = match read_metadata_revision(repository, expected, &current.id, true) {
        Ok(metadata) => metadata,
        Err(ReadFailure::Unexpected(error)) => return Err(error),
        Err(ReadFailure::Corrupt(cause)) => {
            return Ok(MarkLocalPullRequestMergedOutcome::Corrupt(cause));
        }
    };
    let manifest = Manifest {
        schema_version: SCHEMA_VERSION,
        id: current_metadata.manifest.id,
        title: current_metadata.manifest.title,
        state: STATE_MERGED.to_owned(),
        base_oid: current_metadata.manifest.base_oid,
        head_oid: current_metadata.manifest.head_oid,
        revision,
        threads: current_metadata.manifest.threads,
        merge_oid: Some(merge_oid.to_string()),
    };
    let base_oid = canonical_oid(&current.base_oid, NON_CANONICAL_REVISION_OID)?;
    let head_oid = canonical_oid(&current.head_oid, NON_CANONICAL_REVISION_OID)?;
    let parents = unique_oids(&[expected, base_oid, head_oid]);
    let metadata_oid = write_metadata_commit(repository, &manifest, &parents)?;
    Ok(MarkLocalPullRequestMergedOutcome::Prepared(metadata_oid))
}

#[cfg(test)]
#[path = "../tests/unit/local_pull_request.rs"]
mod local_pull_request_tests;
