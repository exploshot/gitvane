use std::collections::BTreeSet;
use std::io::ErrorKind;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use git2::{ErrorCode, Oid, Repository, Status, StatusOptions, Tree, Worktree};
use shared_errors::{Error, StashMutationRefusal, SwitchMutationContext, SwitchMutationRefusal};
use shared_types::{
    CheckoutOutcome, CheckoutRequest, StashEntry, StashPopRequest, StashSaveRequest,
    SwitchChangesChoice, SwitchReturnOutcome, SwitchReturnStatus, SwitchWithChangesOutcome,
    SwitchWithChangesRequest,
};
use text_sources::copy;

use crate::GitEnvironmentPolicy;
use crate::discard::replaced_by_folded_name;
use crate::external_filter::{filtered_statuses, with_clean_filters};
use crate::ref_prefixes::LOCAL_BRANCH_REF_PREFIX;
use crate::repository::{git_err, open_repository};
use crate::tree_switch::with_names_as_on_disk;

const HEAD: &str = "HEAD";
const SWITCH: &str = "switch_with_changes";
const RETURN_PREFIX: &str = "gitvane-switch-return: ";
const STASH_MESSAGE: &str = "GitVane local changes";
const MAIN_WORKTREE: &str = "main";
const REGULAR_MODE: i32 = 0o100644;
const EXECUTABLE_MODE: i32 = 0o100755;
const INDEX_STAGE: i32 = 0;
const STASH_OID_PREFIX_LEN: usize = 8;
const CARRY_MAX_REBASE_COMMITS: usize = 256;

#[derive(Clone, Copy)]
pub enum IntegrationChangesMode {
    Merge { no_ff: bool },
    Rebase,
}

#[derive(Default)]
struct Blockers {
    tracked: Vec<String>,
    untracked: Vec<String>,
    ignored: Vec<String>,
    carry_available: bool,
}

impl Blockers {
    fn is_empty(&self) -> bool {
        self.tracked.is_empty() && self.untracked.is_empty() && self.ignored.is_empty()
    }

    // git overwrites an ignored file by default
    fn blocks_merge(&self) -> bool {
        !self.tracked.is_empty() || !self.untracked.is_empty()
    }

    fn refusal(self, before: &(Option<Oid>, Option<String>), target: &str) -> Error {
        refused(
            SwitchMutationRefusal::FilesInTheWay {
                tracked: self.tracked,
                untracked: self.untracked,
                ignored: self.ignored,
                carry_available: self.carry_available,
            },
            before,
            target,
        )
    }
}

