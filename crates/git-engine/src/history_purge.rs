use crate::ref_transaction::{RefTransaction, transaction};
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::{
    cell::{Cell, RefCell},
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    fs,
    io::{Read, Seek, SeekFrom, Write},
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

use git2::{
    IndexEntry, IndexEntryExtendedFlag, ObjectType, Oid, Reference, ReferenceType, Repository,
    ResetType, Sort,
};
use regex::bytes::Regex;
use sha2::{Digest, Sha256};
use shared_errors::Error;
use shared_types::history_purge::{
    PURGE_REPORTED_PATH_LIMIT, PathMatcher, PruneEmpty, PurgeFinalized, PurgeManifest, PurgeReport,
    PurgeRequest, RefChange, RefScope, RemoteRef, SecretPattern,
};

use crate::{
    git_environment::GitEnvironmentPolicy,
    purge_repack,
    ref_prefixes::{LOCAL_BRANCH_REF_PREFIX, REMOTE_BRANCH_REF_PREFIX},
    repository::{git_err, open_repository_directory, open_repository_from_worktree},
    sequence_state::repository_operation_in_progress,
    validation::{parse_repository_oid, repository_oid_hex_len},
    worktrees::with_rollback,
};

const OPERATION: &str = "history_purge";
const BACKUP_PREFIX: &str = "refs/gitvane/purge";
pub(crate) const PURGE_BACKUP_REF_PREFIX: &str = "refs/gitvane/purge/";
const MANIFEST_DIR: &str = "gitvane/purges";
const GITIGNORE_SYMLINK: &str = "gitignore is a symlink";
const PREVIEW_WITH_EXPECTATION: &str = "a preview cannot require a prior plan";
const REDACTION: &[u8] = b"***REMOVED***";
const RANDOM_BYTES: usize = 16;
const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
const MAIN_WORKTREE_HEAD: &str = "main-worktree/HEAD";
const HEAD: &str = "HEAD";
const ORIG_HEAD: &str = "ORIG_HEAD";
const STASH_REF: &str = "refs/stash";
const FINALIZE_CHECKPOINT_STRIDE: usize = 64;
const EMPTY: usize = 0;
const ONE: usize = 1;
const TEXT_NOT_STORED: &str = "the replaced text is not stored";
const OLDER_MANIFEST: &str = "an older version made this purge and did not record what to check";
const MARKER_REFLOG_QUOTE: char = '"';

type PathTree = (Oid, Vec<u8>);

#[derive(Default)]
struct StartedFinalize {
    blobs: HashSet<Oid>,
    reflogs: Vec<String>,
}

pub(crate) struct ContentRule<'a> {
    repo: &'a Repository,
    request: &'a PurgeRequest,
    purged: &'a HashSet<Oid>,
    blind_spot: Option<&'static str>,
    trees: RefCell<HashMap<PathTree, bool>>,
    recorded: RefCell<HashSet<(Oid, Vec<u8>, bool)>>,
    versions: RefCell<HashSet<Oid>>,
}

impl<'a> ContentRule<'a> {
    fn new(repo: &'a Repository, manifest: &'a PurgeManifest, purged: &'a HashSet<Oid>) -> Self {
        Self {
            repo,
            request: &manifest.request,
            purged,
            blind_spot: match manifest.replaces_text {
                Some(false) => None,
                Some(true) => Some(TEXT_NOT_STORED),
                None => Some(OLDER_MANIFEST),
            },
            trees: RefCell::default(),
            recorded: RefCell::default(),
            versions: RefCell::default(),
        }
    }

    pub(crate) fn blobs(&self) -> &HashSet<Oid> {
        self.purged
    }

    pub(crate) fn versions(&self) -> HashSet<Oid> {
        self.versions.borrow().clone()
    }

    pub(crate) fn blind_spot(&self) -> Option<&'static str> {
        self.blind_spot
    }

    pub(crate) fn matches_path(&self, path: &[u8]) -> bool {
        self.request.paths.iter().any(|matcher| path_matches(matcher, path))
    }

    pub(crate) fn examine(&self, oid: Oid, kind: ObjectType) -> Result<bool, Error> {
        if self.request.paths.is_empty() {
            return Ok(false);
        }
        let tree = if kind == ObjectType::Commit {
            self.repo.find_commit(oid).map_err(|error| git_err(OPERATION, error))?.tree_id()
        } else {
            oid
        };
        let matches = tree_contains(
            self.repo,
            tree,
            b"",
            self.request,
            &[],
            &mut self.trees.borrow_mut(),
            &mut HashMap::new(),
        )?;
        if matches {
            collect_purged_path_blobs(
                self.repo,
                tree,
                b"",
                false,
                self.request,
                &mut self.recorded.borrow_mut(),
                &mut self.versions.borrow_mut(),
            )?;
        }
        Ok(matches)
    }
}

type RefUpdate<'a> = (&'a str, (Option<Oid>, Option<Oid>));

struct Rewrite<'a> {
    repo: &'a Repository,
    request: &'a PurgeRequest,
    regexes: Vec<Regex>,
    objects: HashMap<Oid, (ObjectType, Vec<u8>)>,
    trees: HashMap<(Oid, Vec<u8>), Oid>,
    blobs: HashMap<Oid, Oid>,
    commits: HashMap<Oid, Option<Oid>>,
    removed: HashSet<Oid>,
    removed_paths: BTreeSet<Vec<u8>>,
    redacted: HashSet<Oid>,
    matched_paths: Vec<bool>,
    rewritten: usize,
    dropped: usize,
    unsigned: usize,
}

struct NoteLeaf {
    path: Vec<Vec<u8>>,
    mode: i32,
    oid: Oid,
}

fn refused(reason: impl Into<String>) -> Error {
    Error::HistoryPurgeRefused { reason: reason.into() }
}

fn opened(path: &Path) -> Result<Repository, Error> {
    open_repository_directory(path, OPERATION)
}

fn object_error(oid: Oid, error: git2::Error) -> Error {
    if error.code() == git2::ErrorCode::NotFound {
        refused(format!("missing scoped object {oid}"))
    } else {
        git_err(OPERATION, error)
    }
}

pub fn purge_history(
    path: &Path,
    request: &PurgeRequest,
    environment: GitEnvironmentPolicy,
) -> Result<PurgeReport, Error> {
    purge_history_with_checkpoint(path, request, environment, &|_, _| Ok(()))
}

pub fn purge_history_with_checkpoint(
    path: &Path,
    request: &PurgeRequest,
    environment: GitEnvironmentPolicy,
    checkpoint: &dyn Fn(usize, usize) -> Result<(), Error>,
) -> Result<PurgeReport, Error> {
    purge_history_inner(path, request, environment, checkpoint, &|| Ok(()))
}

pub fn purge_history_with_publication(
    path: &Path,
    request: &PurgeRequest,
    environment: GitEnvironmentPolicy,
    checkpoint: &dyn Fn(usize, usize) -> Result<(), Error>,
    begin_publication: &dyn Fn() -> Result<(), Error>,
) -> Result<PurgeReport, Error> {
    purge_history_inner(path, request, environment, checkpoint, begin_publication)
}

fn purge_history_inner(
    path: &Path,
    request: &PurgeRequest,
    environment: GitEnvironmentPolicy,
    checkpoint: &dyn Fn(usize, usize) -> Result<(), Error>,
    begin_publication: &dyn Fn() -> Result<(), Error>,
) -> Result<PurgeReport, Error> {
    let repo = opened(path)?;
    validate_request(request)?;
    validate_repository(&repo)?;
    if request.add_to_gitignore && !request.dry_run {
        preflight_gitignore(&repo, request)?;
    }
    let selected = selected_refs(&repo, &request.refs)?;
    if selected.is_empty() {
        return Err(refused("no selected refs"));
    }
    if request.expected_plan_fingerprint.is_some() && request.dry_run {
        return Err(refused(PREVIEW_WITH_EXPECTATION));
    }
    let mut rewrite = Rewrite {
        repo: &repo,
        request,
        regexes: compiled_regexes(request)?,
        objects: HashMap::new(),
        trees: HashMap::new(),
        blobs: HashMap::new(),
        commits: HashMap::new(),
        removed: HashSet::new(),
        removed_paths: BTreeSet::new(),
        redacted: HashSet::new(),
        matched_paths: vec![false; request.paths.len()],
        rewritten: EMPTY,
        dropped: EMPTY,
        unsigned: EMPTY,
    };
    let mut walk = repo.revwalk().map_err(|error| git_err(OPERATION, error))?;
    walk.set_sorting(Sort::TOPOLOGICAL | Sort::REVERSE)
        .map_err(|error| git_err(OPERATION, error))?;
    for (_, oid) in &selected {
        if let Some(commit) = commit_target(&repo, *oid)? {
            walk.push(commit).map_err(|error| git_err(OPERATION, error))?;
        }
    }
    let commits: Vec<Oid> =
        walk.collect::<Result<Vec<_>, _>>().map_err(|error| git_err(OPERATION, error))?;
    let total = commits.len();
    checkpoint(EMPTY, total)?;
    let mut scanned = EMPTY;
    for oid in commits {
        rewrite.commit(oid)?;
        scanned += ONE;
        checkpoint(scanned, total)?;
    }
    if let Some(index) = rewrite.matched_paths.iter().position(|matched| !matched) {
        return Err(refused(format!(
            "purge path matcher {} matched no entries in selected commits",
            index + ONE
        )));
    }
    let id = random_id()?;
    let mut refs_updated = Vec::new();
    for (name, old) in &selected {
        let new = if name.starts_with("refs/notes/") {
            rewrite.notes_target(*old)?
        } else {
            rewrite.target(*old)?
        };
        if new != *old {
            refs_updated.push(RefChange {
                backup_ref: format!("{BACKUP_PREFIX}/{id}/{name}"),
                ref_name: name.clone(),
                old_oid: old.to_string(),
                new_oid: new.to_string(),
            });
        }
    }
    let remote_refs = remote_refs_containing(&repo, request, &rewrite.regexes)?;
    let plan_fingerprint = plan_fingerprint(
        request,
        &selected,
        &refs_updated,
        &remote_refs,
        (
            scanned,
            rewrite.rewritten,
            rewrite.dropped,
            rewrite.removed.len(),
            rewrite.redacted.len(),
            rewrite.unsigned,
        ),
    )?;
    if request
        .expected_plan_fingerprint
        .as_deref()
        .is_some_and(|expected| expected != plan_fingerprint)
    {
        return Err(Error::HistoryPurgePlanChanged);
    }
    let report = PurgeReport {
        purge_id: id.clone(),
        plan_fingerprint: Some(plan_fingerprint),
        commits_scanned: scanned,
        commits_rewritten: rewrite.rewritten,
        commits_dropped: rewrite.dropped,
        blobs_removed: rewrite.removed.len(),
        removed_path_count: rewrite.removed_paths.len(),
        removed_paths: rewrite
            .removed_paths
            .iter()
            .take(PURGE_REPORTED_PATH_LIMIT)
            .map(|path| String::from_utf8_lossy(path).into_owned())
            .collect(),
        blobs_redacted: rewrite.redacted.len(),
        refs_updated: refs_updated.clone(),
        signatures_dropped: rewrite.unsigned,
        remotes_containing: remote_refs,
    };
    if request.dry_run {
        return Ok(report);
    }
    checkpoint(scanned, total)?;
    rewrite.write_objects()?;
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|error| refused(error.to_string()))?
        .as_secs();
    let timestamp_unix_seconds =
        i64::try_from(timestamp).map_err(|error| refused(error.to_string()))?;
    let mut recorded_request = request.clone();
    recorded_request.replace_text.clear();
    recorded_request.expected_plan_fingerprint = None;
    let manifest = PurgeManifest {
        purge_id: id,
        refs: refs_updated,
        request: recorded_request,
        timestamp_unix_seconds,
        signed_commit_count: rewrite.unsigned,
        replaces_text: Some(!request.replace_text.is_empty()),
    };
    write_manifest(&repo, &manifest)?;
    if let Err(error) = checkpoint(scanned, total) {
        remove_manifest(&repo, &manifest.purge_id)?;
        return Err(error);
    }
    if let Err(error) = begin_publication() {
        remove_manifest(&repo, &manifest.purge_id)?;
        return Err(error);
    }
    if request.expected_plan_fingerprint.is_some() {
        let current = selected_refs(&repo, &request.refs);
        match current {
            Ok(current) if current == selected => {}
            Ok(_) => {
                remove_manifest(&repo, &manifest.purge_id)?;
                return Err(Error::HistoryPurgePlanChanged);
            }
            Err(error) => {
                remove_manifest(&repo, &manifest.purge_id)?;
                return Err(error);
            }
        }
    }
    publish_purge(&repo, &manifest, environment)?;
    refresh_worktree_indexes(&repo).map_err(|error| {
        refused(format!(
            "purge {} committed; worktree index refresh failed: {error}",
            report.purge_id
        ))
    })?;
    if request.add_to_gitignore {
        append_gitignore(&repo, request).map_err(|error| {
            refused(format!(
                "purge {} committed; gitignore update failed: {error}",
                report.purge_id
            ))
        })?;
    }
    Ok(report)
}

