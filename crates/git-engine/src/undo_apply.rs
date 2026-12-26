use std::collections::{BTreeMap, BTreeSet};

use git2::{ErrorCode, Oid, Repository};
use shared_errors::{Error, UndoRejection};
use shared_types::{UndoKind, UndoOutcome, UndoRequest, UndoStep, UndoStepStatus};

use super::{
    HEAD_REF, OPERATION, RefValueRecord, UndoEntry, UndoMessage, UndoMessageStatus, empty_tree,
    git_error, paused, read_entry, read_ref_value,
};
use crate::ref_ledger::{UNDO_REF_PREFIX, worktree_identity};
use crate::ref_transaction::{RefTransaction, refuse_branch_use, transaction};
use crate::{GitEnvironmentPolicy, repository::open_repository};

#[path = "undo_checkout.rs"]
mod checkout;
#[path = "undo_config.rs"]
mod config;
#[path = "undo_stash.rs"]
mod stash;

const DISCARD_KEPT_WARNING: &str =
    "The uncommitted changes the reset discarded are in Discarded changes.";
const DISCARD_PARTLY_WARNING: &str = "Some uncommitted changes the reset discarded are in Discarded \
     changes; the others were not saved and are lost.";
const DISCARD_LOST_WARNING: &str =
    "The uncommitted changes the reset discarded were not saved and are lost.";
const DISCARD_GONE_WARNING: &str =
    "The uncommitted changes the reset discarded are no longer kept.";
const UNDO_REFLOG: &str = "gitvane: undo";
const REDO_REFLOG: &str = "gitvane: redo";
const STASH_EFFECT: &str = "stash apply has no recorded before and after file/index state";
const STASH_POSITION_WARNING: &str =
    "The restored stash is the newest entry; its previous position is not preserved.";
const LEGACY_SCOPE: &str = "this older entry does not establish a complete replayed branch scope";
const MIXED_WARNING: &str =
    "The previous staged selection is not rebuilt; the index now matches the target commit.";
const PUBLISHED_WARNING: &str = "These commits remain on remote-tracking refs from the last fetch; the branch may be behind; this does not push";
const MISSING_DESTINATION: &str = "the entry does not record the destination branch tip";
const UNBORN_DESTINATION: &str =
    "the entry does not record a checkout destination for this unborn branch";
const LEGACY_CONFIG_WARNING: &str =
    "This older entry has no branch configuration; upstream configuration is not restored.";

pub(super) fn rejected(reason: UndoRejection) -> Error {
    Error::Undo { reason }
}

pub(super) fn object_error(error: git2::Error) -> Error {
    if error.code() == ErrorCode::NotFound {
        return rejected(UndoRejection::ObjectsMissing);
    }
    git_error(error)
}

fn unsupported(effect: &str) -> Error {
    rejected(UndoRejection::UnsupportedEffect { effect: effect.to_owned() })
}

pub fn apply_undo(
    path: &str,
    request: &UndoRequest,
    environment: GitEnvironmentPolicy,
) -> Result<UndoOutcome, Error> {
    apply(path, request, environment, false)
}

pub fn apply_redo(
    path: &str,
    request: &UndoRequest,
    environment: GitEnvironmentPolicy,
) -> Result<UndoOutcome, Error> {
    apply(path, request, environment, true)
}

fn entries(repo: &Repository) -> Result<Vec<UndoEntry>, Error> {
    let mut entries = Vec::new();
    let identity = worktree_identity(repo);
    for reference in crate::ref_ledger::refs_glob(OPERATION, repo, UNDO_REF_PREFIX)? {
        if let Some(entry) = super::read_entry_tolerant(repo, &reference)
            && entry.message.worktree == identity
        {
            entries.push(entry);
        }
    }
    Ok(entries)
}