fn blockers(
    repo: &Repository,
    from: Option<Oid>,
    diff_base: Option<Oid>,
    to: Oid,
) -> Result<Blockers, Error> {
    let tree = |oid| {
        repo.find_commit(oid)
            .and_then(|commit| commit.tree())
            .map_err(|error| git_err(SWITCH, error))
    };
    let from_tree = from.map(tree).transpose()?;
    let diff_base_tree = diff_base.map(tree).transpose()?;
    let to_tree = tree(to)?;
    let diff = repo
        .diff_tree_to_tree(diff_base_tree.as_ref(), Some(&to_tree), None)
        .map_err(|error| git_err(SWITCH, error))?;
    let mut changed = BTreeSet::new();
    for delta in diff.deltas() {
        let path =
            delta.new_file().path().or_else(|| delta.old_file().path()).ok_or_else(|| {
                Error::Validation { reason: copy::MISSING_DELTA_PATH_4.to_owned() }
            })?;
        changed.insert(
            path.to_str()
                .ok_or_else(|| Error::Validation { reason: copy::NON_UTF8_PATH_5.to_owned() })?
                .to_owned(),
        );
    }

    if diff_base != from {
        let ahead = touched_path_set(repo, from, to)?;
        changed.retain(|path| ahead.contains(path.as_bytes()));
    }
    if changed.is_empty() {
        return Ok(Blockers { carry_available: true, ..Blockers::default() });
    }
    let root = repo
        .workdir()
        .ok_or_else(|| Error::Validation { reason: copy::NO_WORKTREE_GIT_ENGINE.to_owned() })?;
    let mut options = StatusOptions::new();
    options
        .include_untracked(true)
        .recurse_untracked_dirs(true)
        .include_ignored(true)
        .recurse_ignored_dirs(true)
        .disable_pathspec_match(true)
        .update_index(false);
    for path in &changed {
        options.pathspec(path).map_err(|error| git_err(SWITCH, error))?;
        for parent in Path::new(path).ancestors().skip(1) {
            if in_the_way_of_a_directory(&root.join(parent))? {
                options.pathspec(parent).map_err(|error| git_err(SWITCH, error))?;
            }
        }
    }
    let (exactly_tracked, statuses) = with_names_as_on_disk(repo, || {
        let index = crate::tree_switch::index_of_present_files(repo)?;
        let tracked: BTreeSet<Vec<u8>> = index.iter().map(|entry| entry.path).collect();
        Ok((tracked, filtered_statuses(repo, SWITCH, &mut options)?))
    })?;
    let mut blockers = Blockers::default();
    let mut mergeable = true;
    for entry in statuses.iter() {
        let path = std::str::from_utf8(entry.path_bytes()).map_err(|error| Error::Validation {
            reason: format!("{NON_UTF8_PATH}: {error}", NON_UTF8_PATH = copy::NON_UTF8_PATH_5),
        })?;
        let mut status = entry.status();
        if status.contains(Status::WT_NEW)
            && (exactly_tracked.contains(entry.path_bytes())
                || from_tree.as_ref().is_some_and(|tree| tree.get_path(Path::new(path)).is_ok()))
        {
            status.remove(Status::WT_NEW);
        }
        if status.is_empty() {
            continue;
        }
        if overlaps(&changed, path) {
            let paths = if status.contains(Status::IGNORED) {
                &mut blockers.ignored
            } else if status.contains(Status::WT_NEW) {
                &mut blockers.untracked
            } else {
                mergeable &= (status & !(Status::INDEX_MODIFIED | Status::WT_MODIFIED)).is_empty();
                &mut blockers.tracked
            };
            paths.push(path.to_owned());
        }
    }
    for file in replaced_by_folded_name(repo, &diff)? {
        let file = String::from_utf8(file).map_err(|error| Error::Validation {
            reason: format!("{NON_UTF8_PATH}: {error}", NON_UTF8_PATH = copy::NON_UTF8_PATH_5),
        })?;
        let ignored =
            repo.status_should_ignore(Path::new(&file)).map_err(|error| git_err(SWITCH, error))?;
        let paths = if ignored { &mut blockers.ignored } else { &mut blockers.untracked };
        if !paths.contains(&file) {
            paths.push(file);
        }
    }
    blockers.carry_available = blockers.untracked.is_empty()
        && blockers.ignored.is_empty()
        && mergeable
        && match &from_tree {
            Some(base) => tracked_carry_available(repo, base, &to_tree, &blockers.tracked)?,
            None => blockers.tracked.is_empty(),
        };
    Ok(blockers)
}

fn overlaps(changed: &BTreeSet<String>, path: &str) -> bool {
    let below = format!("{path}/");
    changed.contains(path)
        || path.match_indices('/').any(|(separator, _)| changed.contains(&path[..separator]))
        || changed.range(below.clone()..).next().is_some_and(|target| target.starts_with(&below))
}

fn in_the_way_of_a_directory(path: &Path) -> Result<bool, Error> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => Ok(!metadata.is_dir()),
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            Ok(false)
        }
        Err(error) => Err(Error::Repo {
            operation: SWITCH,
            path: Some(path.to_owned()),
            detail: error.to_string(),
        }),
    }
}