fn plan_fingerprint(
    request: &PurgeRequest,
    selected: &[(String, Oid)],
    changes: &[RefChange],
    remote_refs: &[RemoteRef],
    counts: (usize, usize, usize, usize, usize, usize),
) -> Result<String, Error> {
    let selected = selected.iter().map(|(name, oid)| (name, oid.to_string())).collect::<Vec<_>>();
    let changes = changes
        .iter()
        .map(|change| (&change.ref_name, &change.old_oid, &change.new_oid))
        .collect::<Vec<_>>();
    let plan = serde_json::to_vec(&(
        &request.paths,
        request.prune_empty,
        request.add_to_gitignore,
        selected,
        changes,
        remote_refs,
        counts,
    ))
    .map_err(|error| refused(error.to_string()))?;
    Ok(format!("{:x}", Sha256::digest(plan)))
}

pub(crate) fn commit_target(repo: &Repository, mut oid: Oid) -> Result<Option<Oid>, Error> {
    loop {
        let object = repo.find_object(oid, None).map_err(|error| git_err(OPERATION, error))?;
        match object.kind() {
            Some(ObjectType::Commit) => return Ok(Some(oid)),
            Some(ObjectType::Tag) => {
                oid = repo.find_tag(oid).map_err(|error| git_err(OPERATION, error))?.target_id();
            }
            Some(ObjectType::Blob | ObjectType::Tree) => return Ok(None),
            _ => return Err(refused("unsupported selected ref target")),
        }
    }
}

pub fn undo_history_purge(
    path: &Path,
    id: &str,
    environment: GitEnvironmentPolicy,
) -> Result<PurgeReport, Error> {
    let repo = opened(path)?;
    if finalizing_path(&repo, id)?.exists() {
        return Err(refused("finalize has started for this purge"));
    }
    let manifest = read_manifest(&repo, id)?;
    let mut restores = Vec::new();
    for change in &manifest.refs {
        let (old, new) = change_oids(&repo, change)?;
        let current = observed_ref_target(&repo, &change.ref_name)?;
        if current == Some(old) {
            continue;
        }
        if current != Some(new) {
            return Err(Error::HistoryPurgeRefMoved { ref_name: change.ref_name.clone() });
        }
        if direct_target(&repo, &change.backup_ref)? != Some(old) {
            return Err(refused(format!("backup ref changed: {}", change.backup_ref)));
        }
        restores.push((change.ref_name.as_str(), (Some(new), Some(old))));
    }
    apply_ref_updates(&repo, &restores, environment)?;
    discard_purge(&repo, &manifest, environment)?;
    refresh_worktree_indexes(&repo).map_err(|error| {
        refused(format!(
            "purge {} restored; worktree index refresh failed: {error}",
            manifest.purge_id
        ))
    })?;
    let report = PurgeReport {
        purge_id: manifest.purge_id.clone(),
        plan_fingerprint: None,
        commits_scanned: EMPTY,
        commits_rewritten: EMPTY,
        commits_dropped: EMPTY,
        blobs_removed: EMPTY,
        removed_path_count: EMPTY,
        removed_paths: Vec::new(),
        blobs_redacted: EMPTY,
        refs_updated: manifest.refs.clone(),
        signatures_dropped: manifest.signed_commit_count,
        remotes_containing: Vec::new(),
    };
    Ok(report)
}

pub fn finalize_history_purge(
    path: &Path,
    id: &str,
    environment: GitEnvironmentPolicy,
) -> Result<PurgeFinalized, Error> {
    finalize_history_purge_with_publication(path, id, environment, &|_, _| Ok(()), &|| Ok(()))
}

pub fn finalize_history_purge_with_publication(
    path: &Path,
    id: &str,
    environment: GitEnvironmentPolicy,
    checkpoint: &dyn Fn(usize, usize) -> Result<(), Error>,
    begin_publication: &dyn Fn() -> Result<(), Error>,
) -> Result<PurgeFinalized, Error> {
    let steps = Cell::new(EMPTY);
    let tick = || -> Result<(), Error> {
        steps.set(steps.get() + ONE);
        if steps.get().is_multiple_of(FINALIZE_CHECKPOINT_STRIDE) {
            checkpoint(EMPTY, ONE)?;
        }
        Ok(())
    };
    checkpoint(EMPTY, ONE)?;
    let repo = opened(path)?;
    let manifest = read_manifest(&repo, id)?;
    let marker = finalizing_path(&repo, id)?;
    let started = read_finalize_marker(&repo, &manifest, &marker, &tick)?;
    let resuming = started.is_some();
    let started = match started {
        Some(recorded) => recorded,
        None => StartedFinalize {
            blobs: purged_path_blobs(&repo, &manifest, &tick)?,
            ..Default::default()
        },
    };
    let purged_blobs = &started.blobs;
    ensure_no_remaining_purge_references(&repo, &manifest, purged_blobs, &tick)?;
    if !resuming {
        for change in &manifest.refs {
            let reference = repo
                .find_reference(&change.backup_ref)
                .map_err(|error| git_err(OPERATION, error))?;
            if reference.target().map(|oid| oid.to_string()).as_deref()
                != Some(change.old_oid.as_str())
            {
                return Err(refused(format!("backup ref changed: {}", change.backup_ref)));
            }
        }
    }
    let expire_names = reflogs_requiring_expiry(&repo, &manifest, purged_blobs, &tick)?;
    let dropped = dropped_by_finalize(&repo, &manifest, &expire_names)?;
    let rule = ContentRule::new(&repo, &manifest, purged_blobs);
    let mut repack = purge_repack::plan(&repo, &dropped, &rule, checkpoint)?;
    repack.write_pack(checkpoint)?;
    begin_publication()?;
    if !resuming {
        write_finalize_marker(&marker, id, purged_blobs, &repack.stale_reflogs())?;
    }
    let mut transaction = transaction(&repo, environment, OPERATION)?;
    for change in &manifest.refs {
        transaction.lock_ref(&change.backup_ref)?;
        match repo.find_reference(&change.backup_ref) {
            Ok(reference) => {
                if reference.target().map(|oid| oid.to_string()).as_deref()
                    != Some(change.old_oid.as_str())
                {
                    return Err(refused(format!("backup ref changed: {}", change.backup_ref)));
                }
                transaction.remove(&change.backup_ref)?;
            }
            Err(error) if resuming && error.code() == git2::ErrorCode::NotFound => {}
            Err(error) => return Err(git_err(OPERATION, error)),
        }
    }
    transaction.finish()?;
    crate::discard::delete_all_discards(&repo, environment)?;
    crate::undo::delete_all_undo_steps(&repo, environment)?;
    for name in &expire_names {
        clear_reflog(&repo, name)?;
    }
    clear_reflog(&repo, HEAD)?;
    remove_rewritten_stash_entry(&repo, &manifest)?;
    let names = repo.worktrees().map_err(|error| git_err(OPERATION, error))?;
    for name in names.iter() {
        let name = name.map_err(|error| git_err(OPERATION, error))?;
        let worktree = repo.find_worktree(name).map_err(|error| git_err(OPERATION, error))?;
        let linked = open_repository_from_worktree(&worktree, OPERATION)?;
        clear_reflog(&linked, HEAD)?;
    }
    let mut finalized = repack.execute()?;
    for reflog in started.reflogs {
        let is_present =
            Path::new(&reflog).try_exists().map_err(|error| refused(error.to_string()))?;
        if !is_present && !finalized.removed_reflogs.contains(&reflog) {
            finalized.removed_reflogs.push(reflog);
        }
    }
    remove_manifest(&repo, id)?;
    fs::remove_file(marker).map_err(|error| refused(error.to_string()))?;
    Ok(finalized)
}