fn select(repo: &mut Repository, request: &UndoRequest, redo: bool) -> Result<UndoEntry, Error> {
    if let Some(id) = &request.entry_id {
        Oid::from_str(id).map_err(|_| rejected(UndoRejection::EntryChanged))?;
        let reference =
            repo.find_reference(&format!("{UNDO_REF_PREFIX}{id}")).map_err(|error| {
                if error.code() == ErrorCode::NotFound {
                    rejected(UndoRejection::EntryChanged)
                } else {
                    git_error(error)
                }
            })?;
        let entry =
            read_entry(repo, &reference)?.ok_or_else(|| rejected(UndoRejection::EntryChanged))?;
        if entry.message.worktree != worktree_identity(repo) {
            return Err(rejected(UndoRejection::EntryChanged));
        }
    }
    let mut candidates = Vec::new();
    for entry in entries(repo)? {
        if entry.message.status == UndoMessageStatus::Pending
            && super::pending_matches_current(repo, &entry.message)?
        {
            continue;
        }
        candidates.push(entry);
    }
    let newest_recorded = candidates
        .iter()
        .filter(|entry| entry.message.status != UndoMessageStatus::Pending)
        .map(|entry| entry.message.created_at_ms)
        .max();
    for entry in &mut candidates {
        if entry.message.status == UndoMessageStatus::Undone
            && newest_recorded.is_some_and(|created| created > entry.message.changed_at_ms)
        {
            entry.message.status = UndoMessageStatus::Superseded;
        }
    }
    if let Some(id) = &request.entry_id {
        let chosen = candidates
            .iter()
            .find(|entry| &entry.id == id)
            .ok_or_else(|| rejected(UndoRejection::EntryChanged))?;
        if let Some(blocker) = candidates.iter().find(|entry| {
            entry.message.status == UndoMessageStatus::Pending
                && entry.message.created_at_ms >= chosen.message.created_at_ms
        }) {
            return Err(rejected(UndoRejection::Interrupted { entry_id: blocker.id.clone() }));
        }
        return candidates
            .into_iter()
            .find(|entry| &entry.id == id)
            .ok_or_else(|| rejected(UndoRejection::EntryChanged));
    }
    candidates.sort_by_key(|entry| {
        if redo { entry.message.changed_at_ms } else { entry.message.created_at_ms }
    });
    candidates
        .into_iter()
        .rev()
        .find(|entry| match entry.message.status {
            UndoMessageStatus::Pending => !redo,
            UndoMessageStatus::Applied => !redo,
            UndoMessageStatus::Undone => redo,
            UndoMessageStatus::Superseded => false,
        })
        .ok_or_else(|| {
            rejected(if redo { UndoRejection::NothingToRedo } else { UndoRejection::NothingToUndo })
        })
}

fn expected(tracked: &super::TrackedRef, redo: bool) -> &Option<RefValueRecord> {
    if redo { &tracked.before } else { &tracked.after }
}

fn target(tracked: &super::TrackedRef, redo: bool) -> &Option<RefValueRecord> {
    expected(tracked, !redo)
}

fn display(value: Option<RefValueRecord>) -> Option<String> {
    value.map(|value| match value {
        RefValueRecord::Object { oid } => oid,
        RefValueRecord::Symbolic { target } => target,
    })
}

fn require_ref(
    repo: &Repository,
    name: &str,
    expected: &Option<RefValueRecord>,
) -> Result<(), Error> {
    let actual = read_ref_value(repo, name)?;
    if &actual != expected {
        return Err(rejected(UndoRejection::RefMoved {
            name: name.to_owned(),
            expected: display(expected.clone()),
            actual: display(actual),
        }));
    }
    Ok(())
}