fn tracked_carry_available(
    repo: &Repository,
    base: &Tree<'_>,
    target: &Tree<'_>,
    paths: &[String],
) -> Result<bool, Error> {
    if paths.is_empty() {
        return Ok(true);
    }
    let root = repo
        .workdir()
        .ok_or_else(|| Error::Validation { reason: copy::NO_WORKTREE_GIT_ENGINE.to_owned() })?;
    let path = root
        .to_str()
        .ok_or_else(|| Error::Validation { reason: copy::NON_UTF8_PATH_5.to_owned() })?;
    let repo = open_repository(path)?;
    let mut index = repo.index().map_err(|error| git_err(SWITCH, error))?;
    let staged: Vec<_> =
        paths.iter().filter_map(|path| index.get_path(Path::new(path), INDEX_STAGE)).collect();
    if staged.len() != paths.len() {
        return Ok(false);
    }
    index.read_tree(base).map_err(|error| git_err(SWITCH, error))?;
    for entry in &staged {
        index.add(entry).map_err(|error| git_err(SWITCH, error))?;
    }
    let staged = index.write_tree().map_err(|error| git_err(SWITCH, error))?;
    for path in paths {
        let path = Path::new(path);
        let ours = match target.get_path(path) {
            Ok(entry) => entry,
            Err(error) if error.code() == ErrorCode::NotFound => return Ok(false),
            Err(error) => return Err(git_err(SWITCH, error)),
        };
        let ancestor = match base.get_path(path) {
            Ok(entry) => entry,
            Err(error) if error.code() == ErrorCode::NotFound => return Ok(false),
            Err(error) => return Err(git_err(SWITCH, error)),
        };
        if !matches!(ancestor.filemode(), REGULAR_MODE | EXECUTABLE_MODE)
            || ancestor.filemode() != ours.filemode()
        {
            return Ok(false);
        }
        match with_clean_filters(&repo, GitEnvironmentPolicy::ScrubInherited, || {
            Ok(index.add_path(path))
        })? {
            Ok(()) => {}
            Err(error) if error.code() == ErrorCode::NotFound => return Ok(false),
            Err(error) => return Err(git_err(SWITCH, error)),
        }
        let theirs = index
            .get_path(path, INDEX_STAGE)
            .ok_or_else(|| Error::Validation { reason: copy::MISSING_DELTA_PATH_4.to_owned() })?;
        if theirs.mode != ancestor.filemode() as u32 {
            return Ok(false);
        }
        for oid in [ancestor.id(), ours.id(), theirs.id] {
            if repo.find_blob(oid).map_err(|error| git_err(SWITCH, error))?.is_binary() {
                return Ok(false);
            }
        }
    }
    let local = index.write_tree().map_err(|error| git_err(SWITCH, error))?;
    for changes in [staged, local] {
        let merged = repo
            .find_tree(changes)
            .and_then(|changes| repo.merge_trees(base, target, &changes, None))
            .map_err(|error| git_err(SWITCH, error))?;
        if merged.has_conflicts() {
            return Ok(false);
        }
    }
    Ok(true)
}

fn return_message(repo: &Repository, branch: &str) -> Result<String, Error> {
    let worktree = if repo.is_worktree() {
        let worktree =
            Worktree::open_from_repository(repo).map_err(|error| git_err(SWITCH, error))?;
        let name = worktree
            .name()
            .map_err(|error| git_err(SWITCH, error))?
            .ok_or_else(|| Error::Validation { reason: copy::MISSING_WORKTREE_NAME.to_owned() })?;
        format!("linked:{name}")
    } else {
        MAIN_WORKTREE.to_owned()
    };
    Ok(format!("{RETURN_PREFIX}{worktree}: {branch}"))
}

fn head_state(repo: &Repository) -> Result<(Option<Oid>, Option<String>), Error> {
    if let Some(own) = crate::own_head::held(repo)? {
        return Ok(own);
    }
    match repo.head() {
        Ok(head) => Ok((
            Some(head.peel_to_commit().map_err(|error| git_err(SWITCH, error))?.id()),
            if head.is_branch() {
                Some(head.shorthand().map_err(|error| git_err(SWITCH, error))?.to_owned())
            } else {
                None
            },
        )),
        Err(error) if matches!(error.code(), ErrorCode::UnbornBranch | ErrorCode::NotFound) => {
            Ok((None, None))
        }
        Err(error) => Err(git_err(SWITCH, error)),
    }
}

pub fn unborn_branch(repo_path: &str) -> Result<Option<String>, Error> {
    let repo = open_repository(repo_path)?;
    if crate::own_head::is_borrowed(&repo) {
        return crate::own_head::own_branch(&repo);
    }
    symbolic_head_branch(&repo).map_err(|error| git_err(SWITCH, error))
}

pub(crate) fn symbolic_head_branch(repo: &Repository) -> Result<Option<String>, git2::Error> {
    let head = repo.find_reference(HEAD)?;
    let target = head.symbolic_target()?;
    Ok(target.and_then(|name| name.strip_prefix(LOCAL_BRANCH_REF_PREFIX)).map(str::to_owned))
}

pub fn resolve_head_state(repo_path: &str) -> Result<(Option<String>, Option<String>), Error> {
    let repo = open_repository(repo_path)?;
    let (oid, branch) = head_state(&repo)?;
    Ok((oid.map(|oid| oid.to_string()), branch))
}

