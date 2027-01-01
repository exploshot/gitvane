use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use engine_git::GitEnvironmentPolicy;
use engine_jujutsu::{
    Checkpoint, JujutsuBookmarkChange, JujutsuChange, JujutsuChanged, JujutsuChangedFile,
    JujutsuComparison, JujutsuPart, JujutsuRepository, JujutsuRewrite, JujutsuSplit, JujutsuStep,
    JujutsuSteps, MAX_FILE_BYTES,
};
use engine_shared::JUJUTSU_DIRECTORY;
use shared_errors::{Error, JujutsuRefusal, UndoRejection};
use shared_types::history_reorder::{
    HistoryReorderPreflight, HistoryReorderRefusal, HistoryReorderRow,
};
use shared_types::split_changes::SplitOutcome;
use shared_types::{
    AmendedAuthor, BranchFastForwardOutcome, BranchRef, CheckoutOutcome, CommitIdentity,
    CommitMarks, CommitNode, CommitOutcome, CommitRequest, DestructiveOperation, DiffFile,
    DiffFileStats, DiffTarget, RebaseExecution, RepositoryStatus, SwitchChangesChoice,
    SwitchWithChangesOutcome, UndoKind, UndoOutcome, UndoRequest, UndoStep, UndoStepStatus,
    UndoStepsListing,
};
use store::jujutsu_index::JujutsuIndex;
use texts::copy;

use crate::app_data::{DataDirectory, app_data_dir};
use crate::foreign_diff::{DiffBudget, diff_file, empty_diff_file, stats_of};
use crate::lease_gate::repository_str;
use crate::mutations::{MutationOperation, MutationResult};
use crate::reads::{ReadOperation, ReadResult};
use crate::repository_scope::RepositoryAdmission;

pub(crate) const LOCAL_BRANCHES: &str = "refs/heads/";
pub(crate) const REMOTE_BRANCHES: &str = "refs/remotes/";
const PARENT_SUFFIX: char = '-';
const BYTES_PER_MEGABYTE: usize = 1024 * 1024;

static INDEX_HOME: OnceLock<DataDirectory> = OnceLock::new();

pub fn keep_indexes_in(data_dir: impl Into<DataDirectory>) {
    INDEX_HOME.get_or_init(|| data_dir.into());
}

fn index_home() -> Result<PathBuf, Error> {
    match INDEX_HOME.get() {
        Some(data_dir) => data_dir.path().map(Path::to_owned),
        None => app_data_dir(),
    }
}

pub fn forget_index(root: &Path) -> Result<(), Error> {
    JujutsuIndex::forget(&index_home()?, root)
}

pub(crate) fn writes(operation: &MutationOperation) -> bool {
    matches!(
        operation.guarded(),
        MutationOperation::CreateCommit { .. }
            | MutationOperation::AmendCommit { .. }
            | MutationOperation::Checkout { .. }
            | MutationOperation::CheckoutCommit { .. }
            | MutationOperation::SwitchWithChanges { .. }
            | MutationOperation::EditCommit { .. }
            | MutationOperation::CreateBranch { .. }
            | MutationOperation::DeleteBranch { .. }
            | MutationOperation::RenameBranch { .. }
            | MutationOperation::FastForwardBranch { .. }
            | MutationOperation::SetBranchUpstream { .. }
            | MutationOperation::Undo { .. }
            | MutationOperation::Redo { .. }
            | MutationOperation::HistoryEdit { .. }
            | MutationOperation::ExecuteRebase { .. }
            | MutationOperation::RunNativeRebase { keep_other_branches: false, .. }
            | MutationOperation::CreateSplitCommits { .. }
    )
}