fn validate(entry: &UndoEntry, redo: bool) -> Result<(), Error> {
    let status = entry.message.status;
    if status == UndoMessageStatus::Pending {
        return Err(rejected(UndoRejection::Interrupted { entry_id: entry.id.clone() }));
    }
    if status != if redo { UndoMessageStatus::Undone } else { UndoMessageStatus::Applied } {
        return Err(rejected(UndoRejection::EntryChanged));
    }
    if entry.message.recording_version < super::RECORDING_VERSION
        && matches!(entry.message.kind, UndoKind::Rebase | UndoKind::Merge)
    {
        return Err(unsupported(LEGACY_SCOPE));
    }
    let mut names = BTreeSet::new();
    for tracked in &entry.message.refs {
        if !names.insert(tracked.name.clone())
            || !(tracked.name == HEAD_REF
                || tracked.name.starts_with("refs/heads/")
                || tracked.name.starts_with("refs/tags/"))
            || !git2::Reference::is_valid_name(&tracked.name)
        {
            return Err(rejected(UndoRejection::EntryChanged));
        }
        for value in [&tracked.before, &tracked.after].into_iter().flatten() {
            if let RefValueRecord::Symbolic { target } = value
                && (tracked.name != HEAD_REF
                    || !target.starts_with("refs/heads/")
                    || !git2::Reference::is_valid_name(target))
            {
                return Err(rejected(UndoRejection::EntryChanged));
            }
        }
    }
    for tracked in &entry.message.refs {
        for value in [&tracked.before, &tracked.after].into_iter().flatten() {
            if let RefValueRecord::Symbolic { target } = value
                && !names.contains(target)
            {
                return Err(unsupported(MISSING_DESTINATION));
            }
        }
    }
    let branches: BTreeSet<&str> = names
        .iter()
        .filter(|name| name.starts_with("refs/heads/"))
        .map(|name| name.as_str())
        .collect();
    for configs in [&entry.message.branch_config_before, &entry.message.branch_config_after]
        .into_iter()
        .flatten()
    {
        let references: BTreeSet<&str> =
            configs.iter().map(|config| config.reference.as_str()).collect();
        if references.len() != configs.len() || references != branches {
            return Err(rejected(UndoRejection::EntryChanged));
        }
        for config in configs {
            let branch = config
                .reference
                .strip_prefix("refs/heads/")
                .ok_or_else(|| rejected(UndoRejection::EntryChanged))?;
            let section = format!("branch.{branch}");
            if config
                .values
                .iter()
                .any(|(key, _)| !key.rsplit_once('.').is_some_and(|(prefix, _)| prefix == section))
            {
                return Err(rejected(UndoRejection::EntryChanged));
            }
        }
    }
    Ok(())
}

fn head_oid(
    repo: &Repository,
    message: &UndoMessage,
    redo: bool,
    destination: bool,
) -> Result<Option<Oid>, Error> {
    let mut name = HEAD_REF.to_owned();
    let mut visited = BTreeSet::new();
    loop {
        if !visited.insert(name.clone()) {
            return Err(rejected(UndoRejection::EntryChanged));
        }
        let recorded = message.refs.iter().find(|tracked| tracked.name == name);
        let value = match recorded {
            Some(tracked) => {
                if destination {
                    target(tracked, redo).clone()
                } else {
                    expected(tracked, redo).clone()
                }
            }
            None => read_ref_value(repo, &name)?,
        };
        match value {
            Some(RefValueRecord::Object { oid }) => {
                return Oid::from_str(&oid).map(Some).map_err(git_error);
            }
            Some(RefValueRecord::Symbolic { target }) => name = target,
            None => return Ok(None),
        }
    }
}

fn require_objects(repo: &Repository, message: &UndoMessage) -> Result<(), Error> {
    for tracked in &message.refs {
        for value in [&tracked.before, &tracked.after].into_iter().flatten() {
            if let RefValueRecord::Object { oid } = value {
                let oid = Oid::from_str(oid).map_err(git_error)?;
                match repo.find_object(oid, None) {
                    Ok(_) => {}
                    Err(error) if error.code() == ErrorCode::NotFound => {
                        return Err(rejected(UndoRejection::ObjectsMissing));
                    }
                    Err(error) => return Err(git_error(error)),
                }
            }
        }
    }
    Ok(())
}

fn stage(
    transaction: &mut RefTransaction<'_>,
    name: &str,
    value: &Option<RefValueRecord>,
    signature: &git2::Signature<'_>,
    reflog: &str,
) -> Result<(), Error> {
    match value {
        Some(RefValueRecord::Object { oid }) => transaction.set_target(
            name,
            Oid::from_str(oid).map_err(git_error)?,
            Some(signature),
            reflog,
        ),
        Some(RefValueRecord::Symbolic { target }) => {
            transaction.set_symbolic_target(name, target, Some(signature), reflog)
        }
        None => transaction.remove(name),
    }
}