fn require_seen_head(
    before: &(Option<Oid>, Option<String>),
    request: &SwitchWithChangesRequest,
) -> Result<(), Error> {
    let expected =
        request.expected_head_oid.as_deref().map(crate::validation::validated_oid).transpose()?;
    if before.0 != expected || before.1 != request.expected_branch {
        return Err(refused(SwitchMutationRefusal::StaleHead, before, &request.target));
    }
    Ok(())
}

pub fn require_expected_head(
    (head, branch): (Option<String>, Option<String>),
    request: &SwitchWithChangesRequest,
) -> Result<(), Error> {
    let head = head.as_deref().map(crate::validation::validated_oid).transpose()?;
    require_seen_head(&(head, branch), request)
}

pub fn switch_with_changes(
    repo_path: &str,
    request: &SwitchWithChangesRequest,
    environment: GitEnvironmentPolicy,
) -> Result<SwitchWithChangesOutcome, Error> {
    let change = crate::open_change::OpenChange::begin(SWITCH)?;
    let repo = open_repository(repo_path)?;
    crate::checkout::require_clean_operation(&repo)?;
    let before = head_state(&repo)?;
    if crate::agent_worktrees::is_managed_filter_worktree(&repo)? {
        return Err(refused(SwitchMutationRefusal::AgentWorktree, &before, &request.target));
    }
    require_seen_head(&before, request)?;
    let (to, target_branch) = match crate::checkout::resolve_branch(&repo, &request.target)? {
        Some((branch, remote)) => (
            branch.get().peel_to_commit().map_err(|error| git_err(SWITCH, error))?.id(),
            Some(crate::checkout::resolved_branch_name(&branch, &remote)?),
        ),
        None => (
            crate::validation::validated_oid(&crate::revision::resolve_revision(
                repo_path,
                &request.target,
            )?)?,
            None,
        ),
    };
    if let Some(branch) = &target_branch
        && let Some(worktree_path) =
            crate::checkout::other_worktree_for_branch(&repo, repo_path, branch)?
    {
        return Err(refused(
            SwitchMutationRefusal::CheckedOutElsewhere {
                branch_name: branch.clone(),
                worktree_path,
            },
            &before,
            &request.target,
        ));
    }
    let blockers = blockers(&repo, before.0, before.0, to)?;
    if (!blockers.is_empty() && request.choice == SwitchChangesChoice::Unspecified)
        || (request.choice == SwitchChangesChoice::Carry && !blockers.carry_available)
        || !blockers.ignored.is_empty()
    {
        return Err(blockers.refusal(&before, &request.target));
    }
    if !blockers.untracked.is_empty() && !request.include_untracked {
        return Err(refused(
            SwitchMutationRefusal::UntrackedConsentRequired { paths: blockers.untracked },
            &before,
            &request.target,
        ));
    }
    if request.choice != SwitchChangesChoice::Unspecified
        && let Some(path) = crate::merge_cleanup::first_dirty_submodule(repo_path, environment)?
    {
        return Err(refused(
            SwitchMutationRefusal::SubmoduleChanges { path },
            &before,
            &request.target,
        ));
    }
    let stash = save_choice_stash(
        repo_path,
        &repo,
        &before,
        request,
        !blockers.untracked.is_empty(),
        !blockers.is_empty(),
    )?;
    drop(repo);
    let mut outcome =
        perform_switch(repo_path, &request.target, &before, stash.as_ref(), environment).map_err(
            |error| match &stash {
                Some(stash) => stash_failure(stash, error, &before, &request.target),
                None => error,
            },
        )?;
    if request.choice == SwitchChangesChoice::Carry
        && let Some(stash) = &stash
    {
        outcome.switch_return = Some(match restore_stash(repo_path, stash, environment) {
            Ok(restored) => restored,
            Err(error) => SwitchReturnOutcome {
                stash_oid: stash.oid.clone(),
                status: SwitchReturnStatus::Kept,
                detail: Some(error.to_string()),
            },
        });
    }
    if let Some(branch) = &outcome.checkout.branch_name {
        let warning =
            match apply_pending_switch_return(repo_path, branch, stash.as_ref(), environment) {
                Ok(returned) if outcome.switch_return.is_none() => {
                    outcome.switch_return = returned;
                    None
                }
                Ok(Some(returned)) => Some(restore_message(&returned)),
                Ok(None) => None,
                Err(error) => Some(error.to_string()),
            };
        if let Some(detail) = warning {
            let warning = outcome.post_checkout_warning.get_or_insert_with(String::new);
            if !warning.is_empty() {
                warning.push_str("; ");
            }
            warning.push_str(&detail);
        }
    }
    outcome.stash = stash;
    change.complete();
    Ok(outcome)
}