fn read_finalize_marker(
    repo: &Repository,
    manifest: &PurgeManifest,
    marker: &Path,
    tick: &dyn Fn() -> Result<(), Error>,
) -> Result<Option<StartedFinalize>, Error> {
    let text = match fs::read_to_string(marker) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(refused(error.to_string())),
    };
    if text == manifest.purge_id {
        let blobs = purged_path_blobs(repo, manifest, tick)?;
        return Ok(Some(StartedFinalize { blobs, ..Default::default() }));
    }
    let recorded = text
        .strip_prefix(&manifest.purge_id)
        .and_then(|rest| rest.strip_prefix('\n'))
        .ok_or_else(|| refused("finalize marker mismatch"))?;
    let mut started = StartedFinalize::default();
    for line in recorded.lines() {
        if line.starts_with(MARKER_REFLOG_QUOTE) {
            let reflog = serde_json::from_str(line).map_err(|error| refused(error.to_string()))?;
            started.reflogs.push(reflog);
        } else {
            let oid =
                parse_repository_oid(repo, line).map_err(|error| git_err(OPERATION, error))?;
            started.blobs.insert(oid);
        }
    }
    Ok(Some(started))
}

fn write_finalize_marker(
    marker: &Path,
    id: &str,
    purged: &HashSet<Oid>,
    reflogs: &[String],
) -> Result<(), Error> {
    let mut text = format!("{id}\n");
    for oid in purged {
        text.push_str(&oid.to_string());
        text.push('\n');
    }
    for reflog in reflogs {
        text.push_str(&serde_json::to_string(reflog).map_err(|error| refused(error.to_string()))?);
        text.push('\n');
    }
    crate::atomic_write::publish(marker, text.as_bytes(), true)
        .map_err(|error| refused(error.to_string()))
}

fn dropped_by_finalize(
    repo: &Repository,
    manifest: &PurgeManifest,
    expire_names: &[String],
) -> Result<purge_repack::Dropped, Error> {
    let mut dropped = purge_repack::Dropped {
        reflogs: expire_names.iter().map(|name| name.as_bytes().to_vec()).collect(),
        head_reflogs: true,
        ..Default::default()
    };
    for change in &manifest.refs {
        dropped.refs.insert(change.backup_ref.as_bytes().to_vec());
        if change.ref_name == STASH_REF {
            dropped.stash = Some(change_oids(repo, change)?.0);
        }
    }
    let pending = pending_backups(repo)?;
    for reference in repo.references().map_err(|error| git_err(OPERATION, error))? {
        let reference = reference.map_err(|error| git_err(OPERATION, error))?;
        let name = reference.name().map_err(|error| git_err(OPERATION, error))?;
        if crate::ref_ledger::is_recovery_ref(name) {
            dropped.refs.insert(name.as_bytes().to_vec());
        } else if !dropped.refs.contains(name.as_bytes())
            && let Some(oid) = reference.target()
            && pending.get(name).is_some_and(|old_oid| *old_oid == oid.to_string())
        {
            dropped.refs.insert(name.as_bytes().to_vec());
            dropped.other_backups.push((name.as_bytes().to_vec(), oid));
        }
    }
    Ok(dropped)
}

fn pending_backups(repo: &Repository) -> Result<HashMap<String, String>, Error> {
    let mut backups = HashMap::new();
    for pending in list_history_purges(repo.commondir())? {
        for change in pending.refs {
            if change.backup_ref
                == format!(
                    "{BACKUP_PREFIX}/{}/{ref_name}",
                    pending.purge_id,
                    ref_name = change.ref_name
                )
            {
                backups.insert(change.backup_ref, change.old_oid);
            }
        }
    }
    Ok(backups)
}

pub fn list_history_purges(path: &Path) -> Result<Vec<PurgeManifest>, Error> {
    let repo = opened(path)?;
    let directory = repo.commondir().join(MANIFEST_DIR);
    if !directory.exists() {
        return Ok(Vec::new());
    }
    let mut result = Vec::new();
    for entry in fs::read_dir(directory).map_err(|error| refused(error.to_string()))? {
        let entry = entry.map_err(|error| refused(error.to_string()))?;
        let name = entry.file_name();
        let Some(id) = name.to_str().and_then(|name| name.strip_suffix(".json")) else {
            continue;
        };
        result.push(read_manifest(&repo, id)?);
    }
    result.sort_by(|left, right| left.purge_id.cmp(&right.purge_id));
    Ok(result)
}

fn validate_request(request: &PurgeRequest) -> Result<(), Error> {
    if request.paths.is_empty() && request.replace_text.is_empty() {
        return Err(refused("at least one path or replacement is required"));
    }
    for matcher in &request.paths {
        let bytes = match matcher {
            PathMatcher::Exact { path } | PathMatcher::Directory { path } => path,
            PathMatcher::Glob { pattern } => pattern,
        };
        if bytes.is_empty()
            || bytes[0] == b'/'
            || bytes.contains(&0)
            || bytes.split(|byte| *byte == b'/').any(|segment| segment == b".." || segment == b".")
        {
            return Err(refused("invalid repository-relative purge path"));
        }
    }
    for pattern in &request.replace_text {
        match pattern {
            SecretPattern::Literal { bytes } if bytes.is_empty() => {
                return Err(refused("empty secret pattern"));
            }
            SecretPattern::Regex { pattern } if pattern.is_empty() => {
                return Err(refused("empty regex pattern"));
            }
            SecretPattern::Regex { .. } => {}
            SecretPattern::Literal { .. } => {}
        }
    }
    Ok(())
}

fn compiled_regexes(request: &PurgeRequest) -> Result<Vec<Regex>, Error> {
    request
        .replace_text
        .iter()
        .filter_map(|pattern| {
            if let SecretPattern::Regex { pattern } = pattern { Some(pattern) } else { None }
        })
        .map(|pattern| {
            let text = std::str::from_utf8(pattern).map_err(|error| refused(error.to_string()))?;
            Regex::new(&format!("(?-u){text}")).map_err(|error| refused(error.to_string()))
        })
        .collect()
}

fn ensure_no_remaining_purge_references(
    repo: &Repository,
    manifest: &PurgeManifest,
    purged_blobs: &HashSet<Oid>,
    tick: &dyn Fn() -> Result<(), Error>,
) -> Result<(), Error> {
    let regexes = compiled_regexes(&manifest.request)?;
    let pending_backups = pending_backups(repo)?;
    for reference in repo.references().map_err(|error| git_err(OPERATION, error))? {
        let reference = reference.map_err(|error| git_err(OPERATION, error))?;
        let name = reference.name().map_err(|error| git_err(OPERATION, error))?;
        if crate::ref_ledger::is_recovery_ref(name) {
            continue;
        }
        if pending_backups.get(name).is_some_and(|old_oid| {
            reference.target().is_some_and(|oid| oid.to_string() == old_oid.as_str())
        }) {
            continue;
        }
        if let Some(oid) = reference.target()
            && history_contains_purge(repo, oid, &manifest.request, &regexes, purged_blobs, tick)?
        {
            return Err(refused(format!("purged content remains reachable from {name}")));
        }
    }
    let mut detached = Vec::new();
    selected_detached_heads(repo, &mut detached)?;
    for (name, oid) in detached {
        if history_contains_purge(repo, oid, &manifest.request, &regexes, purged_blobs, tick)? {
            return Err(refused(format!("purged content remains reachable from {name}")));
        }
    }
    let odb = repo.odb().map_err(|error| git_err(OPERATION, error))?;
    let stash_reflog = match repo.reflog(STASH_REF) {
        Ok(reflog) => Some(reflog),
        Err(error) if error.code() == git2::ErrorCode::NotFound => None,
        Err(error) => return Err(git_err(OPERATION, error)),
    };
    if let Some(reflog) = stash_reflog {
        let rewritten = manifest.refs.iter().find(|change| change.ref_name == STASH_REF);
        for entry in reflog.iter() {
            let oid = entry.id_new();
            if !odb.exists(oid) {
                continue;
            }
            if rewritten.is_some_and(|change| change.old_oid == oid.to_string()) {
                continue;
            }
            if history_contains_purge(repo, oid, &manifest.request, &regexes, purged_blobs, tick)? {
                return Err(refused("purged content remains reachable from refs/stash reflog"));
            }
        }
    }
    Ok(())
}

