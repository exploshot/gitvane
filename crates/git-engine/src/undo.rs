use std::cmp::Reverse;
use std::collections::BTreeSet;

use git2::{ErrorCode, ObjectType, Oid, Reference, Repository, Signature};
use shared_errors::Error;
use shared_types::{UndoKind, UndoStep, UndoStepStatus, UndoStepsListing};

use crate::git_environment::GitEnvironmentPolicy;
use crate::repository::{git_err, open_repository};
use crate::sequence_state::repository_operation_in_progress;

pub const UNDO_REF_PREFIX: &str = "refs/ngg/undo/";
const UNDO_FAMILY: &str = "undo";
const OPERATION: &str = "undo";
const UNDO_MESSAGE_VERSION: u32 = 1;
const UNDO_MAX_STEPS: usize = 200;
const UNDO_RETENTION_DAYS: i64 = 30;
const UNDO_RETENTION_SECONDS: i64 = UNDO_RETENTION_DAYS * 24 * 60 * 60;
const MILLIS_PER_SECOND: i64 = 1_000;
const SIGNATURE_NAME: &str = "gitvane";
const SIGNATURE_EMAIL: &str = "gitvane@localhost";
const UNRESOLVED_REF: &str = "reference has neither a direct nor a symbolic target";
const MALFORMED_MANIFEST: &str = "undo entry manifest could not be parsed";
const FOREIGN_ENTRY: &str = "undo entry has no local marker";

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", tag = "type")]
enum RefValueRecord {
    Object { oid: String },
    Symbolic { target: String },
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct TrackedRef {
    name: String,
    before: Option<RefValueRecord>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    after: Option<RefValueRecord>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
enum UndoMessageStatus {
    Pending,
    Applied,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct UndoMessage {
    version: u32,
    kind: UndoKind,
    label: String,
    worktree: String,
    created_at_ms: i64,
    status: UndoMessageStatus,
    refs: Vec<TrackedRef>,
    track_stash: bool,
    #[serde(default)]
    stash_before: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    stash_after: Option<Vec<String>>,
}

struct UndoEntry {
    id: String,
    message: UndoMessage,
}

#[derive(Clone)]
struct ResolvedRef {
    name: String,
    value: Option<RefValueRecord>,
}

// NGG-4364
pub struct UndoScope {
    pub kind: UndoKind,
    pub label: String,
    pub head: bool,
    pub branches: Vec<String>,
    pub tags: Vec<String>,
    pub stash: bool,
    pub continuation: bool,
}

// NGG-4364
pub struct PendingUndo {
    ref_name: String,
    entry_id: String,
    kind: UndoKind,
    label: String,
    worktree: String,
    created_at_ms: i64,
    refs: Vec<ResolvedRef>,
    track_stash: bool,
    stash_before: Vec<String>,
}

fn git_error(error: git2::Error) -> Error {
    git_err(OPERATION, error)
}

fn invalid(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}

fn entry_id(reference: &Reference<'_>) -> Result<String, Error> {
    let name = reference.name().map_err(git_error)?;
    match name.strip_prefix(UNDO_REF_PREFIX) {
        Some(id) => Ok(id.to_owned()),
        None => Err(invalid(MALFORMED_MANIFEST)),
    }
}

fn read_entry(repo: &Repository, reference: &Reference<'_>) -> Result<UndoEntry, Error> {
    let id = entry_id(reference)?;
    if !crate::ref_ledger::marker_exists(OPERATION, repo, UNDO_FAMILY, &id)? {
        return Err(invalid(FOREIGN_ENTRY));
    }
    let commit = reference.peel_to_commit().map_err(git_error)?;
    if commit.id().to_string() != id {
        return Err(invalid(MALFORMED_MANIFEST));
    }
    let text = commit.message().map_err(git_error)?;
    let message: UndoMessage =
        serde_json::from_str(text).map_err(|_| invalid(MALFORMED_MANIFEST))?;
    if message.version != UNDO_MESSAGE_VERSION {
        return Err(invalid(MALFORMED_MANIFEST));
    }
    Ok(UndoEntry { id, message })
}

fn head_symbolic_target(repo: &Repository) -> Result<Option<String>, Error> {
    let head = repo.find_reference("HEAD").map_err(git_error)?;
    Ok(head.symbolic_target().map_err(git_error)?.map(str::to_owned))
}

fn tracked_ref_names(repo: &Repository, scope: &UndoScope) -> Result<Vec<String>, Error> {
    let mut names = BTreeSet::new();
    if scope.head {
        names.insert("HEAD".to_owned());
        if let Some(branch) = head_symbolic_target(repo)? {
            names.insert(branch);
        }
    }
    for branch in &scope.branches {
        names.insert(format!("{}{branch}", crate::ref_prefixes::LOCAL_BRANCH_REF_PREFIX));
    }
    for tag in &scope.tags {
        names.insert(format!("refs/tags/{tag}"));
    }
    Ok(names.into_iter().collect())
}

fn ref_value(reference: &Reference<'_>) -> Result<RefValueRecord, Error> {
    if let Some(target) = reference.symbolic_target().map_err(git_error)? {
        return Ok(RefValueRecord::Symbolic { target: target.to_owned() });
    }
    match reference.target() {
        Some(oid) => Ok(RefValueRecord::Object { oid: oid.to_string() }),
        None => Err(invalid(UNRESOLVED_REF)),
    }
}

fn read_ref_value(repo: &Repository, name: &str) -> Result<Option<RefValueRecord>, Error> {
    match repo.find_reference(name) {
        Ok(reference) => Ok(Some(ref_value(&reference)?)),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
        Err(error) => Err(git_error(error)),
    }
}

fn resolve_refs(repo: &Repository, scope: &UndoScope) -> Result<Vec<ResolvedRef>, Error> {
    tracked_ref_names(repo, scope)?
        .into_iter()
        .map(|name| Ok(ResolvedRef { value: read_ref_value(repo, &name)?, name }))
        .collect()
}

fn stash_oids(repo: &mut Repository) -> Result<Vec<String>, Error> {
    let mut oids = Vec::new();
    repo.stash_foreach(|_, _, oid| {
        oids.push(oid.to_string());
        true
    })
    .map_err(git_error)?;
    Ok(oids)
}

fn peel_to_commit(repo: &Repository, oid: Oid) -> Result<Option<Oid>, Error> {
    let object = match repo.find_object(oid, None) {
        Ok(object) => object,
        Err(error) if error.code() == ErrorCode::NotFound => return Ok(None),
        Err(error) => return Err(git_error(error)),
    };
    match object.peel(ObjectType::Commit) {
        Ok(commit) => Ok(Some(commit.id())),
        Err(error)
            if matches!(
                error.code(),
                ErrorCode::Peel | ErrorCode::InvalidSpec | ErrorCode::NotFound
            ) =>
        {
            Ok(None)
        }
        Err(error) => Err(git_error(error)),
    }
}

fn entry_parents(
    repo: &Repository,
    refs: &[ResolvedRef],
    stash: &[String],
) -> Result<Vec<Oid>, Error> {
    let mut parents = BTreeSet::new();
    for resolved in refs {
        if let Some(RefValueRecord::Object { oid }) = &resolved.value {
            let oid = Oid::from_str(oid).map_err(git_error)?;
            if let Some(commit) = peel_to_commit(repo, oid)? {
                parents.insert(commit);
            }
        }
    }
    for oid in stash {
        parents.insert(Oid::from_str(oid).map_err(git_error)?);
    }
    Ok(parents.into_iter().collect())
}

fn empty_tree(repo: &Repository) -> Result<git2::Tree<'_>, Error> {
    let oid = repo.treebuilder(None).map_err(git_error)?.write().map_err(git_error)?;
    repo.find_tree(oid).map_err(git_error)
}

fn write_entry_commit(
    repo: &Repository,
    message: &UndoMessage,
    refs: &[ResolvedRef],
    stash: &[String],
) -> Result<(Oid, String), Error> {
    let parent_oids = entry_parents(repo, refs, stash)?;
    let parents: Vec<git2::Commit<'_>> = parent_oids
        .iter()
        .map(|oid| repo.find_commit(*oid))
        .collect::<Result<_, _>>()
        .map_err(git_error)?;
    let parent_refs: Vec<&git2::Commit<'_>> = parents.iter().collect();
    let tree = empty_tree(repo)?;
    let signature = Signature::now(SIGNATURE_NAME, SIGNATURE_EMAIL).map_err(git_error)?;
    let text = serde_json::to_string(message)
        .map_err(|error| Error::Validation { reason: error.to_string() })?;
    let commit =
        repo.commit(None, &signature, &signature, &text, &tree, &parent_refs).map_err(git_error)?;
    crate::ref_ledger::sync_objects(OPERATION, repo, commit, &tree)?;
    let id = commit.to_string();
    crate::ref_ledger::mark(OPERATION, repo, UNDO_FAMILY, &id)?;
    let name = format!("{UNDO_REF_PREFIX}{id}");
    match repo.reference(&name, commit, false, "undo entry") {
        Err(error) if error.code() != ErrorCode::Exists => return Err(git_error(error)),
        _ => {}
    }
    crate::ref_ledger::sync_with_parents(
        OPERATION,
        repo,
        &crate::ref_ledger::marker_path(repo, UNDO_FAMILY, &id),
    )?;
    crate::ref_ledger::sync_with_parents(OPERATION, repo, &repo.commondir().join(&name))?;
    Ok((commit, name))
}

fn drop_pending(
    repo: &Repository,
    ref_name: &str,
    entry_id: &str,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    match repo.find_reference(ref_name) {
        Ok(reference) => {
            crate::ref_transaction::delete_reference(repo, &reference, environment)?;
            crate::ref_ledger::remove_marker(OPERATION, repo, UNDO_FAMILY, entry_id)
        }
        Err(error) if error.code() == ErrorCode::NotFound => Ok(()),
        Err(error) => Err(git_error(error)),
    }
}

fn pending_matches_current(repo: &mut Repository, message: &UndoMessage) -> Result<bool, Error> {
    for tracked in &message.refs {
        if read_ref_value(repo, &tracked.name)? != tracked.before {
            return Ok(false);
        }
    }
    if message.track_stash && stash_oids(repo)? != message.stash_before {
        return Ok(false);
    }
    Ok(true)
}

fn cleanup_stale_pending(
    repo: &mut Repository,
    identity: &str,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let mut candidates = Vec::new();
    {
        let references = crate::ref_ledger::refs_glob(OPERATION, repo, UNDO_REF_PREFIX)?;
        for reference in &references {
            let Ok(entry) = read_entry(repo, reference) else {
                continue;
            };
            if entry.message.worktree != identity
                || entry.message.status != UndoMessageStatus::Pending
            {
                continue;
            }
            let ref_name = reference.name().map_err(git_error)?.to_owned();
            candidates.push((ref_name, entry));
        }
    }
    for (ref_name, entry) in candidates {
        if pending_matches_current(repo, &entry.message)? {
            drop_pending(repo, &ref_name, &entry.id, environment)?;
        }
    }
    Ok(())
}

fn find_latest_pending(
    repo: &Repository,
    identity: &str,
) -> Result<Option<(String, UndoMessage)>, Error> {
    let mut best: Option<(String, UndoMessage)> = None;
    for reference in crate::ref_ledger::refs_glob(OPERATION, repo, UNDO_REF_PREFIX)? {
        let Ok(entry) = read_entry(repo, &reference) else {
            continue;
        };
        if entry.message.worktree != identity || entry.message.status != UndoMessageStatus::Pending
        {
            continue;
        }
        let ref_name = reference.name().map_err(git_error)?.to_owned();
        let newer = match &best {
            Some((_, current)) => entry.message.created_at_ms > current.created_at_ms,
            None => true,
        };
        if newer {
            best = Some((ref_name, entry.message));
        }
    }
    Ok(best)
}

fn prune(
    repo: &Repository,
    keep: &BTreeSet<String>,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let now = crate::ref_ledger::unix_now()?;
    let mut entries = Vec::new();
    for reference in crate::ref_ledger::refs_glob(OPERATION, repo, UNDO_REF_PREFIX)? {
        if let Ok(entry) = read_entry(repo, &reference) {
            entries.push((entry.message.created_at_ms / MILLIS_PER_SECOND, entry));
        }
    }
    let evicted = crate::ref_ledger::recency_budget(
        entries,
        UNDO_RETENTION_SECONDS,
        UNDO_MAX_STEPS,
        now,
        |entry: &UndoEntry| entry.id.as_str(),
        keep,
    );
    for entry in evicted {
        let ref_name = format!("{UNDO_REF_PREFIX}{}", entry.id);
        drop_pending(repo, &ref_name, &entry.id, environment)?;
    }
    Ok(())
}

// NGG-4364: Ok(None) tracks nothing; caller still runs the operation.
pub fn begin_undo(
    repo_path: &str,
    scope: UndoScope,
    environment: GitEnvironmentPolicy,
) -> Result<Option<PendingUndo>, Error> {
    let mut repo = open_repository(repo_path)?;
    let identity = crate::ref_ledger::worktree_identity(&repo);
    if scope.continuation {
        if !repository_operation_in_progress(&repo)? {
            return Ok(None);
        }
        let Some((ref_name, message)) = find_latest_pending(&repo, &identity)? else {
            return Ok(None);
        };
        let entry_id = match ref_name.strip_prefix(UNDO_REF_PREFIX) {
            Some(id) => id.to_owned(),
            None => return Err(invalid(MALFORMED_MANIFEST)),
        };
        return Ok(Some(PendingUndo {
            ref_name,
            entry_id,
            kind: message.kind,
            label: message.label,
            worktree: message.worktree,
            created_at_ms: message.created_at_ms,
            refs: message
                .refs
                .iter()
                .map(|tracked| ResolvedRef {
                    name: tracked.name.clone(),
                    value: tracked.before.clone(),
                })
                .collect(),
            track_stash: message.track_stash,
            stash_before: message.stash_before,
        }));
    }
    let refs = resolve_refs(&repo, &scope)?;
    if refs.is_empty() && !scope.stash {
        return Ok(None);
    }
    let stash_before = match scope.stash {
        true => stash_oids(&mut repo)?,
        false => Vec::new(),
    };
    cleanup_stale_pending(&mut repo, &identity, environment)?;
    let created_at_ms = crate::ref_ledger::unix_now_ms()?;
    let message = UndoMessage {
        version: UNDO_MESSAGE_VERSION,
        kind: scope.kind,
        label: scope.label.clone(),
        worktree: identity.clone(),
        created_at_ms,
        status: UndoMessageStatus::Pending,
        refs: refs
            .iter()
            .map(|resolved| TrackedRef {
                name: resolved.name.clone(),
                before: resolved.value.clone(),
                after: None,
            })
            .collect(),
        track_stash: scope.stash,
        stash_before: stash_before.clone(),
        stash_after: None,
    };
    let (oid, ref_name) = write_entry_commit(&repo, &message, &refs, &stash_before)?;
    let entry_id = oid.to_string();
    prune(&repo, &BTreeSet::from([entry_id.clone()]), environment)?;
    Ok(Some(PendingUndo {
        ref_name,
        entry_id,
        kind: scope.kind,
        label: scope.label,
        worktree: identity,
        created_at_ms,
        refs,
        track_stash: scope.stash,
        stash_before,
    }))
}

// NGG-4364: a failure here never changes the mutation's own result.
pub fn finish_undo(
    repo_path: &str,
    pending: PendingUndo,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let mut repo = open_repository(repo_path)?;
    let after_refs: Vec<ResolvedRef> = pending
        .refs
        .iter()
        .map(|resolved| {
            Ok(ResolvedRef {
                name: resolved.name.clone(),
                value: read_ref_value(&repo, &resolved.name)?,
            })
        })
        .collect::<Result<_, Error>>()?;
    let stash_after = match pending.track_stash {
        true => Some(stash_oids(&mut repo)?),
        false => None,
    };
    let refs_unchanged =
        after_refs.iter().zip(&pending.refs).all(|(after, before)| after.value == before.value);
    let stash_unchanged = match &stash_after {
        Some(after) => after == &pending.stash_before,
        None => true,
    };
    if refs_unchanged && stash_unchanged {
        return drop_pending(&repo, &pending.ref_name, &pending.entry_id, environment);
    }
    let message = UndoMessage {
        version: UNDO_MESSAGE_VERSION,
        kind: pending.kind,
        label: pending.label.clone(),
        worktree: pending.worktree.clone(),
        created_at_ms: pending.created_at_ms,
        status: UndoMessageStatus::Applied,
        refs: pending
            .refs
            .iter()
            .zip(&after_refs)
            .map(|(before, after)| TrackedRef {
                name: before.name.clone(),
                before: before.value.clone(),
                after: after.value.clone(),
            })
            .collect(),
        track_stash: pending.track_stash,
        stash_before: pending.stash_before.clone(),
        stash_after: stash_after.clone(),
    };
    let mut all_refs = pending.refs.clone();
    all_refs.extend(after_refs);
    let mut stash_union = pending.stash_before.clone();
    if let Some(after) = stash_after {
        stash_union.extend(after);
    }
    let (new_oid, _) = write_entry_commit(&repo, &message, &all_refs, &stash_union)?;
    drop_pending(&repo, &pending.ref_name, &pending.entry_id, environment)?;
    prune(&repo, &BTreeSet::from([new_oid.to_string()]), environment)
}

pub fn list_undo_steps(repo_path: &str) -> Result<UndoStepsListing, Error> {
    let mut repo = open_repository(repo_path)?;
    let identity = crate::ref_ledger::worktree_identity(&repo);
    let mut unreadable_entries = Vec::new();
    let mut readable = Vec::new();
    {
        let references = crate::ref_ledger::refs_glob(OPERATION, &repo, UNDO_REF_PREFIX)?;
        for reference in &references {
            match read_entry(&repo, reference) {
                Ok(entry) => readable.push(entry),
                Err(_) => unreadable_entries.push(entry_id(reference)?),
            }
        }
    }
    let mut entries = Vec::new();
    for entry in readable {
        if entry.message.worktree != identity {
            continue;
        }
        let status = match entry.message.status {
            UndoMessageStatus::Applied => UndoStepStatus::Applied,
            UndoMessageStatus::Pending => {
                if pending_matches_current(&mut repo, &entry.message)? {
                    continue;
                }
                match repository_operation_in_progress(&repo)? {
                    true => UndoStepStatus::Pending,
                    false => UndoStepStatus::Interrupted,
                }
            }
        };
        entries.push(UndoStep {
            entry_id: entry.id,
            kind: entry.message.kind,
            label: entry.message.label,
            worktree_path: entry.message.worktree,
            created_at_ms: entry.message.created_at_ms,
            status,
        });
    }
    entries.sort_by_key(|step| Reverse(step.created_at_ms));
    Ok(UndoStepsListing { entries, unreadable_entries })
}

pub(crate) fn delete_all_undo_steps(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
) -> Result<usize, Error> {
    let mut removed = 0usize;
    for reference in crate::ref_ledger::refs_glob(OPERATION, repo, UNDO_REF_PREFIX)? {
        let id = entry_id(&reference)?;
        crate::ref_transaction::delete_reference(repo, &reference, environment)?;
        crate::ref_ledger::remove_marker(OPERATION, repo, UNDO_FAMILY, &id)?;
        removed += 1;
    }
    Ok(removed)
}
