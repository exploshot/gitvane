use std::cmp::Reverse;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use git2::{ErrorCode, ObjectType, Oid, Reference, Repository, RepositoryState, Signature};
use shared_errors::Error;
use shared_types::{UndoKind, UndoStep, UndoStepStatus, UndoStepsListing};

use crate::git_environment::GitEnvironmentPolicy;
use crate::ref_ledger::{UNDO_REF_PREFIX, UNDO_TAG_REF_PREFIX};
use crate::repository::{git_err, open_repository};
use crate::sequence_state::{SEQUENCE_START_PATH, pending_sequence, sequence_file_start};

const HEAD_REF: &str = "HEAD";
const REBASE_START_PATHS: [&str; 2] = ["rebase-merge/orig-head", "rebase-apply/orig-head"];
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
    stays_open_while_paused: bool,
}

fn git_error(error: git2::Error) -> Error {
    git_err(OPERATION, error)
}

fn invalid(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}

fn paused(repo: &Repository) -> Result<bool, Error> {
    Ok(repo.state() != RepositoryState::Clean || pending_sequence(repo)?.is_some())
}

fn pause_origin(repo: &Repository) -> Result<Option<Oid>, Error> {
    let recorded: &[&str] = match repo.state() {
        RepositoryState::Bisect => return Ok(None),
        RepositoryState::Merge => &[],
        RepositoryState::Rebase
        | RepositoryState::RebaseInteractive
        | RepositoryState::RebaseMerge
        | RepositoryState::ApplyMailbox
        | RepositoryState::ApplyMailboxOrRebase => &REBASE_START_PATHS,
        _ => &[SEQUENCE_START_PATH],
    };
    for name in recorded {
        if let Some(start) = sequence_file_start(repo, name)? {
            return Oid::from_str(start.trim()).map(Some).map_err(git_error);
        }
    }
    match repo.refname_to_id(HEAD_REF) {
        Ok(head) => Ok(Some(head)),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
        Err(error) => Err(git_error(error)),
    }
}

fn starts_at(message: &UndoMessage, origin: Oid) -> bool {
    let mut name = HEAD_REF;
    for _ in &message.refs {
        let Some(tracked) = message.refs.iter().find(|tracked| tracked.name == name) else {
            return false;
        };
        match &tracked.before {
            Some(RefValueRecord::Symbolic { target }) => name = target,
            Some(RefValueRecord::Object { oid }) => return *oid == origin.to_string(),
            None => return false,
        }
    }
    false
}

fn entry_id(reference: &Reference<'_>) -> Result<String, Error> {
    let name = reference.name().map_err(git_error)?;
    match name.strip_prefix(UNDO_REF_PREFIX) {
        Some(id) => Ok(id.to_owned()),
        None => Err(invalid(MALFORMED_MANIFEST)),
    }
}

fn read_entry(repo: &Repository, reference: &Reference<'_>) -> Result<Option<UndoEntry>, Error> {
    let id = entry_id(reference)?;
    if !crate::ref_ledger::marker_exists(OPERATION, repo, UNDO_FAMILY, &id)? {
        return Ok(None);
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
    Ok(Some(UndoEntry { id, message }))
}

fn read_entry_tolerant(repo: &Repository, reference: &Reference<'_>) -> Option<UndoEntry> {
    match read_entry(repo, reference) {
        Ok(entry) => entry,
        Err(error) => {
            tracing::warn!(%error, "undo entry unreadable");
            None
        }
    }
}

fn symbolic_chain(repo: &Repository, start: &str) -> Result<Vec<String>, Error> {
    let mut chain = Vec::new();
    let mut seen = BTreeSet::new();
    let mut current = start.to_owned();
    loop {
        if !seen.insert(current.clone()) {
            break;
        }
        let reference = match repo.find_reference(&current) {
            Ok(reference) => reference,
            Err(error) if error.code() == ErrorCode::NotFound => break,
            Err(error) => return Err(git_error(error)),
        };
        match reference.symbolic_target().map_err(git_error)? {
            Some(target) => {
                chain.push(target.to_owned());
                current = target.to_owned();
            }
            None => break,
        }
    }
    Ok(chain)
}

fn tracked_ref_names(repo: &Repository, scope: &UndoScope) -> Result<Vec<String>, Error> {
    let mut names = BTreeSet::new();
    if scope.head {
        names.insert(HEAD_REF.to_owned());
        for name in symbolic_chain(repo, HEAD_REF)? {
            names.insert(name);
        }
    }
    for branch in &scope.branches {
        names.insert(format!("{}{branch}", crate::ref_prefixes::LOCAL_BRANCH_REF_PREFIX));
    }
    if scope.kind == UndoKind::RenameBranch
        && symbolic_chain(repo, HEAD_REF)?.iter().any(|name| names.contains(name))
    {
        names.insert(HEAD_REF.to_owned());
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
        Err(error) if matches!(error.code(), ErrorCode::NotFound | ErrorCode::InvalidSpec) => {
            Ok(None)
        }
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
        let oid = Oid::from_str(oid).map_err(git_error)?;
        if let Some(commit) = peel_to_commit(repo, oid)? {
            parents.insert(commit);
        }
    }
    Ok(parents.into_iter().collect())
}

fn empty_tree(repo: &Repository) -> Result<git2::Tree<'_>, Error> {
    let oid = repo.treebuilder(None).map_err(git_error)?.write().map_err(git_error)?;
    repo.find_tree(oid).map_err(git_error)
}