pub(crate) fn write(
    admission: &RepositoryAdmission,
    operation: &MutationOperation,
    environment: GitEnvironmentPolicy,
    checkpoint: Checkpoint<'_>,
) -> Result<Option<MutationResult>, Error> {
    if !writes(operation) {
        return Ok(None);
    }
    match admission.require_without_jujutsu() {
        Ok(()) => return Ok(None),
        Err(Error::JujutsuRepository) => {}
        Err(error) => return Err(error),
    }
    let root = admission.canonical();
    let seen = colocated(root)?.ok_or(Error::JujutsuRepository)?;
    let (change, rest) = prepared(path_of(root)?, operation.guarded(), checkpoint)?;
    let change = change.ok_or(Error::JujutsuRepository)?;
    if let MutationOperation::SwitchWithChanges { request } = operation.guarded() {
        engine_git::require_expected_head(repository_str(admission)?, request)?;
    }
    let previous = match operation.guarded() {
        MutationOperation::FastForwardBranch { request } => {
            Some(engine_git::resolve_revision(path_of(root)?, &request.branch_name)?)
        }
        _ => None,
    };
    let step = match operation.guarded() {
        MutationOperation::Undo { request } => {
            Some(chosen(&seen.undo_steps(checkpoint)?, root, request, false)?)
        }
        MutationOperation::Redo { request } => {
            Some(chosen(&seen.undo_steps(checkpoint)?, root, request, true)?)
        }
        _ => None,
    };
    if let JujutsuChange::Bookmark(
        JujutsuBookmarkChange::Create { name, .. } | JujutsuBookmarkChange::Rename { to: name, .. },
    ) = &change
    {
        engine_git::validated_branch_name(name)?;
    }
    let identity = match &change {
        JujutsuChange::Commit { author, .. } => Some(author.clone()),
        _ => engine_git::get_commit_identity(repository_str(admission)?, environment)?,
    };
    let changed =
        JujutsuRepository::open_to_write(root, identity.as_ref())?.change(&change, checkpoint)?;
    let execution = execution(&change, &changed)?;
    let parts = changed.parts.iter().map(|part| CommitOutcome {
        commit_oid: part.clone(),
        stdout: None,
        stderr: None,
    });
    let split = SplitOutcome {
        commits: parts.collect(),
        rest,
        stopped: None,
        hook_changed_files: false,
        hook_changed_paths: Vec::new(),
        recovery_entry_id: changed.operation.clone(),
    };
    let left_out =
        (!changed.left_out.is_empty()).then(|| copy::jujutsu_left_out(changed.left_out.join(", ")));
    let unexported = (!changed.unexported.is_empty())
        .then(|| copy::jujutsu_not_in_git(changed.unexported.join(", ")));
    if let Some(line) = &unexported {
        tracing::warn!("{line}");
    }
    let warnings = [left_out, unexported].into_iter().flatten().collect::<Vec<_>>();
    if let Some(step) = step {
        let redone = step.status == UndoStepStatus::Undone;
        let outcome = UndoOutcome {
            step,
            opposite: UndoRequest {
                entry_id: None,
                expected_entry_oid: Some(changed.operation),
                confirm_published: false,
            },
            warnings,
            kept_stash: None,
            discard_id: None,
        };
        return Ok(Some(if redone {
            MutationResult::Redo(outcome)
        } else {
            MutationResult::Undo(outcome)
        }));
    }
    let warning = (!warnings.is_empty()).then(|| format!("{}\n", warnings.join("\n")));
    let renamed = matches!(change, JujutsuChange::Describe { .. })
        .then(|| format!("{}\n", copy::JUJUTSU_DESCRIBES));
    let moved = changed.commit.clone();
    let committed = CommitOutcome { commit_oid: changed.commit, stdout: renamed, stderr: warning };
    let checkout = CheckoutOutcome {
        head_oid: Some(changed.working_copy),
        branch_name: None,
        refusal_reason: None,
    };
    Ok(Some(match operation.guarded() {
        MutationOperation::CreateCommit { .. } => MutationResult::CreateCommit(committed),
        MutationOperation::AmendCommit { .. } => MutationResult::AmendCommit(committed),
        MutationOperation::Checkout { .. } => MutationResult::Checkout(checkout),
        MutationOperation::CheckoutCommit { .. } => MutationResult::CheckoutCommit(checkout),
        MutationOperation::EditCommit { .. } => MutationResult::EditCommit(checkout),
        MutationOperation::CreateBranch { .. } => MutationResult::CreateBranch(()),
        MutationOperation::DeleteBranch { .. } => MutationResult::DeleteBranch(()),
        MutationOperation::RenameBranch { .. } => MutationResult::RenameBranch(()),
        MutationOperation::SetBranchUpstream { .. } => MutationResult::SetBranchUpstream(()),
        MutationOperation::HistoryEdit { .. } => MutationResult::HistoryEdit(execution),
        MutationOperation::ExecuteRebase { .. } => MutationResult::ExecuteRebase(execution),
        MutationOperation::RunNativeRebase { .. } => MutationResult::RunNativeRebase(execution),
        MutationOperation::CreateSplitCommits { .. } => MutationResult::CreateSplitCommits(split),
        MutationOperation::FastForwardBranch { request } => {
            let previous_oid = previous.ok_or(Error::JujutsuRepository)?;
            MutationResult::FastForwardBranch(BranchFastForwardOutcome {
                branch_name: request.branch_name.clone(),
                up_to_date: previous_oid == moved,
                previous_oid,
                target_oid: moved,
                unreadable_worktrees: Vec::new(),
            })
        }
        _ => MutationResult::SwitchWithChanges(SwitchWithChangesOutcome {
            checkout,
            stash: None,
            switch_return: None,
            post_checkout_warning: None,
        }),
    }))
}

