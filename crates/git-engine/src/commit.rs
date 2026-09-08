use git2::{ErrorCode, Repository, RepositoryState};
use shared_errors::Error;
use shared_types::{CommitIdentity, CommitOutcome, CommitRequest, Signature};

use crate::repository::{git_err, open_repository};

const HEAD_REF: &str = "HEAD";
const EMPTY_MESSAGE: &str = "commit message must not be empty or contain NUL";
const INVALID_SIGNATURE: &str = "commit signature is malformed";
const ACTIVE_OPERATION: &str = "repository has an active operation or unresolved conflicts";
const EMPTY_INDEX: &str = "index has no changes relative to HEAD";
const UNBORN_AMEND: &str = "cannot amend an unborn HEAD";
const MAX_OFFSET_MINUTES: i32 = 23 * 60 + 59;

pub fn get_commit_identity(repo_path: &str) -> Result<Option<CommitIdentity>, Error> {
    let repo = open_repository(repo_path)?;
    let signature = match repo.signature() {
        Ok(signature) => signature,
        Err(error) if error.code() == ErrorCode::NotFound => return Ok(None),
        Err(error) => return Err(git_err("resolve_commit_identity", error)),
    };
    let name = signature.name().map_err(|error| git_err("commit_identity_name", error))?;
    let email = signature.email().map_err(|error| git_err("commit_identity_email", error))?;
    let when = signature.when();
    validated_signature(&Signature {
        name: name.to_string(),
        email: email.to_string(),
        timestamp: when.seconds(),
        offset_minutes: when.offset_minutes(),
    })?;
    Ok(Some(CommitIdentity { name: name.to_string(), email: email.to_string() }))
}

pub fn create_commit(repo_path: &str, request: &CommitRequest) -> Result<CommitOutcome, Error> {
    write_commit(repo_path, request, false)
}

pub fn amend_commit(repo_path: &str, request: &CommitRequest) -> Result<CommitOutcome, Error> {
    write_commit(repo_path, request, true)
}

fn write_commit(
    repo_path: &str,
    request: &CommitRequest,
    amend: bool,
) -> Result<CommitOutcome, Error> {
    if request.message.trim().is_empty() || request.message.contains('\0') {
        return Err(commit_error(EMPTY_MESSAGE));
    }
    let signature = validated_signature(&request.author)?;
    let repo = open_repository(repo_path)?;
    let mut index = repo.index().map_err(|err| git_err("repo_index", err))?;
    if repo.state() != RepositoryState::Clean || index.has_conflicts() {
        return Err(commit_error(ACTIVE_OPERATION));
    }
    let head = head_commit(&repo)?;
    if amend && head.is_none() {
        return Err(commit_error(UNBORN_AMEND));
    }
    let tree_oid = index.write_tree().map_err(|err| git_err("index_write_tree", err))?;
    let tree = repo.find_tree(tree_oid).map_err(|err| git_err("find_tree", err))?;
    let unchanged = match &head {
        Some(head) => head.tree_id() == tree_oid,
        None => tree.is_empty(),
    };
    if unchanged {
        return Err(commit_error(EMPTY_INDEX));
    }
    let oid = match (amend, head) {
        (true, Some(head)) => head
            .amend(
                Some(HEAD_REF),
                Some(&signature),
                Some(&signature),
                None,
                Some(&request.message),
                Some(&tree),
            )
            .map_err(|err| git_err("amend_commit", err))?,
        (true, None) => return Err(commit_error(UNBORN_AMEND)),
        (false, head) => {
            let parents: Vec<_> = head.iter().collect();
            repo.commit(Some(HEAD_REF), &signature, &signature, &request.message, &tree, &parents)
                .map_err(|err| git_err("create_commit", err))?
        }
    };
    Ok(CommitOutcome { commit_oid: oid.to_string() })
}

fn head_commit(repo: &Repository) -> Result<Option<git2::Commit<'_>>, Error> {
    match repo.head() {
        Ok(head) => head.peel_to_commit().map(Some).map_err(|err| git_err("head_commit", err)),
        Err(err) if err.code() == ErrorCode::UnbornBranch => Ok(None),
        Err(err) => Err(git_err("repo_head", err)),
    }
}

pub(crate) fn signature_fields_are_valid(signature: &Signature) -> bool {
    !signature.name.trim().is_empty()
        && !signature.email.trim().is_empty()
        && signature.name.trim() == signature.name
        && signature.email.trim() == signature.email
        && !signature.name.chars().any(|ch| ch.is_control() || matches!(ch, '<' | '>'))
        && !signature
            .email
            .chars()
            .any(|ch| ch.is_whitespace() || ch.is_control() || matches!(ch, '<' | '>'))
        && (-MAX_OFFSET_MINUTES..=MAX_OFFSET_MINUTES).contains(&signature.offset_minutes)
}

pub(crate) fn build_signature(
    signature: &Signature,
) -> Result<git2::Signature<'static>, git2::Error> {
    git2::Signature::new(
        &signature.name,
        &signature.email,
        &git2::Time::new(signature.timestamp, signature.offset_minutes),
    )
}

fn validated_signature(signature: &Signature) -> Result<git2::Signature<'static>, Error> {
    if !signature_fields_are_valid(signature) {
        return Err(commit_error(INVALID_SIGNATURE));
    }
    build_signature(signature).map_err(|_| commit_error(INVALID_SIGNATURE))
}

fn commit_error(detail: &str) -> Error {
    Error::Commit { detail: detail.to_string() }
}