fn tag_protection_oids(repo: &Repository, refs: &[ResolvedRef]) -> Result<Vec<Oid>, Error> {
    let mut oids = BTreeSet::new();
    for resolved in refs {
        if let Some(RefValueRecord::Object { oid }) = &resolved.value {
            let oid = Oid::from_str(oid).map_err(git_error)?;
            match repo.find_object(oid, None) {
                Ok(object) => {
                    if object.kind() != Some(ObjectType::Commit) {
                        oids.insert(oid);
                    }
                }
                Err(error) if error.code() == ErrorCode::NotFound => {}
                Err(error) => return Err(git_error(error)),
            }
        }
    }
    Ok(oids.into_iter().collect())
}

fn tag_protection_prefix(id: &str) -> String {
    format!("{UNDO_TAG_REF_PREFIX}{id}/")
}

fn protect_tag_objects(repo: &Repository, id: &str, oids: &[Oid]) -> Result<Vec<PathBuf>, Error> {
    let prefix = tag_protection_prefix(id);
    let mut paths = Vec::new();
    for (index, oid) in oids.iter().enumerate() {
        let name = format!("{prefix}{index}");
        match repo.reference(&name, *oid, false, "undo entry tag") {
            Err(error) if error.code() != ErrorCode::Exists => return Err(git_error(error)),
            _ => {}
        }
        paths.push(repo.commondir().join(&name));
    }
    Ok(paths)
}