fn prepared(
    path: &str,
    operation: &MutationOperation,
    checkpoint: Checkpoint<'_>,
) -> Result<(Option<JujutsuChange>, Vec<u32>), Error> {
    Ok(match operation {
        MutationOperation::CreateSplitCommits { request } => {
            let trees = engine_git::split_trees(path, &request.plan, checkpoint)?;
            let parts = request.plan.commits.iter().zip(trees.planned);
            let split = JujutsuSplit {
                base: trees.base,
                full: trees.full,
                parts: parts
                    .map(|(commit, tree)| JujutsuPart { message: commit.message.clone(), tree })
                    .collect(),
                author: CommitIdentity {
                    name: request.author.name.clone(),
                    email: request.author.email.clone(),
                },
            };
            (Some(JujutsuChange::Rewrite(JujutsuRewrite::Split(split))), trees.rest)
        }
        MutationOperation::RunNativeRebase {
            upstream_oid, newbase_oid, expected_head_oid, ..
        } => {
            let plan = engine_git::build_rebase_plan(path, upstream_oid, expected_head_oid)?;
            let onto = newbase_oid.clone();
            let rebase = JujutsuRewrite::Rebase { plan, onto, bookmark: None };
            (Some(JujutsuChange::Rewrite(rebase)), Vec::new())
        }
        operation => (change_of(operation), Vec::new()),
    })
}

pub(crate) fn execution(
    change: &JujutsuChange,
    changed: &JujutsuChanged,
) -> Result<RebaseExecution, Error> {
    let steps = match change {
        JujutsuChange::Rewrite(JujutsuRewrite::Rebase { plan, .. }) => plan.steps.len(),
        _ => 1,
    };
    let counted = |count: usize| {
        u32::try_from(count).map_err(|error| Error::Validation { reason: error.to_string() })
    };
    Ok(RebaseExecution {
        sequencer_head_oid: changed.commit.clone(),
        applied_step_count: counted(steps)?,
        conflicted_commit_count: counted(changed.conflicted)?,
        pause: None,
    })
}