fn save_choice_stash(
    repo_path: &str,
    repo: &Repository,
    before: &(Option<Oid>, Option<String>),
    request: &SwitchWithChangesRequest,
    include_untracked: bool,
    carry_needed: bool,
) -> Result<Option<StashEntry>, Error> {
    if !(matches!(
        request.choice,
        SwitchChangesChoice::StashAndSwitch | SwitchChangesChoice::StashAndReturn
    ) || (request.choice == SwitchChangesChoice::Carry && carry_needed))
    {
        return Ok(None);
    }
    let message = if request.choice == SwitchChangesChoice::StashAndReturn {
        let branch = before
            .1
            .as_ref()
            .ok_or_else(|| refused(SwitchMutationRefusal::DetachedHead, before, &request.target))?;
        return_message(repo, branch)?
    } else {
        STASH_MESSAGE.to_owned()
    };
    match crate::stash::save_stash(
        repo_path,
        &StashSaveRequest {
            message: Some(message),
            include_untracked,
            keep_index: false,
            paths: Vec::new(),
        },
    ) {
        Ok(stash) => Ok(Some(stash)),
        Err(Error::StashMutationRefused {
            reason: StashMutationRefusal::NoLocalChanges, ..
        }) => Ok(None),
        Err(error) => Err(error),
    }
}

fn integration_tree(
    repo: &Repository,
    from: Oid,
    to: Oid,
    rebase: bool,
) -> Result<Option<Oid>, Error> {
    let failed = |error| git_err(SWITCH, error);
    let base = repo.find_commit(from).map_err(failed)?;
    let target = repo.find_commit(to).map_err(failed)?;
    if !rebase {
        let mut merged = repo.merge_commits(&base, &target, None).map_err(failed)?;
        return if merged.has_conflicts() {
            Ok(None)
        } else {
            merged.write_tree_to(repo).map(Some).map_err(failed)
        };
    }
    let mut walk = crate::branch_containment::range_walk(repo, from, &[to], &[], SWITCH)?;
    walk.set_sorting(git2::Sort::TOPOLOGICAL | git2::Sort::REVERSE).map_err(failed)?;
    let mut tree = target.tree().map_err(failed)?;
    for (count, oid) in walk.enumerate() {
        let commit = repo.find_commit(oid.map_err(failed)?).map_err(failed)?;
        if count >= CARRY_MAX_REBASE_COMMITS || commit.parent_count() != 1 {
            return Ok(None);
        }
        let parent = commit.parent(0).map_err(failed)?;
        let mut merged = repo
            .merge_trees(
                &parent.tree().map_err(failed)?,
                &tree,
                &commit.tree().map_err(failed)?,
                None,
            )
            .map_err(failed)?;
        if merged.has_conflicts() {
            return Ok(None);
        }
        tree = repo.find_tree(merged.write_tree_to(repo).map_err(failed)?).map_err(failed)?;
    }
    Ok(Some(tree.id()))
}

fn touched_path_set(
    repo: &Repository,
    from: Option<Oid>,
    to: Oid,
) -> Result<BTreeSet<Vec<u8>>, Error> {
    let tree = |oid| {
        repo.find_commit(oid)
            .and_then(|commit| commit.tree())
            .map_err(|error| git_err(SWITCH, error))
    };
    let from_tree = from.map(tree).transpose()?;
    let to_tree = tree(to)?;
    let diff = repo
        .diff_tree_to_tree(from_tree.as_ref(), Some(&to_tree), None)
        .map_err(|error| git_err(SWITCH, error))?;
    let mut paths = BTreeSet::new();
    for delta in diff.deltas() {
        for file in [delta.old_file(), delta.new_file()] {
            if let Some(path) = file.path() {
                paths.insert(path.as_os_str().as_bytes().to_vec());
            }
        }
    }
    Ok(paths)
}