pub(super) fn revision(repo: &Repository, entry: &UndoEntry) -> Result<Oid, Error> {
    let previous = repo.find_commit(entry.oid).map_err(git_error)?;
    let signature =
        git2::Signature::now(super::SIGNATURE_NAME, super::SIGNATURE_EMAIL).map_err(git_error)?;
    let tree = super::entry_tree(repo, &entry.message)?;
    let text = serde_json::to_string(&entry.message)
        .map_err(|error| Error::Validation { reason: error.to_string() })?;
    let refs: Vec<_> = entry
        .message
        .refs
        .iter()
        .flat_map(|tracked| {
            [&tracked.before, &tracked.after].into_iter().map(move |value| super::ResolvedRef {
                name: tracked.name.clone(),
                value: value.clone(),
            })
        })
        .collect();
    let stash: Vec<_> = entry
        .message
        .stash_before
        .iter()
        .chain(entry.message.stash_after.iter().flatten())
        .cloned()
        .collect();
    let mut parents = vec![previous];
    for oid in super::entry_parents(repo, &refs, &stash)? {
        if oid != entry.oid {
            parents.push(repo.find_commit(oid).map_err(git_error)?);
        }
    }
    let parents: Vec<_> = parents.iter().collect();
    let oid =
        repo.commit(None, &signature, &signature, &text, &tree, &parents).map_err(git_error)?;
    crate::ref_ledger::sync_objects(OPERATION, repo, oid, &tree)?;
    Ok(oid)
}

pub(super) fn supersede(repo: &Repository, environment: GitEnvironmentPolicy) -> Result<(), Error> {
    for mut entry in entries(repo)? {
        if entry.message.status != UndoMessageStatus::Undone {
            continue;
        }
        let name = format!("{UNDO_REF_PREFIX}{}", entry.id);
        let mut transaction = transaction(repo, environment, OPERATION)?;
        transaction.lock_ref(&name)?;
        require_ref(repo, &name, &Some(RefValueRecord::Object { oid: entry.oid.to_string() }))?;
        entry.message.status = UndoMessageStatus::Superseded;
        let oid = revision(repo, &entry)?;
        let signature = git2::Signature::now(super::SIGNATURE_NAME, super::SIGNATURE_EMAIL)
            .map_err(git_error)?;
        transaction.set_target(&name, oid, Some(&signature), UNDO_REFLOG)?;
        transaction.finish()?;
    }
    Ok(())
}

type PublicationRefs = BTreeMap<String, Option<RefValueRecord>>;

fn publication_refs(repo: &Repository) -> Result<PublicationRefs, Error> {
    let mut refs = BTreeMap::from([(HEAD_REF.to_owned(), read_ref_value(repo, HEAD_REF)?)]);
    for reference in repo.references().map_err(git_error)? {
        let reference = reference.map_err(git_error)?;
        let name = reference.name().map_err(git_error)?;
        if ["refs/heads/", "refs/tags/", "refs/remotes/"]
            .iter()
            .any(|prefix| name.starts_with(*prefix))
        {
            refs.insert(name.to_owned(), Some(super::ref_value(&reference)?));
        }
    }
    let mut pending: Vec<_> = refs
        .values()
        .filter_map(|value| match value {
            Some(RefValueRecord::Symbolic { target }) => Some(target.clone()),
            _ => None,
        })
        .collect();
    while let Some(name) = pending.pop() {
        if refs.contains_key(&name) {
            continue;
        }
        let value = read_ref_value(repo, &name)?;
        if let Some(RefValueRecord::Symbolic { target }) = &value {
            pending.push(target.clone());
        }
        refs.insert(name, value);
    }
    Ok(refs)
}