fn change_of(operation: &MutationOperation) -> Option<JujutsuChange> {
    let new =
        |revision: &String| Some(JujutsuChange::New { revision: revision.clone(), bookmark: None });
    match operation {
        MutationOperation::CreateCommit { request } => {
            own_dates(request).then(|| JujutsuChange::Commit {
                message: request.message.clone(),
                author: CommitIdentity {
                    name: request.author.name.clone(),
                    email: request.author.email.clone(),
                },
            })
        }
        MutationOperation::AmendCommit { request, author: AmendedAuthor::Kept } => {
            own_dates(request).then(|| JujutsuChange::Describe { message: request.message.clone() })
        }
        MutationOperation::Checkout { request } => new(&request.target),
        MutationOperation::CheckoutCommit { commit_oid } => new(commit_oid),
        MutationOperation::SwitchWithChanges { request } => {
            (request.choice == SwitchChangesChoice::Unspecified).then_some(())?;
            new(&request.target)
        }
        MutationOperation::EditCommit { revision } => {
            Some(JujutsuChange::Edit { revision: revision.clone() })
        }
        MutationOperation::CreateBranch { request } => bookmark(JujutsuBookmarkChange::Create {
            name: request.branch_name.clone(),
            revision: request.start_point.clone(),
        }),
        MutationOperation::DeleteBranch { request } => bookmark(JujutsuBookmarkChange::Delete {
            name: request.branch_name.clone(),
            expected: request.expected_tip_oid.clone(),
        }),
        MutationOperation::RenameBranch { request } => bookmark(JujutsuBookmarkChange::Rename {
            from: request.current_name.clone(),
            to: request.new_name.clone(),
        }),
        MutationOperation::FastForwardBranch { request } => bookmark(JujutsuBookmarkChange::Move {
            name: request.branch_name.clone(),
            revision: request.target.clone()?,
            expected: request.expected_tip_oid.clone(),
        }),
        MutationOperation::HistoryEdit { edit } => {
            Some(JujutsuChange::Rewrite(JujutsuRewrite::Edit(edit.clone())))
        }
        MutationOperation::ExecuteRebase { plan } => {
            let rebase = JujutsuRewrite::Rebase { plan: plan.clone(), onto: None, bookmark: None };
            Some(JujutsuChange::Rewrite(rebase))
        }
        MutationOperation::SetBranchUpstream { request } => {
            let name = request.branch_name.trim_start_matches(LOCAL_BRANCHES);
            let upstream = request.upstream_ref.trim_start_matches(REMOTE_BRANCHES);
            bookmark(JujutsuBookmarkChange::Track {
                name: name.to_owned(),
                remote: upstream.strip_suffix(&format!("/{name}"))?.to_owned(),
            })
        }
        MutationOperation::Undo { request } => {
            Some(JujutsuChange::Undo { seen: request.expected_entry_oid.clone()? })
        }
        MutationOperation::Redo { request } => {
            Some(JujutsuChange::Redo { seen: request.expected_entry_oid.clone()? })
        }
        _ => None,
    }
}

fn chosen(
    steps: &JujutsuSteps,
    root: &Path,
    request: &UndoRequest,
    redo: bool,
) -> Result<UndoStep, Error> {
    let rejected = |reason| Error::Undo { reason };
    let path = path_of(root)?;
    let step = if redo { steps.redo.as_ref() } else { steps.undo.first() };
    let step = step.ok_or_else(|| rejected(listed(steps, path).nothing_left(redo)))?;
    let other = request.entry_id.as_ref().is_some_and(|id| *id != step.operation);
    if other || request.expected_entry_oid.as_ref() != Some(&steps.latest) {
        return Err(rejected(UndoRejection::EntryChanged));
    }
    Ok(undo_step(steps, step, path, redo))
}

fn undo_step(steps: &JujutsuSteps, step: &JujutsuStep, path: &str, redo: bool) -> UndoStep {
    UndoStep {
        ref_effect: None,
        moves_files: step.moves_files,
        entry_id: step.operation.clone(),
        expected_entry_oid: steps.latest.clone(),
        kind: if step.saves_folder { UndoKind::SavedFolder } else { UndoKind::Operation },
        label: if step.saves_folder { String::new() } else { step.label.clone() },
        worktree_path: path.to_owned(),
        created_at_ms: step.changed_at_ms,
        changed_at_ms: step.changed_at_ms,
        status: if redo { UndoStepStatus::Undone } else { UndoStepStatus::Applied },
    }
}