fn integration_blockers(
    repo: &Repository,
    to: Oid,
    mode: IntegrationChangesMode,
) -> Result<Blockers, Error> {
    let before = head_state(repo)?;
    let rebase = matches!(mode, IntegrationChangesMode::Rebase);
    let requires_clean_index = matches!(mode, IntegrationChangesMode::Merge { no_ff: true })
        || match before.0 {
            Some(from) => {
                !repo.graph_descendant_of(to, from).map_err(|error| git_err(SWITCH, error))?
            }
            None => true,
        };
    let from = before.0;
    // A merge writes only what the incoming side changed since the merge base
    // and HEAD does not hold yet, so nothing else may block it
    let diff_base = match (from, mode) {
        (Some(from), IntegrationChangesMode::Merge { .. }) => match repo.merge_base(from, to) {
            Ok(base) => Some(base),
            Err(error) if error.code() == ErrorCode::NotFound => Some(from),
            Err(error) => return Err(git_err(SWITCH, error)),
        },
        _ => from,
    };
    let mut found = blockers(repo, from, diff_base, to)?;
    let mut options = StatusOptions::new();
    options.update_index(false);
    let statuses = with_names_as_on_disk(repo, || filtered_statuses(repo, SWITCH, &mut options))?;
    let mut listed: BTreeSet<String> = found.tracked.iter().cloned().collect();
    for entry in statuses.iter() {
        let staged = Status::INDEX_NEW
            | Status::INDEX_MODIFIED
            | Status::INDEX_DELETED
            | Status::INDEX_RENAMED
            | Status::INDEX_TYPECHANGE;
        if !entry.status().intersects(Status::WT_NEW | Status::IGNORED)
            && requires_clean_index
            && (rebase || entry.status().intersects(staged))
        {
            let path = std::str::from_utf8(entry.path_bytes())
                .map_err(|error| Error::Validation {
                    reason: format!(
                        "{NON_UTF8_PATH}: {error}",
                        NON_UTF8_PATH = copy::NON_UTF8_PATH_5
                    ),
                })?
                .to_owned();
            if listed.insert(path.clone()) {
                found.tracked.push(path);
            }
        }
    }
    // Marked files (assume-unchanged, skip-worktree) block only where the
    // integration writes
    let mut touched = touched_path_set(repo, diff_base, to)?;
    if diff_base != from {
        let ahead = touched_path_set(repo, from, to)?;
        touched.retain(|path| ahead.contains(path));
    }
    for path in crate::discard::marked_changes(
        repo,
        &repo.index().map_err(|error| git_err(SWITCH, error))?,
    )? {
        if !touched.contains(&path) {
            continue;
        }
        let path = String::from_utf8(path).map_err(|error| Error::Validation {
            reason: format!("{NON_UTF8_PATH}: {error}", NON_UTF8_PATH = copy::NON_UTF8_PATH_5),
        })?;
        if listed.insert(path.clone()) {
            found.tracked.push(path);
        }
    }
    if found.is_empty() {
        return Ok(Blockers { carry_available: true, ..found });
    }
    if let Some(from) = before.0 {
        found.carry_available = found.untracked.is_empty()
            && found.ignored.is_empty()
            && match integration_tree(repo, from, to, rebase)? {
                Some(tree) => tracked_carry_available(
                    repo,
                    &repo
                        .find_commit(from)
                        .and_then(|commit| commit.tree())
                        .map_err(|error| git_err(SWITCH, error))?,
                    &repo.find_tree(tree).map_err(|error| git_err(SWITCH, error))?,
                    &found.tracked,
                )?,
                None => false,
            };
    }

    Ok(found)
}

pub(crate) fn check_integration_changes(
    repo: &Repository,
    to: Oid,
    mode: IntegrationChangesMode,
) -> Result<(), Error> {
    let before = head_state(repo)?;
    if let Some(from) = before.0
        && (to == from
            || repo.graph_descendant_of(from, to).map_err(|error| git_err(SWITCH, error))?)
    {
        return Ok(());
    }
    if let (Some(from), IntegrationChangesMode::Merge { .. }) = (before.0, mode) {
        match repo.merge_base(from, to) {
            Ok(_) => {}
            Err(error) if error.code() == ErrorCode::NotFound => return Ok(()),
            Err(error) => return Err(git_err(SWITCH, error)),
        }
    }
    let found = integration_blockers(repo, to, mode)?;
    if !found.blocks_merge() {
        return Ok(());
    }
    Err(found.refusal(&head_state(repo)?, &to.to_string()))
}

