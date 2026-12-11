use git2::{ErrorCode, FileMode, Oid, Repository, Signature};
use shared_errors::Error;

use crate::credentials::{CredentialSource, RemoteIntent};
use crate::remotes::{
    DetachedPush, FetchOutcome, FetchRequest, TransportCheckpointPhase, effective_remote_url,
    fetch_remote, push_commit_to_url, validated_remote_name,
};
use crate::repository::{git_err, open_repository};

pub(crate) const LOCAL_REF_PREFIX: &str = "refs/gitvane/team/";
const FETCHED_REF_PREFIX: &str = "refs/gitvane/team-remotes/";
const REF_SEPARATOR: &str = "/";
const FETCH_GLOB_SUFFIX: &str = "*";
const FETCH_FORCE_PREFIX: &str = "+";
const FETCH_DESTINATION_SEPARATOR: &str = ":";
const DOCUMENT_ENTRY: &str = "document.loro";
const COMMIT_MESSAGE: &str = "team document update";
const SIGNATURE_NAME: &str = "gitvane";
const SIGNATURE_EMAIL: &str = "gitvane@localhost";
const MAX_IDENTIFIER_LENGTH: usize = 64;
const INVALID_IDENTIFIER: &str = "team document identifier is not valid";
const INVALID_ENTRY: &str = "team document ref does not hold exactly one document blob";
const OP_PUBLISH: &str = "publish_team_document";
const OP_READ: &str = "read_team_document_updates";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamDocumentUpdate {
    pub ref_name: String,
    pub bytes: Vec<u8>,
}

fn validated_identifier(identifier: &str) -> Result<(), Error> {
    let valid = !identifier.is_empty()
        && identifier.len() <= MAX_IDENTIFIER_LENGTH
        && identifier
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_');
    if valid { Ok(()) } else { Err(Error::Validation { reason: INVALID_IDENTIFIER.to_owned() }) }
}

fn local_ref(document: &str, peer: &str) -> Result<String, Error> {
    validated_identifier(document)?;
    validated_identifier(peer)?;
    Ok(format!("{LOCAL_REF_PREFIX}{document}{REF_SEPARATOR}{peer}"))
}

fn blob_of(repo: &Repository, commit: &git2::Commit<'_>) -> Result<Oid, Error> {
    let tree = commit.tree().map_err(|error| git_err(OP_READ, error))?;
    if tree.len() != 1 {
        return Err(Error::Validation { reason: INVALID_ENTRY.to_owned() });
    }
    let entry = tree
        .get_name(DOCUMENT_ENTRY)
        .ok_or_else(|| Error::Validation { reason: INVALID_ENTRY.to_owned() })?;
    repo.find_blob(entry.id()).map_err(|error| git_err(OP_READ, error))?;
    Ok(entry.id())
}

pub fn publish_team_document(
    repo_path: &str,
    document: &str,
    peer: &str,
    bytes: &[u8],
) -> Result<String, Error> {
    let ref_name = local_ref(document, peer)?;
    let repo = open_repository(repo_path)?;
    let blob = repo.blob(bytes).map_err(|error| git_err(OP_PUBLISH, error))?;
    let parent = match repo.find_reference(&ref_name) {
        Ok(reference) => {
            Some(reference.peel_to_commit().map_err(|error| git_err(OP_PUBLISH, error))?)
        }
        Err(error) if error.code() == ErrorCode::NotFound => None,
        Err(error) => return Err(git_err(OP_PUBLISH, error)),
    };
    if let Some(parent) = &parent
        && blob_of(&repo, parent)? == blob
    {
        return Ok(parent.id().to_string());
    }
    let mut builder = repo.treebuilder(None).map_err(|error| git_err(OP_PUBLISH, error))?;
    builder
        .insert(DOCUMENT_ENTRY, blob, FileMode::Blob.into())
        .map_err(|error| git_err(OP_PUBLISH, error))?;
    let tree_oid = builder.write().map_err(|error| git_err(OP_PUBLISH, error))?;
    let tree = repo.find_tree(tree_oid).map_err(|error| git_err(OP_PUBLISH, error))?;
    let signature = Signature::now(SIGNATURE_NAME, SIGNATURE_EMAIL)
        .map_err(|error| git_err(OP_PUBLISH, error))?;
    let parents: Vec<&git2::Commit<'_>> = parent.iter().collect();
    let commit = repo
        .commit(Some(&ref_name), &signature, &signature, COMMIT_MESSAGE, &tree, &parents)
        .map_err(|error| git_err(OP_PUBLISH, error))?;
    Ok(commit.to_string())
}