fn listed(steps: &JujutsuSteps, path: &str) -> UndoStepsListing {
    let mut entries: Vec<UndoStep> = Vec::new();
    for step in &steps.undo {
        let mut entry = undo_step(steps, step, path, false);
        if let Some(newer) = entries.last() {
            entry.created_at_ms = entry.created_at_ms.min(newer.created_at_ms - 1);
        }
        entries.push(entry);
    }
    entries.extend(steps.redo.iter().map(|step| undo_step(steps, step, path, true)));
    UndoStepsListing { entries, unreadable_entries: Vec::new(), stop: steps.stop }
}

fn bookmark(change: JujutsuBookmarkChange) -> Option<JujutsuChange> {
    Some(JujutsuChange::Bookmark(change))
}

fn own_dates(request: &CommitRequest) -> bool {
    request.author_date.is_none() && request.committer_date.is_none()
}

enum Answer {
    Own(ReadResult),
    Git(ReadOperation),
}

struct JujutsuReads<'a> {
    path: &'a str,
    repository: JujutsuRepository,
    checkpoint: Checkpoint<'a>,
}

pub fn colocated(root: &Path) -> Result<Option<JujutsuRepository>, Error> {
    if !root.join(JUJUTSU_DIRECTORY).exists()
        || !engine_shared::jujutsu_manages(root, root, engine_git::tracked_jujutsu_paths)?
    {
        return Ok(None);
    }
    let metadata = engine_git::repository_metadata(path_of(root)?)?;
    let index = JujutsuIndex::lease(&index_home()?, root)?;
    let repository = JujutsuRepository::open(root, index.path())?;
    Ok(repository.keeps_commits_in(metadata.common())?.then_some(repository))
}

pub(crate) fn path_of(root: &Path) -> Result<&str, Error> {
    root.to_str().ok_or_else(|| Error::RepositoryPathUnavailable { path: root.to_path_buf() })
}

pub(crate) fn with_jujutsu_branches(
    repository: &JujutsuRepository,
    branches: &mut [BranchRef],
    checkpoint: Checkpoint<'_>,
) -> Result<(), Error> {
    let current = repository.current_bookmark()?.map(|name| format!("{LOCAL_BRANCHES}{name}"));
    let known = repository.references(checkpoint)?;
    for branch in branches {
        branch.is_head = current.as_ref() == Some(&branch.full_name);
        let Some(found) = known.iter().find(|found| found.branch.full_name == branch.full_name)
        else {
            continue;
        };
        branch.conflicted = found.branch.conflicted;
        if found.branch.upstream.is_some() {
            branch.upstream.clone_from(&found.branch.upstream);
            (branch.ahead, branch.behind) = (found.branch.ahead, found.branch.behind);
        }
    }
    Ok(())
}

pub fn unnamed_heads(root: &Path) -> Result<Vec<String>, Error> {
    Ok(match colocated(root)? {
        Some(repository) => repository.heads_without_reference()?,
        None => Vec::new(),
    })
}

pub(crate) fn status(
    root: &Path,
    checkpoint: Checkpoint<'_>,
    git: impl FnOnce() -> Result<RepositoryStatus, Error>,
) -> Result<RepositoryStatus, Error> {
    match colocated(root)? {
        Some(repository) => {
            let mut status = repository.status(checkpoint)?.status;
            status.merge_state = engine_git::paused_merge(path_of(root)?)?;
            Ok(status)
        }
        None => git(),
    }
}

pub(crate) fn read(
    root: &Path,
    operation: ReadOperation,
    checkpoint: Checkpoint<'_>,
    git: impl FnOnce(ReadOperation) -> Result<ReadResult, Error>,
) -> Result<ReadResult, Error> {
    if !differs_from_git(&operation) {
        return git(operation);
    }
    let Some(repository) = colocated(root)? else {
        return git(operation);
    };
    let reads = JujutsuReads { path: path_of(root)?, repository, checkpoint };
    match reads.answer(operation)? {
        Answer::Own(result) => Ok(result),
        Answer::Git(operation) => reads.completed(operation, git),
    }
}