fn publication_tip(
    repo: &Repository,
    refs: &PublicationRefs,
    message: &UndoMessage,
    redo: bool,
    name: &str,
    destination: bool,
) -> Result<Option<Oid>, Error> {
    let mut name = name.to_owned();
    let mut seen = BTreeSet::new();
    loop {
        if !seen.insert(name.clone()) {
            return Err(rejected(UndoRejection::EntryChanged));
        }
        let value = match message.refs.iter().find(|tracked| tracked.name == name) {
            Some(tracked) if destination => target(tracked, redo).as_ref(),
            _ => refs.get(&name).and_then(Option::as_ref),
        };
        match value {
            Some(RefValueRecord::Symbolic { target }) => name = target.clone(),
            Some(RefValueRecord::Object { oid }) => {
                let object = repo
                    .find_object(Oid::from_str(oid).map_err(git_error)?, None)
                    .map_err(object_error)?;
                return match object.peel_to_commit() {
                    Ok(commit) => Ok(Some(commit.id())),
                    Err(error)
                        if matches!(error.code(), ErrorCode::Peel | ErrorCode::InvalidSpec) =>
                    {
                        Ok(None)
                    }
                    Err(error) => Err(object_error(error)),
                };
            }
            None => return Ok(None),
        }
    }
}

fn published(
    repo: &Repository,
    refs: &PublicationRefs,
    message: &UndoMessage,
    redo: bool,
) -> Result<Vec<String>, Error> {
    let names: BTreeSet<_> = refs
        .keys()
        .map(String::as_str)
        .chain(message.refs.iter().map(|tracked| tracked.name.as_str()))
        .filter(|name| {
            *name == HEAD_REF || name.starts_with("refs/heads/") || name.starts_with("refs/tags/")
        })
        .collect();
    let mut deleted = BTreeSet::new();
    let mut hidden = BTreeSet::new();
    let mut remotes = BTreeSet::new();
    for name in names {
        let before = publication_tip(repo, refs, message, redo, name, false)?;
        let after = publication_tip(repo, refs, message, redo, name, true)?;
        if before != after {
            if name.starts_with("refs/heads/")
                && let (Some(before), Some(after)) = (before, after)
            {
                remotes.extend(crate::branch_containment::published_ranges(
                    repo,
                    &[before],
                    &[after],
                )?);
            } else {
                deleted.extend(before);
            }
        }
        hidden.extend(after);
    }
    remotes.extend(crate::branch_containment::published_ranges(
        repo,
        &deleted.into_iter().collect::<Vec<_>>(),
        &hidden.into_iter().collect::<Vec<_>>(),
    )?);
    Ok(remotes.into_iter().collect())
}

pub(super) fn moves_files(repo: &Repository, message: &UndoMessage) -> Result<bool, Error> {
    if message.kind == UndoKind::StashSave {
        return Ok(true);
    }
    if message.status == UndoMessageStatus::Pending
        || matches!(
            message.kind,
            UndoKind::Commit
                | UndoKind::Amend
                | UndoKind::ResetSoft
                | UndoKind::ResetMixed
                | UndoKind::StashApply
                | UndoKind::StashDrop
                | UndoKind::StashPop
        )
    {
        return Ok(false);
    }
    let tree = |destination| -> Result<Option<Oid>, Error> {
        match head_oid(repo, message, false, destination)? {
            Some(oid) => {
                repo.find_commit(oid).map(|commit| Some(commit.tree_id())).map_err(object_error)
            }
            None => Ok(None),
        }
    };
    Ok(tree(true)? != tree(false)?)
}

fn step(entry: &UndoEntry, oid: Oid, moves_files: bool) -> UndoStep {
    UndoStep {
        ref_effect: super::ref_effect(&entry.message),
        moves_files,
        entry_id: entry.id.clone(),
        expected_entry_oid: oid.to_string(),
        kind: entry.message.kind,
        label: entry.message.label.clone(),
        worktree_path: entry.message.worktree.clone(),
        created_at_ms: entry.message.created_at_ms,
        changed_at_ms: entry.message.changed_at_ms,
        status: match entry.message.status {
            UndoMessageStatus::Applied => UndoStepStatus::Applied,
            UndoMessageStatus::Undone => UndoStepStatus::Undone,
            UndoMessageStatus::Superseded => UndoStepStatus::Superseded,
            UndoMessageStatus::Pending => UndoStepStatus::Pending,
        },
    }
}