pub(crate) fn check_rebase_changes(repo: &Repository, to: Oid) -> Result<(), Error> {
    let before = head_state(repo)?;
    let base = before
        .0
        .map(|from| repo.merge_base(from, to))
        .transpose()
        .map_err(|error| git_err(SWITCH, error))?;
    let index = repo.index().map_err(|error| git_err(SWITCH, error))?;
    if blockers(repo, base, base, to)?.is_empty()
        && crate::discard::marked_changes(repo, &index)?.is_empty()
    {
        return Ok(());
    }
    let found = integration_blockers(repo, to, IntegrationChangesMode::Rebase)?;
    if !found.blocks_merge() || found.carry_available {
        return Ok(());
    }
    Err(found.refusal(&before, &to.to_string()))
}

pub fn with_integration_changes<T>(
    repo_path: &str,
    request: &SwitchWithChangesRequest,
    mode: IntegrationChangesMode,
    environment: GitEnvironmentPolicy,
    run: impl FnOnce() -> Result<T, Error>,
    completed: impl FnOnce(&T) -> bool,
) -> Result<(T, Option<SwitchReturnOutcome>), Error> {
    if request.choice == SwitchChangesChoice::StashAndReturn {
        return Err(Error::Validation { reason: copy::INTEGRATION_RETURN_UNAVAILABLE.to_owned() });
    }
    let change = crate::open_change::OpenChange::begin(SWITCH)?;
    let repo = open_repository(repo_path)?;
    crate::checkout::require_clean_operation(&repo)?;
    let before = head_state(&repo)?;
    require_seen_head(&before, request)?;
    if crate::agent_worktrees::is_managed_filter_worktree(&repo)? {
        return Err(refused(SwitchMutationRefusal::AgentWorktree, &before, &request.target));
    }
    let to = crate::validation::validated_oid(&request.target)?;
    let found = integration_blockers(&repo, to, mode)?;
    if request.choice == SwitchChangesChoice::Unspecified
        || !found.ignored.is_empty()
        || (request.choice == SwitchChangesChoice::Carry && !found.carry_available)
    {
        return Err(found.refusal(&before, &request.target));
    }
    if !found.untracked.is_empty() && !request.include_untracked {
        return Err(refused(
            SwitchMutationRefusal::UntrackedConsentRequired { paths: found.untracked },
            &before,
            &request.target,
        ));
    }
    if let Some(path) = crate::merge_cleanup::first_dirty_submodule(repo_path, environment)? {
        return Err(refused(
            SwitchMutationRefusal::SubmoduleChanges { path },
            &before,
            &request.target,
        ));
    }
    let stash = save_choice_stash(
        repo_path,
        &repo,
        &before,
        request,
        !found.untracked.is_empty(),
        !found.is_empty(),
    )?;
    let result = run();
    let succeeded = result.as_ref().is_ok_and(completed);
    let mut local_changes = None;
    if let Some(stash) = stash {
        let repo = open_repository(repo_path)?;
        let unchanged = head_state(&repo)? == before;
        let active = crate::sequence_state::repository_operation_in_progress(&repo)?;
        if !active
            && ((!succeeded && unchanged)
                || (succeeded && request.choice == SwitchChangesChoice::Carry))
        {
            local_changes = Some(
                restore_stash(repo_path, &stash, environment)
                    .map_err(|error| stash_failure(&stash, error, &before, &request.target))?,
            );
        } else {
            local_changes = Some(SwitchReturnOutcome {
                stash_oid: stash.oid.clone(),
                status: SwitchReturnStatus::Kept,
                detail: None,
            });
            if let Err(error) = result {
                return Err(stash_failure(&stash, error, &before, &request.target));
            }
        }
    }
    let result = result.map(|outcome| (outcome, local_changes));
    if result.is_ok() {
        change.complete();
    }
    result
}

fn perform_switch(
    repo_path: &str,
    target: &str,
    before: &(Option<Oid>, Option<String>),
    stash: Option<&StashEntry>,
    environment: GitEnvironmentPolicy,
) -> Result<SwitchWithChangesOutcome, Error> {
    let (checkout, post_checkout_warning) = match crate::checkout::checkout_branch(
        repo_path,
        &CheckoutRequest { target: target.to_owned() },
        environment,
    ) {
        Ok(outcome) => (outcome, None),
        Err(error) => {
            let repo = open_repository(repo_path)?;
            let after = head_state(&repo)?;
            if after == *before {
                return Err(match stash {
                    Some(stash) => Error::Git {
                        operation: SWITCH,
                        detail: match restore_stash(repo_path, stash, environment) {
                            Ok(restored) => format!(
                                "{error}; changes were put back; {}",
                                restore_message(&restored)
                            ),
                            Err(restore_error) => {
                                format!("{error}; putting changes back failed: {restore_error}")
                            }
                        },
                    },
                    None => error,
                });
            }
            (
                CheckoutOutcome {
                    head_oid: after.0.map(|oid| oid.to_string()),
                    branch_name: after.1,
                    refusal_reason: None,
                },
                Some(error.to_string()),
            )
        }
    };
    Ok(SwitchWithChangesOutcome {
        checkout,
        stash: None,
        switch_return: None,
        post_checkout_warning,
    })
}