fn history_contains_purge(
    repo: &Repository,
    oid: Oid,
    request: &PurgeRequest,
    regexes: &[Regex],
    purged_blobs: &HashSet<Oid>,
    tick: &dyn Fn() -> Result<(), Error>,
) -> Result<bool, Error> {
    let mut target = oid;
    loop {
        let object = repo.find_object(target, None).map_err(|error| git_err(OPERATION, error))?;
        match object.kind() {
            Some(ObjectType::Tag) => {
                target =
                    repo.find_tag(target).map_err(|error| git_err(OPERATION, error))?.target_id();
            }
            Some(ObjectType::Blob) => {
                let mut blob_cache = HashMap::new();
                return Ok(purged_blobs.contains(&target)
                    || blob_contains_secret(repo, target, request, regexes, &mut blob_cache)?);
            }
            Some(ObjectType::Tree) => {
                return Ok(tree_contains_oid(repo, target, purged_blobs, &mut HashMap::new())?
                    || tree_contains(
                        repo,
                        target,
                        b"",
                        request,
                        regexes,
                        &mut HashMap::new(),
                        &mut HashMap::new(),
                    )?);
            }
            Some(ObjectType::Commit) => break,
            _ => return Err(refused("unsupported ref target")),
        }
    }
    let mut walk = repo.revwalk().map_err(|error| git_err(OPERATION, error))?;
    walk.push(target).map_err(|error| git_err(OPERATION, error))?;
    let mut tree_cache = HashMap::new();
    let mut blob_cache = HashMap::new();
    let mut oid_cache = HashMap::new();
    for item in walk {
        tick()?;
        let oid = item.map_err(|error| git_err(OPERATION, error))?;
        let commit = repo.find_commit(oid).map_err(|error| git_err(OPERATION, error))?;
        if tree_contains_oid(repo, commit.tree_id(), purged_blobs, &mut oid_cache)?
            || tree_contains(
                repo,
                commit.tree_id(),
                b"",
                request,
                regexes,
                &mut tree_cache,
                &mut blob_cache,
            )?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn purged_path_blobs(
    repo: &Repository,
    manifest: &PurgeManifest,
    tick: &dyn Fn() -> Result<(), Error>,
) -> Result<HashSet<Oid>, Error> {
    let mut blobs = HashSet::new();
    let mut old_blobs = HashSet::new();
    let mut new_blobs = HashSet::new();
    for change in &manifest.refs {
        let old = parse_repository_oid(repo, &change.old_oid)
            .map_err(|error| git_err(OPERATION, error))?;
        let new = parse_repository_oid(repo, &change.new_oid)
            .map_err(|error| git_err(OPERATION, error))?;
        collect_history_blobs(repo, old, &mut old_blobs, tick)?;
        collect_history_blobs(repo, new, &mut new_blobs, tick)?;
    }
    blobs.extend(old_blobs.difference(&new_blobs).copied());
    if manifest.request.paths.is_empty() {
        return Ok(blobs);
    }
    let mut trees = HashSet::new();
    let mut walk = repo.revwalk().map_err(|error| git_err(OPERATION, error))?;
    for change in &manifest.refs {
        let old = parse_repository_oid(repo, &change.old_oid)
            .map_err(|error| git_err(OPERATION, error))?;
        if let Some(commit) = commit_target(repo, old)? {
            walk.push(commit).map_err(|error| git_err(OPERATION, error))?;
        }
    }
    for item in walk {
        tick()?;
        let oid = item.map_err(|error| git_err(OPERATION, error))?;
        let commit = repo.find_commit(oid).map_err(|error| git_err(OPERATION, error))?;
        collect_purged_path_blobs(
            repo,
            commit.tree_id(),
            b"",
            false,
            &manifest.request,
            &mut trees,
            &mut blobs,
        )?;
    }
    Ok(blobs)
}

fn collect_history_blobs(
    repo: &Repository,
    oid: Oid,
    blobs: &mut HashSet<Oid>,
    tick: &dyn Fn() -> Result<(), Error>,
) -> Result<(), Error> {
    let object = repo.find_object(oid, None).map_err(|error| git_err(OPERATION, error))?;
    match object.kind() {
        Some(ObjectType::Blob) => {
            blobs.insert(oid);
        }
        Some(ObjectType::Tree) => collect_tree_blobs(repo, oid, blobs)?,
        Some(ObjectType::Tag) => {
            let target = repo.find_tag(oid).map_err(|error| git_err(OPERATION, error))?.target_id();
            collect_history_blobs(repo, target, blobs, tick)?;
        }
        Some(ObjectType::Commit) => {
            let mut walk = repo.revwalk().map_err(|error| git_err(OPERATION, error))?;
            walk.push(oid).map_err(|error| git_err(OPERATION, error))?;
            let mut trees = HashSet::new();
            for item in walk {
                tick()?;
                let commit = repo
                    .find_commit(item.map_err(|error| git_err(OPERATION, error))?)
                    .map_err(|error| git_err(OPERATION, error))?;
                if trees.insert(commit.tree_id()) {
                    collect_tree_blobs(repo, commit.tree_id(), blobs)?;
                }
            }
        }
        _ => return Err(refused("unsupported ref target")),
    }
    Ok(())
}

fn collect_tree_blobs(repo: &Repository, oid: Oid, blobs: &mut HashSet<Oid>) -> Result<(), Error> {
    let tree = repo.find_tree(oid).map_err(|error| git_err(OPERATION, error))?;
    for entry in tree.iter() {
        match entry.kind() {
            Some(ObjectType::Blob) => {
                blobs.insert(entry.id());
            }
            Some(ObjectType::Tree) => collect_tree_blobs(repo, entry.id(), blobs)?,
            _ => {}
        }
    }
    Ok(())
}

fn tree_contains_oid(
    repo: &Repository,
    oid: Oid,
    blobs: &HashSet<Oid>,
    cache: &mut HashMap<Oid, bool>,
) -> Result<bool, Error> {
    if let Some(found) = cache.get(&oid) {
        return Ok(*found);
    }
    let tree = repo.find_tree(oid).map_err(|error| git_err(OPERATION, error))?;
    for entry in tree.iter() {
        let found = match entry.kind() {
            Some(ObjectType::Blob) => blobs.contains(&entry.id()),
            Some(ObjectType::Tree) => tree_contains_oid(repo, entry.id(), blobs, cache)?,
            _ => false,
        };
        if found {
            cache.insert(oid, true);
            return Ok(true);
        }
    }
    cache.insert(oid, false);
    Ok(false)
}

fn collect_purged_path_blobs(
    repo: &Repository,
    oid: Oid,
    prefix: &[u8],
    selected: bool,
    request: &PurgeRequest,
    trees: &mut HashSet<(Oid, Vec<u8>, bool)>,
    blobs: &mut HashSet<Oid>,
) -> Result<(), Error> {
    if !trees.insert((oid, prefix.to_vec(), selected)) {
        return Ok(());
    }
    let tree = repo.find_tree(oid).map_err(|error| git_err(OPERATION, error))?;
    for entry in tree.iter() {
        let mut path = prefix.to_vec();
        path.extend_from_slice(entry.name_bytes());
        let matches = selected
            || request.paths.iter().any(|matcher| {
                path_matches(matcher, &path)
                    || entry.kind() == Some(ObjectType::Tree)
                        && matches!(matcher, PathMatcher::Directory { path: directory } if directory == &path)
            });
        match entry.kind() {
            Some(ObjectType::Blob) if matches => {
                blobs.insert(entry.id());
            }
            Some(ObjectType::Tree) => {
                path.push(b'/');
                collect_purged_path_blobs(repo, entry.id(), &path, matches, request, trees, blobs)?;
            }
            _ => {}
        }
    }
    Ok(())
}

fn reflogs_requiring_expiry(
    repo: &Repository,
    manifest: &PurgeManifest,
    purged_blobs: &HashSet<Oid>,
    tick: &dyn Fn() -> Result<(), Error>,
) -> Result<Vec<String>, Error> {
    let regexes = compiled_regexes(&manifest.request)?;
    let odb = repo.odb().map_err(|error| git_err(OPERATION, error))?;
    let mut names = Vec::new();
    for reference in repo.references().map_err(|error| git_err(OPERATION, error))? {
        let reference = reference.map_err(|error| git_err(OPERATION, error))?;
        let name = reference.name().map_err(|error| git_err(OPERATION, error))?;
        if name == STASH_REF
            || crate::ref_ledger::is_recovery_ref(name)
            || manifest.refs.iter().any(|change| change.backup_ref == name)
        {
            continue;
        }
        let reflog = match repo.reflog(name) {
            Ok(reflog) => Some(reflog),
            Err(error) if error.code() == git2::ErrorCode::NotFound => None,
            Err(error) => return Err(git_err(OPERATION, error)),
        };
        if let Some(reflog) = reflog {
            let mut affected = manifest.refs.iter().any(|change| change.ref_name == name);
            for entry in reflog.iter() {
                for oid in [entry.id_old(), entry.id_new()] {
                    if !affected
                        && !oid.is_zero()
                        && odb.exists(oid)
                        && history_contains_purge(
                            repo,
                            oid,
                            &manifest.request,
                            &regexes,
                            purged_blobs,
                            tick,
                        )?
                    {
                        affected = true;
                    }
                }
            }
            if affected {
                names.push(name.to_owned());
            }
        }
    }
    Ok(names)
}

fn clear_reflog(repo: &Repository, name: &str) -> Result<(), Error> {
    let mut reflog = match repo.reflog(name) {
        Ok(reflog) => reflog,
        Err(error) if error.code() == git2::ErrorCode::NotFound => return Ok(()),
        Err(error) => return Err(git_err(OPERATION, error)),
    };
    let mut changed = false;
    while !reflog.is_empty() {
        reflog.remove(EMPTY, false).map_err(|error| git_err(OPERATION, error))?;
        changed = true;
    }
    if changed {
        reflog.write().map_err(|error| git_err(OPERATION, error))?;
    }
    Ok(())
}

fn remove_rewritten_stash_entry(repo: &Repository, manifest: &PurgeManifest) -> Result<(), Error> {
    let Some(change) = manifest.refs.iter().find(|change| change.ref_name == STASH_REF) else {
        return Ok(());
    };
    let mut reflog = repo.reflog(STASH_REF).map_err(|error| git_err(OPERATION, error))?;
    let mut removed = false;
    while let Some(index) = reflog
        .iter()
        .enumerate()
        .find(|(index, entry)| *index > EMPTY && change.old_oid == entry.id_new().to_string())
        .map(|(index, _)| index)
    {
        reflog.remove(index, true).map_err(|error| git_err(OPERATION, error))?;
        removed = true;
    }
    if removed {
        reflog.write().map_err(|error| git_err(OPERATION, error))?;
    }
    Ok(())
}

fn validate_repository(repo: &Repository) -> Result<(), Error> {
    if repo.is_shallow() {
        return Err(refused("shallow repositories cannot be purged"));
    }
    if repository_operation_in_progress(repo)? {
        return Err(refused("repository operation in progress"));
    }
    let main = open_repository_directory(repo.commondir(), OPERATION)?;
    if repository_operation_in_progress(&main)? {
        return Err(refused("operation in progress in main worktree"));
    }
    validate_worktree(&main)?;
    let names = repo.worktrees().map_err(|error| git_err(OPERATION, error))?;
    for name in names.iter() {
        let name = name.map_err(|error| git_err(OPERATION, error))?;
        let worktree = repo.find_worktree(name).map_err(|error| git_err(OPERATION, error))?;
        let linked = open_repository_from_worktree(&worktree, OPERATION)?;
        if repository_operation_in_progress(&linked)? {
            return Err(refused(format!("operation in progress in {}", worktree.path().display())));
        }
        validate_worktree(&linked)?;
    }
    Ok(())
}

fn validate_worktree(repo: &Repository) -> Result<(), Error> {
    if repo.is_bare() {
        return Ok(());
    }
    if crate::status::dirty_workdir_paths(repo, false, true)?.is_empty() {
        Ok(())
    } else {
        Err(refused("tracked changes in a worktree"))
    }
}

pub(crate) fn selected_refs(
    repo: &Repository,
    scope: &RefScope,
) -> Result<Vec<(String, Oid)>, Error> {
    let mut selected = Vec::new();
    match scope {
        RefScope::All => {
            for reference in repo.references().map_err(|error| git_err(OPERATION, error))? {
                let reference = reference.map_err(|error| git_err(OPERATION, error))?;
                let name = reference.name().map_err(|error| git_err(OPERATION, error))?;
                if (name.starts_with(LOCAL_BRANCH_REF_PREFIX)
                    || name.starts_with("refs/tags/")
                    || name.starts_with("refs/notes/")
                    || name == STASH_REF)
                    && let Some(oid) = reference.target()
                {
                    selected.push((name.to_owned(), oid));
                }
            }
        }
        RefScope::Explicit { refs } => {
            for name in refs {
                if !git2::Reference::is_valid_name(name) || !name.starts_with("refs/") {
                    return Err(refused(format!("invalid ref {name}")));
                }
                let reference =
                    repo.find_reference(name).map_err(|error| git_err(OPERATION, error))?;
                let oid =
                    reference.target().ok_or_else(|| refused(format!("symbolic ref {name}")))?;
                selected.push((name.clone(), oid));
            }
        }
    }
    if matches!(scope, RefScope::All) {
        selected_detached_heads(repo, &mut selected)?;
    }
    selected.sort_by(|left, right| left.0.cmp(&right.0));
    selected.dedup_by(|left, right| left.0 == right.0);
    Ok(selected)
}

fn selected_detached_heads(
    repo: &Repository,
    selected: &mut Vec<(String, Oid)>,
) -> Result<(), Error> {
    let main = open_repository_directory(repo.commondir(), OPERATION)?;
    if !main.is_bare() {
        let head = main.head().map_err(|error| git_err(OPERATION, error))?;
        if !head.is_branch() {
            let oid = head.target().ok_or_else(|| refused("detached main HEAD target missing"))?;
            selected.push((MAIN_WORKTREE_HEAD.to_owned(), oid));
        }
    }
    let names = repo.worktrees().map_err(|error| git_err(OPERATION, error))?;
    for name in names.iter() {
        let name = name.map_err(|error| git_err(OPERATION, error))?;
        let worktree = repo.find_worktree(name).map_err(|error| git_err(OPERATION, error))?;
        let linked = open_repository_from_worktree(&worktree, OPERATION)?;
        let head = linked.head().map_err(|error| git_err(OPERATION, error))?;
        if !head.is_branch() {
            let oid =
                head.target().ok_or_else(|| refused("detached linked HEAD target missing"))?;
            selected.push((format!("worktrees/{name}/HEAD"), oid));
        }
    }
    Ok(())
}

fn detached_head_owner(repo: &Repository, name: &str) -> Result<Option<Repository>, Error> {
    if name == MAIN_WORKTREE_HEAD {
        return open_repository_directory(repo.commondir(), OPERATION).map(Some);
    }
    let Some(linked) = name.strip_prefix("worktrees/").and_then(|rest| rest.strip_suffix("/HEAD"))
    else {
        return Ok(None);
    };
    let worktree = repo.find_worktree(linked).map_err(|error| {
        if error.code() == git2::ErrorCode::NotFound {
            Error::HistoryPurgeRefMoved { ref_name: name.to_owned() }
        } else {
            git_err(OPERATION, error)
        }
    })?;
    open_repository_from_worktree(&worktree, OPERATION).map(Some)
}

fn direct_target(repo: &Repository, name: &str) -> Result<Option<Oid>, Error> {
    match repo.find_reference(name) {
        Ok(reference) => Ok(reference.target()),
        Err(error) if error.code() == git2::ErrorCode::NotFound => Ok(None),
        Err(error) => Err(git_err(OPERATION, error)),
    }
}

fn observed_ref_target(repo: &Repository, name: &str) -> Result<Option<Oid>, Error> {
    match detached_head_owner(repo, name)? {
        Some(owner) => direct_target(&owner, HEAD),
        None => direct_target(repo, name),
    }
}

impl Rewrite<'_> {
    fn matches_path(&mut self, path: &[u8]) -> bool {
        let mut matched = false;
        for (index, matcher) in self.request.paths.iter().enumerate() {
            if path_matches(matcher, path) {
                self.matched_paths[index] = true;
                matched = true;
            }
        }
        matched
    }

    fn object(&mut self, kind: ObjectType, bytes: Vec<u8>) -> Result<Oid, Error> {
        let oid = Oid::hash_object_ext(kind, &bytes, self.repo.object_format())
            .map_err(|error| git_err(OPERATION, error))?;
        self.objects.insert(oid, (kind, bytes));
        Ok(oid)
    }

    fn tree(&mut self, oid: Oid, prefix: &[u8]) -> Result<Oid, Error> {
        let key = (oid, prefix.to_vec());
        if let Some(found) = self.trees.get(&key) {
            return Ok(*found);
        }
        let tree = self.repo.find_tree(oid).map_err(|error| object_error(oid, error))?;
        let mut changed = false;
        let mut entries: Vec<(Vec<u8>, i32, Oid)> = Vec::new();
        for entry in tree.iter() {
            let mut path = prefix.to_vec();
            path.extend_from_slice(entry.name_bytes());
            let kind = entry.kind().ok_or_else(|| refused("unknown tree entry kind"))?;
            if kind == ObjectType::Tree {
                for (index, matcher) in self.request.paths.iter().enumerate() {
                    if matches!(matcher, PathMatcher::Exact { path: selected } | PathMatcher::Directory { path: selected } if selected == &path)
                    {
                        self.matched_paths[index] = true;
                    }
                }
                path.push(b'/');
                let next = self.tree(entry.id(), &path)?;
                if next != entry.id() {
                    changed = true;
                }
                if self.tree_nonempty(next)? {
                    entries.push((entry.name_bytes().to_vec(), entry.filemode_raw(), next));
                } else {
                    changed = true;
                }
            } else if self.matches_path(&path) {
                self.removed_paths.insert(path);
                if kind == ObjectType::Blob && self.removed.insert(entry.id()) {
                    self.repo
                        .odb()
                        .map_err(|error| git_err(OPERATION, error))?
                        .read_header(entry.id())
                        .map_err(|error| object_error(entry.id(), error))?;
                }
                changed = true;
            } else if kind == ObjectType::Blob {
                let next = self.blob(entry.id())?;
                if next != entry.id() {
                    changed = true;
                }
                entries.push((entry.name_bytes().to_vec(), entry.filemode_raw(), next));
            } else {
                entries.push((entry.name_bytes().to_vec(), entry.filemode_raw(), entry.id()));
            }
        }
        if !changed {
            self.trees.insert(key, oid);
            return Ok(oid);
        }
        entries.sort_by(|left, right| {
            git_tree_name(&left.0, left.1).cmp(&git_tree_name(&right.0, right.1))
        });
        let mut bytes = Vec::new();
        for (name, mode, target) in entries {
            bytes.extend_from_slice(format!("{mode:o} ").as_bytes());
            bytes.extend_from_slice(&name);
            bytes.push(0);
            bytes.extend_from_slice(target.as_bytes());
        }
        let next = self.object(ObjectType::Tree, bytes)?;
        self.trees.insert(key, next);
        Ok(next)
    }

    fn tree_nonempty(&self, oid: Oid) -> Result<bool, Error> {
        if let Some((_, bytes)) = self.objects.get(&oid) {
            return Ok(!bytes.is_empty());
        }
        Ok(!self.repo.find_tree(oid).map_err(|error| object_error(oid, error))?.is_empty())
    }

    fn blob(&mut self, oid: Oid) -> Result<Oid, Error> {
        if let Some(next) = self.blobs.get(&oid) {
            return Ok(*next);
        }
        let odb = self.repo.odb().map_err(|error| git_err(OPERATION, error))?;
        let object = odb.read(oid).map_err(|error| object_error(oid, error))?;
        let mut bytes = object.data().to_vec();
        let mut changed = false;
        let mut regex_index = EMPTY;
        for pattern in &self.request.replace_text {
            match pattern {
                SecretPattern::Literal { bytes: literal } => {
                    let mut output = Vec::new();
                    let mut rest = bytes.as_slice();
                    while let Some(position) =
                        rest.windows(literal.len()).position(|window| window == literal)
                    {
                        output.extend_from_slice(&rest[..position]);
                        output.extend_from_slice(REDACTION);
                        rest = &rest[position + literal.len()..];
                        changed = true;
                    }
                    output.extend_from_slice(rest);
                    bytes = output;
                }
                SecretPattern::Regex { .. } => {
                    let regex =
                        self.regexes.get(regex_index).ok_or_else(|| refused("regex missing"))?;
                    let output = regex.replace_all(&bytes, REDACTION);
                    if output.as_ref() != bytes {
                        changed = true;
                    }
                    bytes = output.into_owned();
                    regex_index += ONE;
                }
            }
        }
        let next = if changed {
            self.redacted.insert(oid);
            self.object(ObjectType::Blob, bytes)?
        } else {
            oid
        };
        self.blobs.insert(oid, next);
        Ok(next)
    }

    fn commit(&mut self, oid: Oid) -> Result<Option<Oid>, Error> {
        if let Some(mapped) = self.commits.get(&oid) {
            return Ok(*mapped);
        }
        let commit = self.repo.find_commit(oid).map_err(|error| git_err(OPERATION, error))?;
        let tree = self.tree(commit.tree_id(), b"")?;
        let mut parents = Vec::new();
        for original in commit.parent_ids() {
            let mapped = self.commits.get(&original).ok_or_else(|| {
                refused(format!("parent {original} is absent from the rewrite walk"))
            })?;
            if let Some(mapped) = mapped {
                parents.push(*mapped);
            }
        }
        let original_parents: Vec<Oid> = commit.parent_ids().collect();
        if tree == commit.tree_id() && parents == original_parents {
            self.commits.insert(oid, Some(oid));
            return Ok(Some(oid));
        }
        let was_empty = if !original_parents.is_empty() {
            commit.tree_id()
                == self
                    .repo
                    .find_commit(original_parents[0])
                    .map_err(|error| git_err(OPERATION, error))?
                    .tree_id()
        } else {
            false
        };
        let distinct_parents: HashSet<Oid> = parents.iter().copied().collect();
        let now_empty = if distinct_parents.len() == ONE {
            let parent = parents[0];
            self.commit_tree(parent)? == tree
        } else {
            parents.is_empty() && !self.tree_nonempty(tree)?
        };
        if self.request.prune_empty == PruneEmpty::Drop
            && now_empty
            && !was_empty
            && distinct_parents.len() <= ONE
        {
            self.dropped += ONE;
            let mapped = parents.first().copied();
            self.commits.insert(oid, mapped);
            return Ok(mapped);
        }
        let odb = self.repo.odb().map_err(|error| git_err(OPERATION, error))?;
        let raw = odb.read(oid).map_err(|error| git_err(OPERATION, error))?;
        let (rewritten, signed) = rewrite_headers(raw.data(), tree, &parents)?;
        if signed {
            self.unsigned += ONE;
        }
        let mapped = self.object(ObjectType::Commit, rewritten)?;
        self.rewritten += ONE;
        self.commits.insert(oid, Some(mapped));
        Ok(Some(mapped))
    }

    fn commit_tree(&self, oid: Oid) -> Result<Oid, Error> {
        if let Some((_, bytes)) = self.objects.get(&oid) {
            return parse_tree_oid(self.repo, bytes);
        }
        Ok(self.repo.find_commit(oid).map_err(|error| git_err(OPERATION, error))?.tree_id())
    }

    fn target(&mut self, oid: Oid) -> Result<Oid, Error> {
        let object = self.repo.find_object(oid, None).map_err(|error| git_err(OPERATION, error))?;
        if object.kind() == Some(ObjectType::Tag) {
            let odb = self.repo.odb().map_err(|error| git_err(OPERATION, error))?;
            let tag = odb.read(oid).map_err(|error| git_err(OPERATION, error))?;
            let raw = tag.data().to_vec();
            let target =
                self.repo.find_tag(oid).map_err(|error| git_err(OPERATION, error))?.target_id();
            let rewritten = self.target(target)?;
            if rewritten == target {
                return Ok(oid);
            }
            let (bytes, signed) = rewrite_tag(&raw, rewritten)?;
            if signed {
                self.unsigned += ONE;
            }
            self.object(ObjectType::Tag, bytes)
        } else {
            match object.kind() {
                Some(ObjectType::Commit) => self
                    .commits
                    .get(&oid)
                    .copied()
                    .flatten()
                    .ok_or_else(|| refused("selected ref would have no target")),
                Some(ObjectType::Blob | ObjectType::Tree) => Ok(oid),
                _ => Err(refused("unsupported selected ref target")),
            }
        }
    }

    fn notes_target(&mut self, oid: Oid) -> Result<Oid, Error> {
        let mut walk = self.repo.revwalk().map_err(|error| git_err(OPERATION, error))?;
        walk.set_sorting(Sort::TOPOLOGICAL | Sort::REVERSE)
            .map_err(|error| git_err(OPERATION, error))?;
        walk.push(oid).map_err(|error| git_err(OPERATION, error))?;
        let mut mapped = HashMap::new();
        for item in walk {
            let old = item.map_err(|error| git_err(OPERATION, error))?;
            let new = self.notes_commit(old, &mapped)?;
            mapped.insert(old, new);
        }
        mapped.get(&oid).copied().ok_or_else(|| refused("notes tip missing"))
    }

    fn notes_commit(&mut self, oid: Oid, mapped_notes: &HashMap<Oid, Oid>) -> Result<Oid, Error> {
        let already_rewritten = self.commits.get(&oid).copied().flatten() != Some(oid);
        let commit = self.repo.find_commit(oid).map_err(|error| git_err(OPERATION, error))?;
        let mut leaves = Vec::new();
        collect_note_leaves(self.repo, commit.tree_id(), &mut Vec::new(), &mut leaves)?;
        let mut changed = false;
        let mut mapped_leaves = Vec::new();
        let oid_hex_len =
            repository_oid_hex_len(self.repo).map_err(|error| git_err(OPERATION, error))?;
        for mut leaf in leaves {
            let key: Vec<u8> = leaf.path.iter().flat_map(|part| part.iter().copied()).collect();
            if key.len() == oid_hex_len && key.iter().all(u8::is_ascii_hexdigit) {
                let old_key =
                    std::str::from_utf8(&key).map_err(|error| refused(error.to_string()))?;
                let old_oid = parse_repository_oid(self.repo, old_key)
                    .map_err(|error| git_err(OPERATION, error))?;
                if let Some(mapped) = self.commits.get(&old_oid) {
                    changed |= *mapped != Some(old_oid);
                    let Some(new_oid) = mapped else {
                        continue;
                    };
                    let hex = new_oid.to_string();
                    let mut offset = EMPTY;
                    for part in &mut leaf.path {
                        let end = offset + part.len();
                        part.copy_from_slice(&hex.as_bytes()[offset..end]);
                        offset = end;
                    }
                }
            }
            let next = self.blob(leaf.oid)?;
            changed |= next != leaf.oid;
            leaf.oid = next;
            mapped_leaves.push(leaf);
        }
        let original_parents: Vec<Oid> = commit.parent_ids().collect();
        let mut parents = Vec::new();
        for parent in &original_parents {
            parents.push(
                *mapped_notes
                    .get(parent)
                    .ok_or_else(|| refused(format!("notes parent {parent} missing")))?,
            );
        }
        if !changed && parents == original_parents {
            return self.target(oid);
        }
        let tree =
            if changed { self.build_note_tree(&mapped_leaves, EMPTY)? } else { commit.tree_id() };
        let odb = self.repo.odb().map_err(|error| git_err(OPERATION, error))?;
        let raw = odb.read(oid).map_err(|error| git_err(OPERATION, error))?;
        let (bytes, signed) = rewrite_headers(raw.data(), tree, &parents)?;
        if signed && !already_rewritten {
            self.unsigned += ONE;
        }
        let next = self.object(ObjectType::Commit, bytes)?;
        if !already_rewritten {
            self.rewritten += ONE;
        }
        Ok(next)
    }

    fn build_note_tree(&mut self, leaves: &[NoteLeaf], depth: usize) -> Result<Oid, Error> {
        let mut grouped: BTreeMap<Vec<u8>, Vec<&NoteLeaf>> = BTreeMap::new();
        for leaf in leaves {
            let part = leaf.path.get(depth).ok_or_else(|| refused("invalid note tree path"))?;
            grouped.entry(part.clone()).or_default().push(leaf);
        }
        let mut entries = Vec::new();
        for (name, group) in grouped {
            let leaf = group.first().ok_or_else(|| refused("empty note group"))?;
            if leaf.path.len() == depth + ONE {
                if group.len() != ONE {
                    return Err(refused("note path collision"));
                }
                entries.push((name, leaf.mode, leaf.oid));
            } else {
                let children: Vec<NoteLeaf> = group
                    .iter()
                    .map(|leaf| NoteLeaf {
                        path: leaf.path.clone(),
                        mode: leaf.mode,
                        oid: leaf.oid,
                    })
                    .collect();
                let oid = self.build_note_tree(&children, depth + ONE)?;
                entries.push((name, 0o40000, oid));
            }
        }
        entries.sort_by(|left, right| {
            git_tree_name(&left.0, left.1).cmp(&git_tree_name(&right.0, right.1))
        });
        let mut bytes = Vec::new();
        for (name, mode, oid) in entries {
            bytes.extend_from_slice(format!("{mode:o} ").as_bytes());
            bytes.extend_from_slice(&name);
            bytes.push(0);
            bytes.extend_from_slice(oid.as_bytes());
        }
        self.object(ObjectType::Tree, bytes)
    }

    fn write_objects(&self) -> Result<(), Error> {
        let odb = self.repo.odb().map_err(|error| git_err(OPERATION, error))?;
        for (oid, (kind, bytes)) in &self.objects {
            let written = odb.write(*kind, bytes).map_err(|error| git_err(OPERATION, error))?;
            if written != *oid {
                return Err(refused("object id mismatch"));
            }
        }
        Ok(())
    }
}

fn collect_note_leaves(
    repo: &Repository,
    oid: Oid,
    prefix: &mut Vec<Vec<u8>>,
    leaves: &mut Vec<NoteLeaf>,
) -> Result<(), Error> {
    let tree = repo.find_tree(oid).map_err(|error| git_err(OPERATION, error))?;
    for entry in tree.iter() {
        prefix.push(entry.name_bytes().to_vec());
        if entry.kind() == Some(ObjectType::Tree) {
            collect_note_leaves(repo, entry.id(), prefix, leaves)?;
        } else {
            leaves.push(NoteLeaf {
                path: prefix.clone(),
                mode: entry.filemode_raw(),
                oid: entry.id(),
            });
        }
        prefix.pop();
    }
    Ok(())
}

fn git_tree_name(name: &[u8], mode: i32) -> Vec<u8> {
    let mut key = name.to_vec();
    if mode == 0o40000 {
        key.push(b'/');
    }
    key
}

fn path_matches(matcher: &PathMatcher, path: &[u8]) -> bool {
    match matcher {
        PathMatcher::Exact { path: selected } => {
            path == selected
                || path.starts_with(selected) && path.get(selected.len()) == Some(&b'/')
        }
        PathMatcher::Directory { path: selected } => {
            path.starts_with(selected) && path.get(selected.len()) == Some(&b'/')
        }
        PathMatcher::Glob { pattern } => {
            if glob_matches(pattern, path) {
                return true;
            }
            if !pattern.contains(&b'/') {
                return path
                    .iter()
                    .enumerate()
                    .filter(|(_, byte)| **byte == b'/')
                    .any(|(index, _)| glob_matches(pattern, &path[index + ONE..]));
            }
            false
        }
    }
}

fn glob_matches(pattern: &[u8], path: &[u8]) -> bool {
    if pattern.is_empty() {
        return path.is_empty();
    }
    if pattern.starts_with(b"**/") {
        if glob_matches(&pattern[3..], path) {
            return true;
        }
        for (index, byte) in path.iter().enumerate() {
            if *byte == b'/' && glob_matches(&pattern[3..], &path[index + ONE..]) {
                return true;
            }
        }
        return false;
    }
    if pattern.starts_with(b"**") {
        return (EMPTY..=path.len()).any(|index| glob_matches(&pattern[2..], &path[index..]));
    }
    if pattern[0] == b'*' {
        return (EMPTY..=path.len())
            .take_while(|index| *index == EMPTY || path[index - ONE] != b'/')
            .any(|index| glob_matches(&pattern[ONE..], &path[index..]));
    }
    if pattern[0] == b'?' {
        return !path.is_empty() && path[0] != b'/' && glob_matches(&pattern[ONE..], &path[ONE..]);
    }
    if pattern[0] == b'['
        && let Some(close) = pattern.iter().position(|byte| *byte == b']')
    {
        if close <= ONE || path.is_empty() || path[0] == b'/' {
            return false;
        }
        let mut class = &pattern[ONE..close];
        let negated = class.first() == Some(&b'!') || class.first() == Some(&b'^');
        if negated {
            class = &class[ONE..];
        }
        let matched = class_matches(class, path[0]);
        if matched != negated {
            return glob_matches(&pattern[close + ONE..], &path[ONE..]);
        }
        return false;
    }
    !path.is_empty() && pattern[0] == path[0] && glob_matches(&pattern[ONE..], &path[ONE..])
}

fn class_matches(class: &[u8], byte: u8) -> bool {
    let mut index = EMPTY;
    while index < class.len() {
        if class.get(index + ONE) == Some(&b'-')
            && let Some(end) = class.get(index + 2)
        {
            if class[index] <= byte && byte <= *end {
                return true;
            }
            index += 3;
            continue;
        }
        if class[index] == byte {
            return true;
        }
        index += ONE;
    }
    false
}

fn parse_tree_oid(repo: &Repository, bytes: &[u8]) -> Result<Oid, Error> {
    let line =
        bytes.split(|byte| *byte == b'\n').next().ok_or_else(|| refused("commit tree missing"))?;
    let value = line.strip_prefix(b"tree ").ok_or_else(|| refused("commit tree missing"))?;
    let value = std::str::from_utf8(value).map_err(|error| refused(error.to_string()))?;
    parse_repository_oid(repo, value).map_err(|error| git_err(OPERATION, error))
}

fn rewrite_headers(bytes: &[u8], tree: Oid, parents: &[Oid]) -> Result<(Vec<u8>, bool), Error> {
    rewrite_object_headers(bytes, b"tree ", tree, Some(parents))
}

fn rewrite_tag(bytes: &[u8], target: Oid) -> Result<(Vec<u8>, bool), Error> {
    let (mut rewritten, header_signed) = rewrite_object_headers(bytes, b"object ", target, None)?;
    let signature_markers: [&[u8]; 4] = [
        b"-----BEGIN PGP SIGNATURE-----",
        b"-----BEGIN SSH SIGNATURE-----",
        b"-----BEGIN SIGNED MESSAGE-----",
        b"-----BEGIN PKCS7-----",
    ];
    let body_signed = signature_markers
        .iter()
        .filter_map(|marker| rewritten.windows(marker.len()).position(|window| window == *marker))
        .min();
    if let Some(position) = body_signed {
        rewritten.truncate(position);
    }
    Ok((rewritten, header_signed || body_signed.is_some()))
}

fn rewrite_object_headers(
    bytes: &[u8],
    key: &[u8],
    target: Oid,
    parents: Option<&[Oid]>,
) -> Result<(Vec<u8>, bool), Error> {
    let split = bytes
        .windows(2)
        .position(|window| window == b"\n\n")
        .ok_or_else(|| refused("object header terminator missing"))?;
    let header = &bytes[..split];
    let body = &bytes[split + 2..];
    let mut result = Vec::new();
    result.extend_from_slice(key);
    result.extend_from_slice(target.to_string().as_bytes());
    result.push(b'\n');
    if let Some(parents) = parents {
        for parent in parents {
            result.extend_from_slice(b"parent ");
            result.extend_from_slice(parent.to_string().as_bytes());
            result.push(b'\n');
        }
    }
    let mut signed = false;
    let mut skip_continuation = false;
    for line in header.split(|byte| *byte == b'\n') {
        if line.starts_with(b" ") {
            if !skip_continuation {
                result.extend_from_slice(line);
                result.push(b'\n');
            }
            continue;
        }
        skip_continuation = line.starts_with(b"gpgsig ") || line.starts_with(b"gpgsig-sha256 ");
        if skip_continuation {
            signed = true;
            continue;
        }
        if line.starts_with(key) || parents.is_some() && line.starts_with(b"parent ") {
            continue;
        }
        result.extend_from_slice(line);
        result.push(b'\n');
    }
    result.push(b'\n');
    result.extend_from_slice(body);
    Ok((result, signed))
}

fn random_id() -> Result<String, Error> {
    let mut bytes = [0_u8; RANDOM_BYTES];
    getrandom::fill(&mut bytes).map_err(|error| refused(error.to_string()))?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn manifest_path(repo: &Repository, id: &str) -> Result<std::path::PathBuf, Error> {
    if id.is_empty() || !id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(refused("invalid purge id"));
    }
    Ok(repo.commondir().join(MANIFEST_DIR).join(format!("{id}.json")))
}

fn finalizing_path(repo: &Repository, id: &str) -> Result<std::path::PathBuf, Error> {
    manifest_path(repo, id).map(|path| path.with_extension("finalizing"))
}

fn write_manifest(repo: &Repository, manifest: &PurgeManifest) -> Result<(), Error> {
    let path = manifest_path(repo, &manifest.purge_id)?;
    let parent = path.parent().ok_or_else(|| refused("manifest directory missing"))?;
    let manifest_root = parent.parent().ok_or_else(|| refused("manifest root missing"))?;
    fs::create_dir_all(manifest_root).map_err(|error| refused(error.to_string()))?;
    fs::File::open(repo.commondir())
        .and_then(|directory| directory.sync_all())
        .map_err(|error| refused(error.to_string()))?;
    fs::create_dir_all(parent).map_err(|error| refused(error.to_string()))?;
    fs::File::open(manifest_root)
        .and_then(|directory| directory.sync_all())
        .map_err(|error| refused(error.to_string()))?;
    let bytes = serde_json::to_vec(manifest).map_err(|error| refused(error.to_string()))?;
    crate::atomic_write::publish(&path, &bytes, true).map_err(|error| refused(error.to_string()))
}

fn read_manifest(repo: &Repository, id: &str) -> Result<PurgeManifest, Error> {
    let path = manifest_path(repo, id)?;
    let file = fs::File::open(path).map_err(|error| refused(error.to_string()))?;
    if file.metadata().map_err(|error| refused(error.to_string()))?.len() > MAX_MANIFEST_BYTES {
        return Err(refused("purge manifest too large"));
    }
    let manifest: PurgeManifest =
        serde_json::from_reader(file).map_err(|error| refused(error.to_string()))?;
    if manifest.purge_id != id {
        return Err(refused("purge manifest id mismatch"));
    }
    Ok(manifest)
}

fn remove_manifest(repo: &Repository, id: &str) -> Result<(), Error> {
    fs::remove_file(manifest_path(repo, id)?).map_err(|error| refused(error.to_string()))
}

fn change_oids(repo: &Repository, change: &RefChange) -> Result<(Oid, Oid), Error> {
    let parse =
        |oid: &str| parse_repository_oid(repo, oid).map_err(|error| git_err(OPERATION, error));
    Ok((parse(&change.old_oid)?, parse(&change.new_oid)?))
}

fn publish_purge(
    repo: &Repository,
    manifest: &PurgeManifest,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let mut backups = Vec::new();
    let mut rewrites = Vec::new();
    for change in &manifest.refs {
        let (old, new) = change_oids(repo, change)?;
        backups.push((change.backup_ref.as_str(), (None, Some(old))));
        rewrites.push((change.ref_name.as_str(), (Some(old), Some(new))));
    }
    let Err(error) = apply_ref_updates(repo, &backups, environment)
        .and_then(|()| apply_ref_updates(repo, &rewrites, environment))
    else {
        return Ok(());
    };
    let rollback = match any_ref_rewritten(repo, &rewrites) {
        Ok(false) => discard_purge(repo, manifest, environment),
        Ok(true) => Err(refused(format!(
            "purge {} rewrote some refs; undo it to restore them",
            manifest.purge_id
        ))),
        Err(error) => Err(error),
    };
    Err(with_rollback(error, rollback))
}

fn any_ref_rewritten(repo: &Repository, rewrites: &[RefUpdate<'_>]) -> Result<bool, Error> {
    for (name, (_, new)) in rewrites {
        if observed_ref_target(repo, name)? == *new {
            return Ok(true);
        }
    }
    Ok(false)
}

fn discard_purge(
    repo: &Repository,
    manifest: &PurgeManifest,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let mut backups = Vec::new();
    for change in &manifest.refs {
        if direct_target(repo, &change.backup_ref)?.is_some() {
            let (old, _) = change_oids(repo, change)?;
            backups.push((change.backup_ref.as_str(), (Some(old), None)));
        }
    }
    apply_ref_updates(repo, &backups, environment)?;
    remove_manifest(repo, &manifest.purge_id)
}

fn apply_ref_updates(
    repo: &Repository,
    updates: &[RefUpdate<'_>],
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    let mut shared = Vec::new();
    let mut detached = Vec::new();
    for update in updates {
        match detached_head_owner(repo, update.0)? {
            Some(owner) => detached.push((owner, *update)),
            None => shared.push(*update),
        }
    }
    let mut staged = vec![stage_ref_updates(repo, &shared, false, environment)?];
    for (owner, update) in &detached {
        staged.push(stage_ref_updates(owner, &[*update], true, environment)?);
    }
    let mut prepared: Vec<RefTransaction<'_>> = Vec::new();
    for transaction in staged {
        match transaction.prepare() {
            Ok(transaction) => prepared.push(transaction),
            Err(error) => {
                return Err(prepared.into_iter().fold(error, |error, other| other.abort(error)));
            }
        }
    }
    let mut pending = prepared.into_iter();
    while let Some(transaction) = pending.next() {
        if let Err(error) = transaction.finish() {
            return Err(pending.fold(error, |error, other| other.abort(error)));
        }
    }
    Ok(())
}

fn stage_ref_updates<'repo>(
    repo: &'repo Repository,
    updates: &[RefUpdate<'_>],
    detached: bool,
    environment: GitEnvironmentPolicy,
) -> Result<RefTransaction<'repo>, Error> {
    let mut transaction = transaction(repo, environment, OPERATION)?;
    for (label, (expected, target)) in updates {
        let name = if detached { HEAD } else { *label };
        transaction.lock_ref(name)?;
        if direct_target(repo, name)? != *expected {
            return Err(refused(*label));
        }
        match target {
            Some(oid) => transaction.set_target(name, *oid, None, OPERATION),
            None => transaction.remove(name),
        }?;
    }
    Ok(transaction)
}

fn reset_index_to_head(repo: &Repository) -> Result<(), Error> {
    let head = repo.head().map_err(|error| git_err(OPERATION, error))?;
    let target = head.peel(ObjectType::Commit).map_err(|error| git_err(OPERATION, error))?;
    let skip_worktree = IndexEntryExtendedFlag::SKIP_WORKTREE.bits();
    let mut index = repo.index().map_err(|error| git_err(OPERATION, error))?;
    index.read(true).map_err(|error| git_err(OPERATION, error))?;
    let skipped: HashSet<Vec<u8>> = index
        .iter()
        .filter(|entry| entry.flags_extended & skip_worktree != 0)
        .map(|entry| entry.path)
        .collect();
    repo.reset(&target, ResetType::Mixed, None).map_err(|error| git_err(OPERATION, error))?;
    if !skipped.is_empty() {
        index.read(true).map_err(|error| git_err(OPERATION, error))?;
        let kept: Vec<IndexEntry> =
            index.iter().filter(|entry| skipped.contains(&entry.path)).collect();
        for mut entry in kept {
            entry.flags_extended |= skip_worktree;
            index.add(&entry).map_err(|error| git_err(OPERATION, error))?;
        }
        index.write().map_err(|error| git_err(OPERATION, error))?;
    }
    repo.reference(ORIG_HEAD, target.id(), true, OPERATION)
        .map(|_| ())
        .map_err(|error| git_err(OPERATION, error))
}

fn refresh_worktree_indexes(repo: &Repository) -> Result<(), Error> {
    let main = open_repository_directory(repo.commondir(), OPERATION)?;
    if !main.is_bare() {
        reset_index_to_head(&main)?;
    }
    let names = repo.worktrees().map_err(|error| git_err(OPERATION, error))?;
    for name in names.iter() {
        let name = name.map_err(|error| git_err(OPERATION, error))?;
        let worktree = repo.find_worktree(name).map_err(|error| git_err(OPERATION, error))?;
        let linked = open_repository_from_worktree(&worktree, OPERATION)?;
        reset_index_to_head(&linked)?;
    }
    Ok(())
}

fn preflight_gitignore(repo: &Repository, request: &PurgeRequest) -> Result<(), Error> {
    let workdir = repo.workdir().ok_or_else(|| refused("gitignore requires a worktree"))?;
    match fs::symlink_metadata(workdir.join(".gitignore")) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return Err(Error::Validation { reason: GITIGNORE_SYMLINK.to_owned() });
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(refused(error.to_string())),
    }
    for matcher in &request.paths {
        if let PathMatcher::Exact { path } = matcher {
            gitignore_pattern(path)?;
        }
    }
    fs::metadata(workdir).map_err(|error| refused(error.to_string()))?;
    Ok(())
}

fn append_gitignore(repo: &Repository, request: &PurgeRequest) -> Result<(), Error> {
    let workdir = repo.workdir().ok_or_else(|| refused("gitignore requires a worktree"))?;
    let ignore_path = workdir.join(".gitignore");
    match fs::symlink_metadata(&ignore_path) {
        Ok(metadata) if metadata.file_type().is_symlink() => {
            return Err(Error::Validation { reason: GITIGNORE_SYMLINK.to_owned() });
        }
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(refused(error.to_string())),
    };
    let mut options = fs::OpenOptions::new();
    options.read(true).append(true).create(true);
    #[cfg(unix)]
    options.custom_flags(libc::O_NOFOLLOW);
    let mut file = options.open(&ignore_path).map_err(|error| {
        #[cfg(unix)]
        if error.raw_os_error() == Some(libc::ELOOP) {
            return Error::Validation { reason: GITIGNORE_SYMLINK.to_owned() };
        }
        refused(error.to_string())
    })?;
    let length = file.seek(SeekFrom::End(0)).map_err(|error| refused(error.to_string()))?;
    if length > 0
        && request.paths.iter().any(|matcher| matches!(matcher, PathMatcher::Exact { .. }))
    {
        file.seek(SeekFrom::End(-1)).map_err(|error| refused(error.to_string()))?;
        let mut last = [0_u8; 1];
        file.read_exact(&mut last).map_err(|error| refused(error.to_string()))?;
        if last[0] != b'\n' {
            file.write_all(b"\n").map_err(|error| refused(error.to_string()))?;
        }
    }
    for matcher in &request.paths {
        if let PathMatcher::Exact { path } = matcher {
            let text = gitignore_pattern(path)?;
            writeln!(file, "/{text}").map_err(|error| refused(error.to_string()))?;
        }
    }
    file.sync_all().map_err(|error| refused(error.to_string()))?;
    fs::File::open(workdir)
        .and_then(|directory| directory.sync_all())
        .map_err(|error| refused(error.to_string()))
}

fn gitignore_pattern(path: &[u8]) -> Result<String, Error> {
    let value = std::str::from_utf8(path).map_err(|error| refused(error.to_string()))?;
    if value.contains('\n') || value.contains('\r') {
        return Err(refused("gitignore cannot represent a newline in an exact path"));
    }
    let mut escaped = String::new();
    let trailing_start = value.trim_end_matches(' ').len();
    for (position, character) in value.char_indices() {
        if character == ' ' && position >= trailing_start {
            escaped.push('\\');
        }
        if matches!(character, '\\' | '*' | '?' | '[' | ']' | '#' | '!') {
            escaped.push('\\');
        }
        escaped.push(character);
    }
    Ok(escaped)
}

fn is_symbolic_remote_alias(reference: &Reference<'_>) -> bool {
    reference.kind() == Some(ReferenceType::Symbolic)
}

fn remote_refs_containing(
    repo: &Repository,
    request: &PurgeRequest,
    regexes: &[Regex],
) -> Result<Vec<RemoteRef>, Error> {
    let mut result = Vec::new();
    let mut tree_cache = HashMap::new();
    let mut commit_cache = HashMap::new();
    let mut blob_cache = HashMap::new();
    for reference in
        repo.references_glob("refs/remotes/*").map_err(|error| git_err(OPERATION, error))?
    {
        let reference = reference.map_err(|error| git_err(OPERATION, error))?;
        let name = reference.name().map_err(|error| git_err(OPERATION, error))?;
        let malformed = || Error::HistoryPurgeMalformedRemoteRef { ref_name: name.to_owned() };
        let remainder = name.strip_prefix(REMOTE_BRANCH_REF_PREFIX).ok_or_else(malformed)?;
        let (remote, branch) = remainder.split_once('/').ok_or_else(malformed)?;
        if remote.is_empty() || branch.is_empty() {
            return Err(malformed());
        }
        if is_symbolic_remote_alias(&reference) {
            continue;
        }
        let resolved = reference.resolve().map_err(|error| git_err(OPERATION, error))?;
        let oid = resolved.target().ok_or_else(malformed)?;
        let mut walk = repo.revwalk().map_err(|error| git_err(OPERATION, error))?;
        walk.push(oid).map_err(|error| git_err(OPERATION, error))?;
        let mut affected = false;
        for item in walk {
            let commit = repo
                .find_commit(item.map_err(|error| git_err(OPERATION, error))?)
                .map_err(|error| git_err(OPERATION, error))?;
            let contains = if let Some(cached) = commit_cache.get(&commit.id()) {
                *cached
            } else {
                let contains = tree_contains(
                    repo,
                    commit.tree_id(),
                    b"",
                    request,
                    regexes,
                    &mut tree_cache,
                    &mut blob_cache,
                )?;
                commit_cache.insert(commit.id(), contains);
                contains
            };
            if contains {
                affected = true;
                break;
            }
        }
        if affected {
            result.push(RemoteRef {
                remote: remote.to_owned(),
                branch: branch.to_owned(),
                ref_name: name.to_owned(),
                old_remote_oid: oid.to_string(),
            });
        }
    }
    result.sort_by(|left, right| left.ref_name.cmp(&right.ref_name));
    Ok(result)
}

fn tree_contains(
    repo: &Repository,
    oid: Oid,
    prefix: &[u8],
    request: &PurgeRequest,
    regexes: &[Regex],
    cache: &mut HashMap<(Oid, Vec<u8>), bool>,
    blob_cache: &mut HashMap<Oid, bool>,
) -> Result<bool, Error> {
    let key = (oid, prefix.to_vec());
    if let Some(cached) = cache.get(&key) {
        return Ok(*cached);
    }
    let tree = repo.find_tree(oid).map_err(|error| git_err(OPERATION, error))?;
    for entry in tree.iter() {
        let mut path = prefix.to_vec();
        path.extend_from_slice(entry.name_bytes());
        if request.paths.iter().any(|pattern| path_matches(pattern, &path)) {
            cache.insert(key, true);
            return Ok(true);
        }
        if entry.kind() == Some(ObjectType::Tree) {
            path.push(b'/');
            if tree_contains(repo, entry.id(), &path, request, regexes, cache, blob_cache)? {
                cache.insert(key, true);
                return Ok(true);
            }
        } else if entry.kind() == Some(ObjectType::Blob)
            && blob_contains_secret(repo, entry.id(), request, regexes, blob_cache)?
        {
            cache.insert(key, true);
            return Ok(true);
        }
    }
    cache.insert(key, false);
    Ok(false)
}

fn blob_contains_secret(
    repo: &Repository,
    oid: Oid,
    request: &PurgeRequest,
    regexes: &[Regex],
    cache: &mut HashMap<Oid, bool>,
) -> Result<bool, Error> {
    if let Some(cached) = cache.get(&oid) {
        return Ok(*cached);
    }
    if request.replace_text.is_empty() {
        cache.insert(oid, false);
        return Ok(false);
    }
    let odb = repo.odb().map_err(|error| git_err(OPERATION, error))?;
    let object = odb.read(oid).map_err(|error| object_error(oid, error))?;
    let bytes = object.data();
    let found = request.replace_text.iter().any(|pattern| match pattern {
        SecretPattern::Literal { bytes: literal } => {
            bytes.windows(literal.len()).any(|window| window == literal)
        }
        SecretPattern::Regex { .. } => regexes.iter().any(|regex| regex.is_match(bytes)),
    });
    cache.insert(oid, found);
    Ok(found)
}