pub fn push_team_document(
    repo_path: &str,
    remote_name: &str,
    document: &str,
    peer: &str,
    source: &dyn CredentialSource,
    checkpoint: &dyn Fn(TransportCheckpointPhase) -> Result<(), Error>,
    environment: crate::GitEnvironmentPolicy,
) -> Result<(), Error> {
    let ref_name = local_ref(document, peer)?;
    let remote_name = validated_remote_name(remote_name)?;
    let repo = open_repository(repo_path)?;
    let oid = repo
        .find_reference(&ref_name)
        .and_then(|reference| reference.peel_to_commit())
        .map_err(|error| git_err(OP_PUBLISH, error))?
        .id();
    let url =
        effective_remote_url(&repo, repo_path, &remote_name, environment, RemoteIntent::Push)?;
    push_commit_to_url(
        &repo,
        DetachedPush { repo_path, url: &url, oid, destination_ref: &ref_name, environment },
        source,
        checkpoint,
    )
}

pub fn fetch_team_documents(
    repo_path: &str,
    remote_name: &str,
    source: &dyn CredentialSource,
    environment: crate::GitEnvironmentPolicy,
) -> Result<FetchOutcome, Error> {
    let remote_name = validated_remote_name(remote_name)?;
    let refspec = format!(
        "{FETCH_FORCE_PREFIX}{LOCAL_REF_PREFIX}{FETCH_GLOB_SUFFIX}{FETCH_DESTINATION_SEPARATOR}{FETCHED_REF_PREFIX}{remote_name}{REF_SEPARATOR}{FETCH_GLOB_SUFFIX}"
    );
    fetch_remote(
        repo_path,
        &FetchRequest { remote_name, refspecs: vec![refspec], prune: true, download_tags: false },
        source,
        environment,
    )
}

pub fn read_team_document_updates(
    repo_path: &str,
    document: &str,
) -> Result<Vec<TeamDocumentUpdate>, Error> {
    validated_identifier(document)?;
    let repo = open_repository(repo_path)?;
    let patterns = [
        format!("{LOCAL_REF_PREFIX}{document}{REF_SEPARATOR}*"),
        format!("{FETCHED_REF_PREFIX}*{REF_SEPARATOR}{document}{REF_SEPARATOR}*"),
    ];
    let mut updates = Vec::new();
    for pattern in &patterns {
        let references = repo.references_glob(pattern).map_err(|error| git_err(OP_READ, error))?;
        for reference in references {
            let reference = reference.map_err(|error| git_err(OP_READ, error))?;
            let name = reference
                .name()
                .ok_or_else(|| Error::Validation { reason: INVALID_ENTRY.to_owned() })?
                .to_owned();
            let commit = reference.peel_to_commit().map_err(|error| git_err(OP_READ, error))?;
            let blob = repo
                .find_blob(blob_of(&repo, &commit)?)
                .map_err(|error| git_err(OP_READ, error))?;
            updates.push(TeamDocumentUpdate { ref_name: name, bytes: blob.content().to_vec() });
        }
    }
    updates.sort_by(|left, right| left.ref_name.cmp(&right.ref_name));
    Ok(updates)
}