fn differs_from_git(operation: &ReadOperation) -> bool {
    target_of(operation).is_some()
        || matches!(
            operation,
            ReadOperation::ResolveRevision { .. }
                | ReadOperation::RevealCommit { .. }
                | ReadOperation::FileAtRevision { .. }
                | ReadOperation::FileHistory { .. }
                | ReadOperation::FileBlame { .. }
                | ReadOperation::LogPage { .. }
                | ReadOperation::GraphPage { .. }
                | ReadOperation::CommitRange { .. }
                | ReadOperation::FirstWindowPreview { .. }
                | ReadOperation::Branches {}
                | ReadOperation::BranchRefs {}
                | ReadOperation::ListUndoSteps {}
                | ReadOperation::HistoryReorderPreflight { .. }
                | ReadOperation::DestructivePreview {
                    operation: DestructiveOperation::DropCommit { .. }
                }
        )
}

fn target_of(operation: &ReadOperation) -> Option<&DiffTarget> {
    match operation {
        ReadOperation::Diff { target }
        | ReadOperation::DiffFiles { target, .. }
        | ReadOperation::DiffStats { target, .. }
        | ReadOperation::DiffFile { target, .. }
        | ReadOperation::DiffPath { target, .. } => Some(target),
        _ => None,
    }
}

fn in_folder(target: &DiffTarget) -> bool {
    matches!(target, DiffTarget::WorkdirToIndex | DiffTarget::TreeToWorkdir { .. })
}