fn drop_tag_protection(repo: &Repository, id: &str, environment: GitEnvironmentPolicy) {
    let references = match crate::ref_ledger::refs_glob(OPERATION, repo, &tag_protection_prefix(id))
    {
        Ok(references) => references,
        Err(error) => {
            tracing::warn!(%error, "undo tag protection refs not listed");
            return;
        }
    };
    for reference in references {
        if let Err(error) =
            crate::ref_transaction::delete_reference_no_hook(repo, &reference, environment)
        {
            tracing::warn!(%error, "undo tag protection ref not removed");
        }
    }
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
    let tag_oids = tag_protection_oids(repo, refs)?;
    let tag_paths = protect_tag_objects(repo, &id, &tag_oids)?;
    let marker = crate::ref_ledger::marker_path(repo, UNDO_FAMILY, &id);
    let ref_path = repo.commondir().join(&name);
    let mut sync_paths: Vec<&Path> = vec![&marker, &ref_path];
    sync_paths.extend(tag_paths.iter().map(PathBuf::as_path));
    crate::ref_ledger::sync_with_parents(OPERATION, repo, &sync_paths)?;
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
            drop_tag_protection(repo, entry_id, environment);
            crate::ref_transaction::delete_reference_no_hook(repo, &reference, environment)?;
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

fn find_paused_entry(
    repo: &Repository,
    identity: &str,
) -> Result<Option<(String, UndoMessage)>, Error> {
    let Some(origin) = pause_origin(repo)? else {
        return Ok(None);
    };
    let mut best: Option<(String, UndoMessage)> = None;
    for reference in crate::ref_ledger::refs_glob(OPERATION, repo, UNDO_REF_PREFIX)? {
        let Some(entry) = read_entry_tolerant(repo, &reference) else {
            continue;
        };
        if entry.message.worktree != identity
            || entry.message.status != UndoMessageStatus::Pending
            || !starts_at(&entry.message, origin)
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

fn tidy_and_evict(
    repo: &mut Repository,
    identity: &str,
    environment: GitEnvironmentPolicy,
    keep: &BTreeSet<String>,
) {
    let entries: Vec<UndoEntry> =
        match crate::ref_ledger::refs_glob(OPERATION, repo, UNDO_REF_PREFIX) {
            Ok(references) => references
                .iter()
                .filter_map(|reference| read_entry_tolerant(repo, reference))
                .collect(),
            Err(error) => {
                tracing::warn!(%error, "undo ledger listing failed during tidy");
                return;
            }
        };
    let now = match crate::ref_ledger::unix_now() {
        Ok(now) => now,
        Err(error) => {
            tracing::warn!(%error, "undo ledger clock read failed during tidy");
            return;
        }
    };
    let open_operation = match paused(repo) {
        Ok(open) => open,
        Err(error) => {
            tracing::warn!(%error, "undo ledger pause check failed during tidy");
            return;
        }
    };
    let mut stale = BTreeSet::new();
    for entry in &entries {
        if open_operation
            || entry.message.worktree != identity
            || entry.message.status != UndoMessageStatus::Pending
            || keep.contains(&entry.id)
        {
            continue;
        }
        match pending_matches_current(repo, &entry.message) {
            Ok(true) => {
                stale.insert(entry.id.clone());
            }
            Ok(false) => {}
            Err(error) => tracing::warn!(%error, id = entry.id.as_str(), "undo stale check failed"),
        }
    }
    let budget_entries: Vec<(i64, UndoEntry)> = entries
        .into_iter()
        .filter(|entry| !stale.contains(&entry.id))
        .map(|entry| ((entry.message.created_at_ms / MILLIS_PER_SECOND).min(now), entry))
        .collect();
    let evicted = crate::ref_ledger::recency_budget(
        budget_entries,
        UNDO_RETENTION_SECONDS,
        UNDO_MAX_STEPS,
        now,
        |entry: &UndoEntry| entry.id.as_str(),
        keep,
    );
    for id in stale.iter().chain(evicted.iter().map(|entry| &entry.id)) {
        let ref_name = format!("{UNDO_REF_PREFIX}{id}");
        if let Err(error) = drop_pending(repo, &ref_name, id, environment) {
            tracing::warn!(%error, id = id.as_str(), "undo ledger tidy did not remove an entry");
        }
    }
}

// NGG-4364: Ok(None) tracks nothing; caller still runs the operation.
pub fn begin_undo(
    repo_path: &str,
    scope: UndoScope,
    environment: GitEnvironmentPolicy,
) -> Result<Option<PendingUndo>, Error> {
    let mut repo = open_repository(repo_path)?;
    let identity = crate::ref_ledger::worktree_identity(&repo);
    let open_operation = paused(&repo)?;
    if scope.continuation && !open_operation {
        return Ok(None);
    }
    let resumed = match open_operation && (scope.continuation || scope.head) {
        true => find_paused_entry(&repo, &identity)?,
        false => None,
    };
    if resumed.is_none() && scope.continuation {
        return Ok(None);
    }
    if let Some((ref_name, message)) = resumed {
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
            stays_open_while_paused: true,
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
    tidy_and_evict(&mut repo, &identity, environment, &BTreeSet::from([entry_id.clone()]));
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
        stays_open_while_paused: !open_operation,
    }))
}

// NGG-4364: a failure here never changes the mutation's own result.
pub fn finish_undo(
    repo_path: &str,
    pending: PendingUndo,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let mut repo = open_repository(repo_path)?;
    if pending.stays_open_while_paused && paused(&repo)? {
        return Ok(());
    }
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
    let identity = crate::ref_ledger::worktree_identity(&repo);
    tidy_and_evict(&mut repo, &identity, environment, &BTreeSet::from([new_oid.to_string()]));
    Ok(())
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
                Ok(entry) => readable.extend(entry),
                Err(error) => {
                    tracing::warn!(%error, "undo entry unreadable");
                    unreadable_entries.push(entry_id(reference)?);
                }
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
                match paused(&repo)? {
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
        crate::ref_transaction::delete_reference_no_hook(repo, &reference, environment)?;
        crate::ref_ledger::remove_marker(OPERATION, repo, UNDO_FAMILY, &id)?;
        removed += 1;
    }
    for reference in crate::ref_ledger::refs_glob(OPERATION, repo, UNDO_TAG_REF_PREFIX)? {
        crate::ref_transaction::delete_reference_no_hook(repo, &reference, environment)?;
    }
    Ok(removed)
}
