use git2::{ErrorCode, FileMode, Oid, Repository, Signature};
use shared_errors::{Error, TeamDocumentRejection};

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
const REMOTE_ESCAPE_MARKER: &str = "%";
const ESCAPED_REMOTE_ESCAPE_MARKER: &str = "%25";
const ESCAPED_REF_SEPARATOR: &str = "%2F";
const OP_PUBLISH: &str = "publish_team_document";
const OP_READ: &str = "read_team_document_updates";
const OP_PRUNE: &str = "prune_team_document_refs";
const MAX_REF_SEGMENT_BYTES: usize = 255;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TeamDocumentUpdate {
    pub ref_name: String,
    pub peer: String,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SkippedTeamDocumentRef {
    pub ref_name: String,
    pub peer: Option<String>,
    pub reason: TeamDocumentRejection,
    pub cause: Option<String>,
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
    if valid {
        Ok(())
    } else {
        Err(Error::TeamDocument { reason: TeamDocumentRejection::InvalidIdentifier })
    }
}

fn local_ref(document: &str, peer: &str) -> Result<String, Error> {
    validated_team_document_identifier(document)?;
    validated_team_document_identifier(peer)?;
    Ok(format!("{LOCAL_REF_PREFIX}{document}{REF_SEPARATOR}{peer}"))
}

fn fetched_ref_prefix(remote_name: &str) -> Result<String, Error> {
    let escaped = remote_name
        .replace(REMOTE_ESCAPE_MARKER, ESCAPED_REMOTE_ESCAPE_MARKER)
        .replace(REF_SEPARATOR, ESCAPED_REF_SEPARATOR);
    if escaped.len() > MAX_REF_SEGMENT_BYTES {
        return Err(Error::TeamDocument { reason: TeamDocumentRejection::RemoteNameTooLong });
    }
    Ok(format!("{FETCHED_REF_PREFIX}{escaped}{REF_SEPARATOR}"))
}

fn has_unescaped_marker(segment: &str) -> bool {
    let mut rest = segment;
    while let Some(index) = rest.find(REMOTE_ESCAPE_MARKER) {
        let tail = &rest[index..];
        match tail
            .strip_prefix(ESCAPED_REMOTE_ESCAPE_MARKER)
            .or_else(|| tail.strip_prefix(ESCAPED_REF_SEPARATOR))
        {
            Some(next) => rest = next,
            None => return true,
        }
    }
    false
}

fn prune_unescaped_remote_refs(repo_path: &str) -> Result<(), Error> {
    let repo = open_repository(repo_path)?;
    let pattern = format!("{FETCHED_REF_PREFIX}{FETCH_GLOB_SUFFIX}");
    let mut stale = Vec::new();
    for reference in repo.references_glob(&pattern).map_err(|error| git_err(OP_PRUNE, error))? {
        let reference = reference.map_err(|error| git_err(OP_PRUNE, error))?;
        let name = String::from_utf8_lossy(reference.name_bytes()).into_owned();
        let Some(tail) = name.strip_prefix(FETCHED_REF_PREFIX) else {
            continue;
        };
        let segment = match tail.split_once(REF_SEPARATOR) {
            Some((segment, _)) => segment,
            None => tail,
        };
        if has_unescaped_marker(segment) {
            stale.push(reference);
        }
    }
    for mut reference in stale {
        reference.delete().map_err(|error| git_err(OP_PRUNE, error))?;
    }
    Ok(())
}

fn blob_of(repo: &Repository, commit: &git2::Commit<'_>) -> Result<Oid, Error> {
    let tree = commit.tree().map_err(|error| git_err(OP_READ, error))?;
    if tree.len() != 1 {
        return Err(Error::TeamDocument { reason: TeamDocumentRejection::InvalidEntry });
    }
    let entry = tree
        .get_name(DOCUMENT_ENTRY)
        .ok_or(Error::TeamDocument { reason: TeamDocumentRejection::InvalidEntry })?;
    let (size, _) = repo
        .odb()
        .and_then(|odb| odb.read_header(entry.id()))
        .map_err(|error| git_err(OP_READ, error))?;
    if size > MAX_TEAM_DOCUMENT_BYTES {
        return Err(Error::TeamDocument { reason: TeamDocumentRejection::TooLarge });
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
        return Err(Error::TeamDocument { reason: TeamDocumentRejection::TooLarge });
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
        "{FETCH_FORCE_PREFIX}{LOCAL_REF_PREFIX}{FETCH_GLOB_SUFFIX}{FETCH_DESTINATION_SEPARATOR}{}{FETCH_GLOB_SUFFIX}",
        fetched_ref_prefix(&remote_name)?
    );
    let outcome = fetch_remote(
        repo_path,
        &FetchRequest { remote_name, refspecs: vec![refspec], prune: true, download_tags: false },
        source,
        environment,
    )?;
    prune_unescaped_remote_refs(repo_path)?;
    Ok(outcome)
}

pub fn seed_team_document_ref(
    repo_path: &str,
    remote_name: &str,
    document: &str,
    peer: &str,
) -> Result<(), Error> {
    let remote_name = validated_remote_name(remote_name)?;
    let ref_name = local_ref(document, peer)?;
    let fetched = format!("{}{document}{REF_SEPARATOR}{peer}", fetched_ref_prefix(&remote_name)?);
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

fn document_ref_peer<'a>(name: &'a str, document: &str) -> Option<&'a str> {
    let tail = match name.strip_prefix(LOCAL_REF_PREFIX) {
        Some(tail) => tail,
        None => {
            let (remote, tail) =
                name.strip_prefix(FETCHED_REF_PREFIX)?.split_once(REF_SEPARATOR)?;
            if remote.is_empty() {
                return None;
            }
            tail
        }
    };
    let (found, peer) = tail.split_once(REF_SEPARATOR)?;
    (found == document && validated_team_document_identifier(peer).is_ok()).then_some(peer)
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
                    peer: None,
                    reason: TeamDocumentRejection::NonUtf8Ref,
                    cause: None,
                });
                continue;
            };
            let Some(peer) = document_ref_peer(&name, document).map(str::to_owned) else {
                continue;
            };
            match read_update(&repo, &reference) {
                Ok(bytes) => reads.updates.push(TeamDocumentUpdate { ref_name: name, peer, bytes }),
                Err(error) => {
                    let (reason, cause) = match error {
                        Error::TeamDocument { reason } => (reason, None),
                        other => (TeamDocumentRejection::UnreadableRef, Some(other.to_string())),
                    };
                    reads.skipped.push(SkippedTeamDocumentRef {
                        ref_name: name,
                        peer: Some(peer),
                        reason,
                        cause,
                    });
                }
            }
        }
    }
    reads.updates.sort_by(|left, right| left.ref_name.cmp(&right.ref_name));
    Ok(reads)
}