impl JujutsuReads<'_> {
    fn answer(&self, operation: ReadOperation) -> Result<Answer, Error> {
        if let Some(target) = target_of(&operation) {
            return if self.compares_itself(target)? {
                self.compared(operation)
            } else {
                Ok(Answer::Git(operation))
            };
        }
        Ok(match operation {
            ReadOperation::ListUndoSteps {} => {
                let steps = self.repository.undo_steps(self.checkpoint)?;
                Answer::Own(ReadResult::ListUndoSteps(listed(&steps, self.path)))
            }
            ReadOperation::ResolveRevision { revision } => match self.commit_id(&revision)? {
                Some(id) => Answer::Own(ReadResult::ResolveRevision(id)),
                None => Answer::Git(ReadOperation::ResolveRevision { revision }),
            },
            ReadOperation::RevealCommit { snapshot, revision } => {
                let revision = self.for_git(revision)?;
                Answer::Git(ReadOperation::RevealCommit { snapshot, revision })
            }
            ReadOperation::FileHistory { path, revision } => {
                let revision = revision.map(|revision| self.for_git(revision)).transpose()?;
                Answer::Git(ReadOperation::FileHistory { path, revision })
            }
            ReadOperation::FileBlame { path, revision } => {
                let revision = revision.map(|revision| self.for_git(revision)).transpose()?;
                Answer::Git(ReadOperation::FileBlame { path, revision })
            }
            ReadOperation::FileAtRevision { path, revision } => {
                let revision = self.for_git(revision)?;
                if !self.conflicted(&revision)? {
                    return Ok(Answer::Git(ReadOperation::FileAtRevision { path, revision }));
                }
                let content = self.repository.file_at(&revision, &path)?;
                let content = content.ok_or(Error::RevisionNotFound { revision })?;
                Answer::Own(ReadResult::FileAtRevision(content))
            }
            ReadOperation::LogPage {
                request,
                mut positive_refs,
                filter,
                graph,
                oneline,
                cursor_budget_bytes,
            } => {
                let starts_here = positive_refs.is_empty()
                    && request.cursor.is_none()
                    && request.seed_filter.is_none();
                if starts_here {
                    positive_refs.extend(self.commit_id(engine_jujutsu::WORKING_COPY_REVISION)?);
                }
                Answer::Git(ReadOperation::LogPage {
                    request,
                    positive_refs,
                    filter,
                    graph,
                    oneline,
                    cursor_budget_bytes,
                })
            }
            ReadOperation::HistoryReorderPreflight { .. } => {
                Answer::Own(ReadResult::HistoryReorderPreflight(self.movable()?))
            }
            operation => Answer::Git(operation),
        })
    }

    fn completed(
        &self,
        operation: ReadOperation,
        git: impl FnOnce(ReadOperation) -> Result<ReadResult, Error>,
    ) -> Result<ReadResult, Error> {
        let asked = match &operation {
            ReadOperation::DiffPath { target, path, .. } if in_folder(target) => {
                Some((target.clone(), path.clone()))
            }
            _ => None,
        };
        let mut result = git(operation)?;
        match &mut result {
            ReadResult::DiffPath(files) if files.is_empty() => {
                if let Some((target, path)) = asked {
                    files.extend(self.files(&target, |file| file == path)?);
                }
            }
            ReadResult::Branches(branches) => {
                with_jujutsu_branches(&self.repository, branches, self.checkpoint)?;
            }
            ReadResult::DestructivePreview(preview) => preview.blockers.clear(),
            ReadResult::CommitRange(range) => range.marks = self.marks(&range.nodes)?,
            ReadResult::RevealCommit(reveal) => {
                if let Some(range) = &mut reveal.range {
                    range.marks = self.marks(&range.nodes)?;
                }
            }
            ReadResult::FirstWindowPreview(page)
            | ReadResult::GraphPage(page)
            | ReadResult::LogPage { page, .. } => {
                page.marks = self.marks(&page.nodes)?;
            }
            _ => {}
        }
        Ok(result)
    }

    fn movable(&self) -> Result<HistoryReorderPreflight, Error> {
        let line = self.repository.movable_commits()?;
        let (Some(head), Some(base), true) = (line.first(), line.last(), line.len() > 2) else {
            let reason = HistoryReorderRefusal::NoRange;
            return Ok(HistoryReorderPreflight::Refused { reason });
        };
        let plan = engine_git::build_rebase_plan(self.path, base, head)?;
        let rows = plan
            .steps
            .iter()
            .map(|step| HistoryReorderRow { commit_oid: step.commit_oid.clone(), refusal: None });
        Ok(HistoryReorderPreflight::Reorderable { rows: rows.collect(), plan })
    }

    fn marks(&self, nodes: &[CommitNode]) -> Result<CommitMarks, Error> {
        self.repository.marks(nodes.iter().map(|node| node.sha.clone()), self.checkpoint)
    }

    fn commit_id(&self, revision: &str) -> Result<Option<String>, Error> {
        let name = revision.trim_end_matches(PARENT_SUFFIX);
        let here = name == engine_jujutsu::WORKING_COPY_REVISION;
        if !here && let Some(id) = self.commit_git_names(revision)? {
            return Ok(Some(id));
        }
        let parents = &revision[name.len()..];
        let base = match parents.strip_prefix(PARENT_SUFFIX) {
            Some(further) if here => self.repository.moved_git_head()?.map(|head| (head, further)),
            Some(_) => self.commit_git_names(name)?.map(|id| (id, parents)),
            None => None,
        };
        let revision = match base {
            Some((id, "")) => return Ok(Some(id)),
            Some((id, parents)) => format!("{id}{parents}"),
            None => revision.to_owned(),
        };
        match self.repository.revision(&revision) {
            Ok(found) => Ok(Some(found.commit.sha)),
            Err(Error::RevisionNotFound { .. }) => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn commit_git_names(&self, name: &str) -> Result<Option<String>, Error> {
        match engine_git::resolve_revision(self.path, name) {
            Ok(id) => Ok(Some(id)),
            Err(
                Error::RevisionNotFound { .. }
                | Error::RevisionNotCommit { .. }
                | Error::RevisionInvalid { .. }
                | Error::RevisionAmbiguous { .. },
            ) => Ok(None),
            Err(error) => Err(error),
        }
    }

    fn for_git(&self, revision: String) -> Result<String, Error> {
        Ok(match self.commit_id(&revision)? {
            Some(id) => id,
            None => revision,
        })
    }

    fn conflicted(&self, revision: &str) -> Result<bool, Error> {
        match self.repository.revision(revision) {
            Ok(found) => Ok(found.conflicted),
            Err(Error::RevisionNotFound { .. }) => Ok(false),
            Err(error) => Err(error),
        }
    }

    fn compares_itself(&self, target: &DiffTarget) -> Result<bool, Error> {
        match target {
            DiffTarget::EmptyTreeToTree { new_sha } => self.conflicted(new_sha),
            DiffTarget::TreeToTree { old_sha, new_sha } => {
                Ok(self.conflicted(old_sha)? || self.conflicted(new_sha)?)
            }
            DiffTarget::TreeToIndex { .. } => Ok(false),
            DiffTarget::WorkdirToIndex
            | DiffTarget::TreeToWorkdir { .. }
            | DiffTarget::IndexToHead => Ok(true),
        }
    }

    fn compared(&self, operation: ReadOperation) -> Result<Answer, Error> {
        Ok(Answer::Own(match operation {
            ReadOperation::Diff { target } => ReadResult::Diff(self.files(&target, |_| true)?),
            ReadOperation::DiffFiles { target, .. } => ReadResult::DiffFiles(self.changed(
                &target,
                |_| true,
                |_, file| Ok(file.summary),
            )?),
            ReadOperation::DiffStats { target, paths, .. } => {
                ReadResult::DiffStats(self.stats(&target, &paths)?)
            }
            ReadOperation::DiffFile { target, path } => {
                match self.files(&target, |file| file == path)?.pop() {
                    Some(file) => ReadResult::DiffFile(file),
                    None => return Ok(Answer::Git(ReadOperation::DiffFile { target, path })),
                }
            }
            ReadOperation::DiffPath { target, path, ignore_whitespace } => {
                if in_folder(&target) && self.repository.is_one_plain_change()? {
                    return Ok(Answer::Git(ReadOperation::DiffPath {
                        target,
                        path,
                        ignore_whitespace,
                    }));
                }
                ReadResult::DiffPath(self.files(&target, |file| file == path)?)
            }
            operation => return Ok(Answer::Git(operation)),
        }))
    }

    fn files(
        &self,
        target: &DiffTarget,
        wanted: impl Fn(&str) -> bool,
    ) -> Result<Vec<DiffFile>, Error> {
        let budget = DiffBudget::new(self.checkpoint);
        self.changed(target, wanted, |comparison, file| {
            let contents = match comparison.contents(&file.summary) {
                Ok(contents) => contents,
                Err(Error::Jujutsu { refusal: JujutsuRefusal::TooLarge, .. }) => {
                    let mut unread = empty_diff_file(file.summary);
                    unread.context_unavailable_reason =
                        Some(copy::jujutsu_not_shown(MAX_FILE_BYTES / BYTES_PER_MEGABYTE));
                    return Ok(unread);
                }
                Err(error) => return Err(error),
            };
            let sides = [contents.before.as_deref(), contents.after.as_deref()];
            diff_file(file.summary, sides, &budget)
        })
    }

    fn stats(&self, target: &DiffTarget, paths: &[String]) -> Result<Vec<DiffFileStats>, Error> {
        let wanted = |file: &str| paths.is_empty() || paths.iter().any(|path| path == file);
        self.changed(target, wanted, |comparison, file| {
            let contents = match comparison.contents(&file.summary) {
                Ok(contents) => contents,
                Err(error @ Error::Jujutsu { .. }) => {
                    let reason = error.to_string();
                    return Ok(DiffFileStats::Unavailable { path: file.path, reason });
                }
                Err(error) => return Err(error),
            };
            let sides = [contents.before.as_deref(), contents.after.as_deref()];
            stats_of(file.path, file.summary, sides, self.checkpoint)
        })
    }

    fn changed<T>(
        &self,
        target: &DiffTarget,
        wanted: impl Fn(&str) -> bool,
        built: impl Fn(&JujutsuComparison, JujutsuChangedFile) -> Result<T, Error>,
    ) -> Result<Vec<T>, Error> {
        if *target == DiffTarget::IndexToHead {
            return Ok(Vec::new());
        }
        let comparison = self.repository.compare(target, self.checkpoint)?;
        let files = comparison.files(self.checkpoint)?;
        files
            .into_iter()
            .filter(|file| wanted(&file.path))
            .map(|file| built(&comparison, file))
            .collect()
    }
}
