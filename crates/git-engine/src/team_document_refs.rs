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
pub const MAX_TEAM_DOCUMENT_IDENTIFIER_LENGTH: usize = 64;
pub const MAX_TEAM_DOCUMENT_BYTES: usize = 16 * 1024 * 1024;
const SEED_MESSAGE: &str = "seed team document ref from fetched own ref";
const NON_UTF8_REF: &str = "team document ref name is not valid UTF-8";
const OVERSIZE_DOCUMENT: &str = "team document blob exceeds the size limit";
const INVALID_IDENTIFIER: &str = "team document identifier is not valid";
const INVALID_ENTRY: &str = "team document ref does not hold exactly one document blob";
const OP_PUBLISH: &str = "publish_team_document";
const OP_READ: &str = "read_team_document_updates";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamDocumentUpdate {
    pub ref_name: String,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedTeamDocumentRef {
    pub ref_name: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamDocumentReads {
    pub updates: Vec<TeamDocumentUpdate>,
    pub skipped: Vec<SkippedTeamDocumentRef>,
}

pub fn validated_team_document_identifier(identifier: &str) -> Result<(), Error> {
    let valid = !identifier.is_empty()
        && identifier.len() <= MAX_TEAM_DOCUMENT_IDENTIFIER_LENGTH
        && identifier
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_');
    if valid { Ok(()) } else { Err(Error::Validation { reason: INVALID_IDENTIFIER.to_owned() }) }
}

pub fn team_document_ref_name(document: &str, peer: &str) -> Result<String, Error> {
    local_ref(document, peer)
}

fn local_ref(document: &str, peer: &str) -> Result<String, Error> {
    validated_team_document_identifier(document)?;
    validated_team_document_identifier(peer)?;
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
    let (size, _) = repo
        .odb()
        .and_then(|odb| odb.read_header(entry.id()))
        .map_err(|error| git_err(OP_READ, error))?;
    if size > MAX_TEAM_DOCUMENT_BYTES {
        return Err(Error::Validation { reason: OVERSIZE_DOCUMENT.to_owned() });
    }
    Ok(entry.id())
}

pub fn publish_team_document(
    repo_path: &str,
    document: &str,
    peer: &str,
    bytes: &[u8],
) -> Result<String, Error> {
    if bytes.len() > MAX_TEAM_DOCUMENT_BYTES {
        return Err(Error::Validation { reason: OVERSIZE_DOCUMENT.to_owned() });
    }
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

pub fn seed_team_document_ref(
    repo_path: &str,
    remote_name: &str,
    document: &str,
    peer: &str,
) -> Result<(), Error> {
    let remote_name = validated_remote_name(remote_name)?;
    let ref_name = local_ref(document, peer)?;
    let fetched =
        format!("{FETCHED_REF_PREFIX}{remote_name}{REF_SEPARATOR}{document}{REF_SEPARATOR}{peer}");
    let repo = open_repository(repo_path)?;
    match repo.find_reference(&ref_name) {
        Ok(_) => return Ok(()),
        Err(error) if error.code() == ErrorCode::NotFound => {}
        Err(error) => return Err(git_err(OP_PUBLISH, error)),
    }
    let oid = match repo.find_reference(&fetched) {
        Ok(reference) => {
            reference.peel_to_commit().map_err(|error| git_err(OP_PUBLISH, error))?.id()
        }
        Err(error) if error.code() == ErrorCode::NotFound => return Ok(()),
        Err(error) => return Err(git_err(OP_PUBLISH, error)),
    };
    repo.reference(&ref_name, oid, false, SEED_MESSAGE)
        .map_err(|error| git_err(OP_PUBLISH, error))?;
    Ok(())
}

fn is_document_ref(name: &str, document: &str) -> bool {
    let tail = if let Some(tail) = name.strip_prefix(LOCAL_REF_PREFIX) {
        tail
    } else if let Some(tail) = name.strip_prefix(FETCHED_REF_PREFIX) {
        let Some((remote, tail)) = tail.rsplit_once(REF_SEPARATOR).and_then(|(head, peer)| {
            head.rsplit_once(REF_SEPARATOR).map(|(remote, found)| (remote, (found, peer)))
        }) else {
            return false;
        };
        return !remote.is_empty()
            && tail.0 == document
            && validated_team_document_identifier(tail.1).is_ok();
    } else {
        return false;
    };
    match tail.split_once(REF_SEPARATOR) {
        Some((found, peer)) => {
            found == document && validated_team_document_identifier(peer).is_ok()
        }
        None => false,
    }
}

fn read_update(repo: &Repository, reference: &git2::Reference<'_>) -> Result<Vec<u8>, Error> {
    let commit = reference.peel_to_commit().map_err(|error| git_err(OP_READ, error))?;
    let blob = repo.find_blob(blob_of(repo, &commit)?).map_err(|error| git_err(OP_READ, error))?;
    Ok(blob.content().to_vec())
}

pub fn read_team_document_updates(
    repo_path: &str,
    document: &str,
) -> Result<TeamDocumentReads, Error> {
    validated_team_document_identifier(document)?;
    let repo = open_repository(repo_path)?;
    let mut reads = TeamDocumentReads { updates: Vec::new(), skipped: Vec::new() };
    for prefix in [LOCAL_REF_PREFIX, FETCHED_REF_PREFIX] {
        let pattern = format!("{prefix}{FETCH_GLOB_SUFFIX}");
        let references = repo.references_glob(&pattern).map_err(|error| git_err(OP_READ, error))?;
        for reference in references {
            let reference = reference.map_err(|error| git_err(OP_READ, error))?;
            let Ok(name) = reference.name().map(str::to_owned) else {
                reads.skipped.push(SkippedTeamDocumentRef {
                    ref_name: String::from_utf8_lossy(reference.name_bytes()).into_owned(),
                    reason: NON_UTF8_REF.to_owned(),
                });
                continue;
            };
            if !is_document_ref(&name, document) {
                continue;
            }
            match read_update(&repo, &reference) {
                Ok(bytes) => reads.updates.push(TeamDocumentUpdate { ref_name: name, bytes }),
                Err(error) => reads
                    .skipped
                    .push(SkippedTeamDocumentRef { ref_name: name, reason: error.to_string() }),
            }
        }
    }
    reads.updates.sort_by(|left, right| left.ref_name.cmp(&right.ref_name));
    Ok(reads)
}