fn refused(
    reason: SwitchMutationRefusal,
    before: &(Option<Oid>, Option<String>),
    target: &str,
) -> Error {
    Error::SwitchMutationRefused {
        operation: SWITCH,
        reason,
        context: Box::new(SwitchMutationContext {
            target: target.to_owned(),
            head_oid: before.0.map(|oid| oid.to_string()),
            head_branch: before.1.clone(),
            pull_rebase: None,
        }),
    }
}

fn stash_failure(
    stash: &StashEntry,
    error: Error,
    before: &(Option<Oid>, Option<String>),
    target: &str,
) -> Error {
    refused(
        SwitchMutationRefusal::StashOperationFailed {
            stash_oid: stash.oid.clone(),
            detail: error.to_string(),
        },
        before,
        target,
    )
}

fn restore_stash(
    repo_path: &str,
    stash: &StashEntry,
    environment: GitEnvironmentPolicy,
) -> Result<SwitchReturnOutcome, Error> {
    let removal = crate::stash::pop_stash_reporting_removal(
        repo_path,
        &StashPopRequest { index: stash.index, oid: stash.oid.clone(), reinstate_index: true },
        environment,
    )?;
    let (status, detail) = match removal {
        Ok(()) => (SwitchReturnStatus::Applied, None),
        Err(error) => (SwitchReturnStatus::AppliedEntryKept, Some(error.to_string())),
    };
    Ok(SwitchReturnOutcome { stash_oid: stash.oid.clone(), status, detail })
}

fn restore_message(outcome: &SwitchReturnOutcome) -> String {
    match (&outcome.status, &outcome.detail) {
        (SwitchReturnStatus::Kept, detail) => {
            let mut message = format!("stash {} was kept", outcome.stash_oid);
            if let Some(detail) = detail {
                message.push_str(&format!(": {detail}"));
            }
            message
        }
        (_, Some(detail)) => format!(
            "stash {} is already applied; entry could not be removed: {detail}",
            outcome.stash_oid
        ),
        (_, None) => format!("stash {} was applied and removed", outcome.stash_oid),
    }
}

fn apply_pending_switch_return(
    repo_path: &str,
    branch: &str,
    outgoing_stash: Option<&StashEntry>,
    environment: GitEnvironmentPolicy,
) -> Result<Option<SwitchReturnOutcome>, Error> {
    let repo = open_repository(repo_path)?;
    let message = format!("On {branch}: {}", return_message(&repo, branch)?);
    let stash = crate::stash::list_stashes(repo_path)?
        .entries
        .into_iter()
        .filter(|entry| entry.message == message)
        .min_by_key(|entry| entry.index);
    let Some(stash) = stash else {
        return Ok(None);
    };
    if outgoing_stash.is_some_and(|outgoing| outgoing.oid == stash.oid) {
        return Ok(None);
    }
    let apply = || {
        let repo = open_repository(repo_path)?;
        let tip = repo
            .head()
            .and_then(|head| head.peel_to_commit())
            .map_err(|error| git_err(SWITCH, error))?
            .id();
        let base = crate::validation::validated_oid(&stash.parent_oid)?;
        if tip != base
            && !repo.graph_descendant_of(tip, base).map_err(|error| git_err(SWITCH, error))?
        {
            return Ok(SwitchReturnOutcome {
                stash_oid: stash.oid.clone(),
                status: SwitchReturnStatus::Kept,
                detail: None,
            });
        }
        restore_stash(repo_path, &stash, environment)
    };
    Ok(Some(match apply() {
        Ok(returned) => returned,
        Err(error) => SwitchReturnOutcome {
            stash_oid: stash.oid.clone(),
            status: SwitchReturnStatus::Kept,
            detail: Some(format!(
                "the changes of stash {} were not restored: {error}",
                stash.oid.chars().take(STASH_OID_PREFIX_LEN).collect::<String>()
            )),
        },
    }))
}