fn apply(
    path: &str,
    request: &UndoRequest,
    environment: GitEnvironmentPolicy,
    redo: bool,
) -> Result<UndoOutcome, Error> {
    let mut repo = open_repository(path)?;
    if paused(&repo)? {
        return Err(rejected(UndoRejection::OperationInProgress));
    }
    let mut entry = select(&mut repo, request, redo)?;
    validate(&entry, redo)?;
    let stash = stash::plan(&mut repo, &entry.message, redo)?;
    if request
        .expected_entry_oid
        .as_ref()
        .is_some_and(|expected| expected != &entry.oid.to_string())
    {
        return Err(rejected(UndoRejection::EntryChanged));
    }
    require_objects(&repo, &entry.message)?;
    if !redo {
        super::split::settle(&repo, &mut entry.message)?;
    }
    for tracked in &entry.message.refs {
        require_ref(&repo, &tracked.name, expected(tracked, redo))?;
    }
    let publication_refs = publication_refs(&repo)?;
    let remotes = published(&repo, &publication_refs, &entry.message, redo)?;
    if !remotes.is_empty() && !request.confirm_published {
        return Err(rejected(UndoRejection::NeedsConfirmation { remotes }));
    }
    let name = format!("{UNDO_REF_PREFIX}{}", entry.id);
    let mut transaction = transaction(&repo, environment, OPERATION)?;
    let mut names: BTreeSet<String> =
        entry.message.refs.iter().map(|tracked| tracked.name.clone()).collect();
    names.insert(HEAD_REF.to_owned());
    names.insert(name.clone());
    if stash.is_some() {
        names.insert(stash::STASH_REF.to_owned());
    }
    for name in &names {
        transaction.lock_ref(name)?;
    }
    require_ref(&repo, &name, &Some(RefValueRecord::Object { oid: entry.oid.to_string() }))?;
    if paused(&repo)? {
        return Err(rejected(UndoRejection::OperationInProgress));
    }
    for tracked in &entry.message.refs {
        require_ref(&repo, &tracked.name, expected(tracked, redo))?;
        if let Some(branch) = tracked.name.strip_prefix("refs/heads/") {
            refuse_branch_use(&repo, branch, |admin| admin == repo.path()).map_err(|error| {
                match error {
                    Error::WorktreeBranchCheckedOut { branch_name, worktree_path } => {
                        rejected(UndoRejection::CheckedOutElsewhere {
                            branch: branch_name,
                            worktree_path,
                        })
                    }
                    error => error,
                }
            })?;
        }
    }
    let moves_files = moves_files(&repo, &entry.message)?;
    if let Some(stash) = &stash {
        stash.require_current(&repo)?;
    }
    if publication_refs != self::publication_refs(&repo)? {
        return Err(rejected(UndoRejection::EntryChanged));
    }
    let mut warnings = Vec::new();
    if !remotes.is_empty() {
        warnings.push(format!("{PUBLISHED_WARNING}: {}", remotes.join(", ")));
    }
    let config_expected =
        if redo { &entry.message.branch_config_before } else { &entry.message.branch_config_after };
    let config_target =
        if redo { &entry.message.branch_config_after } else { &entry.message.branch_config_before };
    let mut config = match (config_expected, config_target) {
        (Some(expected), Some(target)) => config::ConfigChange::prepare(&repo, expected, target)?,
        _ => {
            if entry.message.refs.iter().any(|tracked| tracked.name.starts_with("refs/heads/")) {
                warnings.push(LEGACY_CONFIG_WARNING.to_owned());
            }
            None
        }
    };
    if entry.message.kind == UndoKind::StashApply {
        return Err(unsupported(STASH_EFFECT));
    }
    let move_files = moves_files && entry.message.kind != UndoKind::StashSave;
    let mixed = entry.message.kind == UndoKind::ResetMixed;
    let source = head_oid(&repo, &entry.message, redo, false)?;
    let destination = head_oid(&repo, &entry.message, redo, true)?;
    if move_files && source.is_some() && destination.is_none() {
        return Err(unsupported(UNBORN_DESTINATION));
    }
    let mut checkout = if let Some(split) = &entry.message.split {
        let target = if redo { &split.index_after } else { &split.index_before }.as_deref();
        checkout::Checkout::prepare_saved_index(&repo, &split.trees, target)?
    } else {
        match stash.as_ref().and_then(|stash| stash.saved) {
            Some(stash) => checkout::Checkout::prepare_stash(&repo, stash, redo)?,
            None => checkout::Checkout::prepare(
                &repo,
                source,
                destination,
                move_files,
                mixed,
                redo && entry.message.kind == UndoKind::ResetHard,
            )?,
        }
    };
    if mixed {
        warnings.push(MIXED_WARNING.to_owned());
    }
    let mut discard_id = None;
    if !redo {
        let lost = entry.message.discard_lost;
        let warning = match &entry.message.discard_id {
            Some(id) if crate::discard::is_kept(&repo, id)? => {
                discard_id = Some(id.clone());
                Some(if lost { DISCARD_PARTLY_WARNING } else { DISCARD_KEPT_WARNING })
            }
            Some(_) => Some(DISCARD_GONE_WARNING),
            None => lost.then_some(DISCARD_LOST_WARNING),
        };
        warnings.extend(warning.map(str::to_owned));
    }
    if !redo && matches!(entry.message.kind, UndoKind::StashDrop | UndoKind::StashPop) {
        warnings.push(STASH_POSITION_WARNING.to_owned());
    }
    let signature =
        git2::Signature::now(super::SIGNATURE_NAME, super::SIGNATURE_EMAIL).map_err(git_error)?;
    let reflog = if redo { REDO_REFLOG } else { UNDO_REFLOG };
    let mut changes: Vec<_> =
        entry.message.refs.iter().filter(|tracked| tracked.before != tracked.after).collect();
    changes.sort_by_key(|tracked| {
        matches!(target(tracked, redo), Some(RefValueRecord::Symbolic { .. }))
    });
    for tracked in changes {
        stage(&mut transaction, &tracked.name, target(tracked, redo), &signature, reflog)?;
    }
    if let Some(stash) = &stash {
        stash.stage(&repo, &mut transaction, &signature, reflog)?;
        if let Some(record) = stash.restored_record() {
            entry.message.stash_entry = Some(record);
        }
        if redo {
            entry.message.stash_after = Some(stash.destination.clone());
        } else {
            entry.message.stash_before = stash.destination.clone();
        }
    }
    entry.message.status =
        if redo { UndoMessageStatus::Applied } else { UndoMessageStatus::Undone };
    entry.message.changed_at_ms = super::next_timestamp(&repo)?;
    let oid = revision(&repo, &entry)?;
    transaction.set_target(&name, oid, Some(&signature), reflog)?;
    let _change = crate::open_change::OpenChange::begin(OPERATION)?;
    let transaction = transaction.prepare()?;
    if let Some(stash) = &stash
        && let Err(error) = stash.require_current(&repo)
    {
        return Err(transaction.abort(error));
    }
    if let Some(config) = &mut config
        && let Err(error) = config.apply()
    {
        return Err(transaction.abort(error));
    }
    if let Err(error) = checkout.apply(&repo) {
        let error = transaction.abort(error);
        return Err(rollback(error, &checkout, config.as_ref(), &repo));
    }
    if let Err(error) = transaction.finish() {
        return Err(rollback(error, &checkout, config.as_ref(), &repo));
    }
    checkout.release_and_refresh(&repo);
    let kept_stash = if entry.message.kind == UndoKind::Checkout {
        entry
            .message
            .stash_after
            .iter()
            .flatten()
            .find(|oid| !entry.message.stash_before.contains(oid))
            .cloned()
    } else {
        None
    };
    Ok(UndoOutcome {
        discard_id,
        kept_stash,
        step: step(&entry, oid, moves_files),
        opposite: UndoRequest {
            entry_id: Some(entry.id),
            expected_entry_oid: Some(oid.to_string()),
            confirm_published: false,
        },
        warnings,
    })
}

fn rollback(
    error: Error,
    checkout: &checkout::Checkout,
    config: Option<&config::ConfigChange>,
    repo: &Repository,
) -> Error {
    let error = crate::worktrees::with_rollback(error, checkout.restore(repo));
    match config {
        Some(config) => crate::worktrees::with_rollback(error, config.restore()),
        None => error,
    }
}
