use std::path::{Path, PathBuf};
use std::sync::Arc;

use git_engine::{
    BoundedCommitWalk, GitEnvironmentPolicy, STACK_MERGE_DETECTION_MAX_COMMITS, StackMergeDetector,
};
use providers::git_config_credentials::GitConfigCredentialSource;
use shared_errors::{CompanionRejection, DiscardRejection, Error, Result};
use shared_types::companion::{
    CompanionReply, CompanionRewrite, CompanionRewriteCommit, CompanionRewritePreview,
};
use shared_types::{
    BranchDeleteRequest, BranchRef, JobId, PushRefspecRequest, RefKind, RemoteCommitLoss, Stack,
    StackOperationState, StackPreview, StashDropRequest, StatusEntry, WorkingTreeStatus, Worktree,
};
use team_docs::encode_hex;
use workspace_runtime::blocking::run_blocking;
use workspace_runtime::commit_diff::stash_diff_targets;
use workspace_runtime::dashboard_session::DashboardSession;
use workspace_runtime::jobs::MutationInterruption;
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, execute_read};
use workspace_runtime::transport::TransportOperation;

use super::repository::RepositoryReader;
use super::work::{
    PHONE_COMMAND_LIMIT, PushCheck, RepositoryJob, Seen, changed_files, file_key, head_of, list_id,
    listed_entry, operation_in_progress, push_target, shown_target,
};
use super::{COMPANION_OPERATION, digest, is_unstaged, rejected, shown_path, text};
use crate::stack_commands::{
    NODE_BOUNDARY_CANCELLATION, STACK_SERVICES, StackExecutionScope, apply_stack_restack_impl,
    preview_stack_subtree_restack_impl,
};
use crate::stack_panel::{abort_restack, read_stack_listing};

const MAX_SHOWN_FILES: usize = 100;
const MAX_SHOWN_COMMITS: usize = 20;
const BRANCH_PREFIX: &str = "refs/heads/";
const TAG_PREFIX: &str = "refs/tags/";
const RESTACK_JOB_KEY: &str = "companion-restack";
const RUN_PAGE: u32 = 100;

enum Effect {
    Mutation(Box<MutationOperation>),
    Restack(Box<Stack>),
    LeasePush(Box<(PushCheck, PushRefspecRequest)>),
}

struct Planned {
    preview: CompanionRewritePreview,
    effect: Effect,
}

#[derive(Default)]
struct Shown {
    name: String,
    target: Option<String>,
    merged: Option<bool>,
    default_branch: bool,
    count: u64,
    more: bool,
    files: Vec<String>,
    commits: Vec<CompanionRewriteCommit>,
}

impl Shown {
    fn files(name: String, paths: Vec<String>) -> Self {
        let count = paths.len() as u64;
        let files = paths.iter().take(MAX_SHOWN_FILES).map(|path| shown_path(path)).collect();
        Self { name, count, files, ..Self::default() }
    }

    fn planned(
        self,
        path: &str,
        rewrite: &CompanionRewrite,
        exact: &[String],
        effect: Effect,
    ) -> Result<Planned> {
        let (head, branch) = head_of(path)?;
        let mut preview = CompanionRewritePreview {
            stamp: String::new(),
            head,
            branch: branch.as_deref().map(text),
            name: self.name,
            target: self.target,
            merged: self.merged,
            default_branch: self.default_branch,
            count: self.count,
            more: self.more,
            files: self.files,
            commits: self.commits,
        };
        let stated = format!("{rewrite:?}\0{preview:?}\0{exact:?}");
        preview.stamp = encode_hex(&digest(stated.as_bytes()));
        Ok(Planned { preview, effect })
    }
}

fn gone() -> Error {
    rejected(CompanionRejection::StateChanged)
}

fn nothing() -> Error {
    rejected(CompanionRejection::NothingToDo)
}

fn mutation(operation: MutationOperation) -> Effect {
    Effect::Mutation(Box::new(operation))
}

fn branch_refs(path: &str) -> Result<Vec<BranchRef>> {
    let mut held = git_engine::list_branch_refs(path)?;
    held.retain(|branch| matches!(branch.kind, RefKind::LocalBranch | RefKind::RemoteBranch));
    Ok(held)
}

fn require_no_tracked_changes(path: &str) -> Result<()> {
    if git_engine::has_tracked_changes(path)? {
        return Err(rejected(CompanionRejection::LocalChangesInTheWay));
    }
    Ok(())
}

fn commits_between(
    path: &str,
    tip: &str,
    excluded: &[String],
) -> Result<(u64, bool, Vec<CompanionRewriteCommit>)> {
    let detector = StackMergeDetector::open(path, STACK_MERGE_DETECTION_MAX_COMMITS)?;
    Ok(match detector.bounded_commits_between(tip, excluded)? {
        BoundedCommitWalk::Complete { commits } => {
            let shown = commits
                .iter()
                .rev()
                .take(MAX_SHOWN_COMMITS)
                .map(|commit| CompanionRewriteCommit {
                    subject: text(&commit.subject),
                    author: None,
                })
                .collect();
            (commits.len() as u64, false, shown)
        }
        BoundedCommitWalk::BoundExceeded { max_commits } => (max_commits as u64, true, Vec::new()),
    })
}

fn delete_branch(path: &str, rewrite: &CompanionRewrite, reference: &str) -> Result<Planned> {
    let branches = branch_refs(path)?;
    let branch = branches
        .iter()
        .find(|held| matches!(held.kind, RefKind::LocalBranch) && held.full_name == reference)
        .ok_or_else(gone)?;
    let worktrees = git_engine::list_worktrees(path)?;
    if branch.is_head
        || worktrees.iter().any(|held| held.branch_name.as_ref() == Some(&branch.name))
    {
        return Err(rejected(CompanionRejection::BranchElsewhere));
    }
    let mut excluded: Vec<String> = branches
        .iter()
        .filter(|held| held.full_name != reference)
        .map(|held| held.target_sha.clone())
        .collect();
    excluded.extend(worktrees.into_iter().filter_map(|held| held.head_oid));
    for tag in git_engine::list_tags(path, GitEnvironmentPolicy::ScrubInherited)? {
        excluded.extend(git_engine::reference_commit(path, &format!("{TAG_PREFIX}{tag}"))?);
    }
    let name = branch.name.clone();
    let merged =
        git_engine::unmerged_branches(path, std::slice::from_ref(&name), &|| Ok(()))?.is_empty();
    let tip = branch.target_sha.clone();
    let (count, more, commits) = commits_between(path, &tip, &excluded)?;
    let shown =
        Shown { name: text(&name), merged: Some(merged), count, more, commits, ..Shown::default() };
    let request = BranchDeleteRequest {
        branch_name: name,
        force: !merged,
        expected_tip_oid: Some(tip.clone()),
    };
    let exact = [reference.to_owned(), tip];
    shown.planned(path, rewrite, &exact, mutation(MutationOperation::DeleteBranch { request }))
}

fn delete_tag(path: &str, rewrite: &CompanionRewrite, name: &str) -> Result<Planned> {
    let tags = git_engine::list_tags(path, GitEnvironmentPolicy::ScrubInherited)?;
    let tag = tags.into_iter().find(|held| held == name).ok_or_else(gone)?;
    let commit = git_engine::reference_commit(path, &format!("{TAG_PREFIX}{tag}"))?;
    let shown = Shown { name: text(&tag), target: commit.clone(), ..Shown::default() };
    let exact: Vec<String> = [Some(tag.clone()), commit].into_iter().flatten().collect();
    shown.planned(path, rewrite, &exact, mutation(MutationOperation::DeleteTag { name: tag }))
}

fn delete_stash(path: &str, rewrite: &CompanionRewrite, stash: &str) -> Result<Planned> {
    let held = git_engine::list_stashes(path)?
        .entries
        .into_iter()
        .find(|entry| entry.oid == stash)
        .ok_or_else(gone)?;
    let mut files = Vec::new();
    for target in
        stash_diff_targets(&held.parent_oid, &held.oid, held.untracked_parent_oid.as_deref())
    {
        let listed = git_engine::list_diff_files(path, &target)?;
        files.extend(listed.into_iter().filter_map(|file| file.new_path.or(file.old_path)));
    }
    let shown = Shown {
        target: held.branch_name.as_deref().map(text),
        ..Shown::files(text(&held.message), files)
    };
    let request = StashDropRequest { index: held.index, oid: held.oid.clone() };
    let operation = MutationOperation::DropStash { request };
    shown.planned(path, rewrite, &[held.oid], mutation(operation))
}

pub(super) fn worktree_key(worktree: &Worktree) -> String {
    encode_hex(&digest(worktree.path.as_bytes()))
}

fn delete_worktree(path: &str, rewrite: &CompanionRewrite, key: &str) -> Result<Planned> {
    let held = git_engine::list_worktrees(path)?
        .into_iter()
        .find(|held| worktree_key(held) == key)
        .ok_or_else(gone)?;
    let linked = Path::new(&held.path).join(".git").is_file();
    if !linked
        || held.is_current
        || held.locked
        || held.prunable
        || held.unavailable_reason.is_some()
    {
        return Err(rejected(CompanionRejection::WorktreeProtected));
    }
    let status = git_engine::get_repository_status(&held.path)?;
    let state = list_id(&held.path, &status)?;
    let files: Vec<String> = status.entries.into_iter().map(|entry| entry.path).collect();
    let force = u8::from(!files.is_empty());
    let directory = Path::new(&held.path)
        .file_name()
        .map_or_else(String::new, |name| text(&name.to_string_lossy()));
    let shown =
        Shown { target: held.branch_name.as_deref().map(text), ..Shown::files(directory, files) };
    let exact: Vec<String> =
        [Some(held.path.clone()), held.head_oid, held.branch_name, Some(state)]
            .into_iter()
            .flatten()
            .collect();
    let operation = MutationOperation::RemoveWorktree { worktree_path: held.path, force };
    shown.planned(path, rewrite, &exact, mutation(operation))
}

fn is_discardable(entry: &StatusEntry) -> bool {
    is_unstaged(entry) && !matches!(entry.worktree_status, WorkingTreeStatus::Untracked)
}

fn discard(path: &str, rewrite: &CompanionRewrite, file: Option<&str>) -> Result<Planned> {
    let status = git_engine::get_repository_status(path)?;
    let chosen: Vec<&StatusEntry> = match file {
        Some(key) => vec![listed_entry(path, &status, key)?],
        None => {
            if status.entries.iter().any(StatusEntry::is_conflicted) {
                return Err(rejected(CompanionRejection::ConflictedFile));
            }
            status.entries.iter().filter(|entry| is_discardable(entry)).collect()
        }
    };
    if chosen.is_empty() || !chosen.iter().all(|entry| is_discardable(entry)) {
        return Err(nothing());
    }
    let exact = chosen.iter().map(|entry| file_key(path, entry)).collect::<Result<Vec<_>>>()?;
    let files: Vec<String> = chosen.iter().map(|entry| entry.path.clone()).collect();
    let (name, paths) = match file {
        Some(_) => (files.iter().map(|path| shown_path(path)).collect(), files.clone()),
        None => (String::new(), vec![String::new()]),
    };
    let operation = MutationOperation::RestorePaths {
        paths,
        confirm_without_backup: false,
        confirmed_unsaved_paths: Vec::new(),
    };
    Shown::files(name, files).planned(path, rewrite, &exact, mutation(operation))
}

fn rebase(path: &str, rewrite: &CompanionRewrite, onto: &str) -> Result<Planned> {
    let (Some(head), Some(branch)) = head_of(path)? else {
        return Err(rejected(CompanionRejection::DetachedHead));
    };
    let target = branch_refs(path)?
        .into_iter()
        .find(|held| held.full_name == onto && !held.is_head)
        .ok_or_else(gone)?;
    require_no_tracked_changes(path)?;
    let tip = target.target_sha;
    let (missing, more, _) = commits_between(path, &tip, std::slice::from_ref(&head))?;
    if missing == 0 && !more {
        return Err(nothing());
    }
    let (count, more, commits) = commits_between(path, &head, std::slice::from_ref(&tip))?;
    let shown = Shown {
        name: text(&target.name),
        target: Some(text(&branch)),
        count,
        more,
        commits,
        ..Shown::default()
    };
    let exact = [onto.to_owned(), tip.clone(), head.clone()];
    let operation = MutationOperation::RunNativeRebase {
        upstream_oid: tip,
        newbase_oid: None,
        expected_head_oid: head,
    };
    shown.planned(path, rewrite, &exact, mutation(operation))
}

fn local_plan(path: &str, rewrite: &CompanionRewrite) -> Result<Planned> {
    match rewrite {
        CompanionRewrite::DeleteBranch { reference } => delete_branch(path, rewrite, reference),
        CompanionRewrite::DeleteTag { name } => delete_tag(path, rewrite, name),
        CompanionRewrite::DeleteStash { stash } => delete_stash(path, rewrite, stash),
        CompanionRewrite::DeleteWorktree { worktree } => delete_worktree(path, rewrite, worktree),
        CompanionRewrite::Discard { file } => discard(path, rewrite, file.as_deref()),
        CompanionRewrite::Rebase { onto } => rebase(path, rewrite, onto),
        CompanionRewrite::Restack | CompanionRewrite::LeasePush => {
            Err(rejected(CompanionRejection::MalformedRequest))
        }
    }
}

fn unchanged_since(path: &str, rewrite: &CompanionRewrite, stamp: &str) -> Result<()> {
    if local_plan(path, rewrite)?.preview.stamp != stamp {
        return Err(gone());
    }
    Ok(())
}

#[derive(Clone)]
struct RestackSource {
    stack: Stack,
    identity: PathBuf,
    data_dir: PathBuf,
}

impl RestackSource {
    fn plan(&self, path: &str) -> Result<(Planned, StackPreview)> {
        require_no_tracked_changes(path)?;
        let preview = preview_stack_subtree_restack_impl(
            &STACK_SERVICES,
            path.to_owned(),
            self.stack.clone(),
            self.identity.clone(),
            &self.data_dir,
            None,
        )?;
        let moved: Vec<_> = preview
            .affected_refs
            .iter()
            .filter(|held| held.proposed_oid.as_ref() != Some(&held.current_oid))
            .collect();
        if moved.is_empty() {
            return Err(nothing());
        }
        let exact: Vec<String> = self
            .stack
            .nodes
            .iter()
            .map(|node| format!("{} {}", node.branch_name, node.tip_oid))
            .chain(moved.iter().map(|held| format!("{} {}", held.ref_name, held.current_oid)))
            .chain(preview.nodes.iter().map(|node| format!("{:?}", node.verdict)))
            .collect();
        let branches: Vec<String> = moved
            .iter()
            .map(|held| match held.ref_name.strip_prefix(BRANCH_PREFIX) {
                Some(name) => name.to_owned(),
                None => held.ref_name.clone(),
            })
            .collect();
        let name = head_of(path)?.1.as_deref().map(text).ok_or_else(gone)?;
        let effect = Effect::Restack(Box::new(self.stack.clone()));
        let planned = Shown::files(name, branches).planned(
            path,
            &CompanionRewrite::Restack,
            &exact,
            effect,
        )?;
        Ok((planned, preview))
    }
}

struct Source {
    session: Arc<DashboardSession>,
    path: PathBuf,
    common: PathBuf,
}

impl Source {
    fn local(&self) -> Result<String> {
        let path = self.path.to_str();
        Ok(path.ok_or_else(|| rejected(CompanionRejection::RepositoryUnknown))?.to_owned())
    }

    async fn plan(&self, rewrite: CompanionRewrite) -> Result<Planned> {
        match rewrite {
            CompanionRewrite::Restack => {
                let source = self.restack().await?;
                let local = self.local()?;
                run_blocking(COMPANION_OPERATION, move || {
                    source.plan(&local).map(|(planned, _)| planned)
                })
                .await
            }
            CompanionRewrite::LeasePush => self.lease_push().await,
            rewrite => {
                let local = self.local()?;
                let planned =
                    run_blocking(COMPANION_OPERATION, move || local_plan(&local, &rewrite)).await?;
                if let Effect::Mutation(operation) = &planned.effect
                    && let MutationOperation::RemoveWorktree { worktree_path, .. } =
                        operation.as_ref()
                {
                    self.require_no_run(Path::new(worktree_path)).await?;
                }
                Ok(planned)
            }
        }
    }

    async fn require_no_run(&self, worktree: &Path) -> Result<()> {
        let id =
            self.common.to_str().ok_or_else(|| rejected(CompanionRejection::RepositoryUnknown))?;
        let store = self.session.store();
        let mut cursor = None;
        loop {
            let page = store.list_agent_runs(id.to_owned(), cursor, RUN_PAGE).await?;
            let (runs, next) = page.into_parts();
            let used = runs.iter().any(|run| {
                run.worktree_path.as_deref().is_some_and(|held| Path::new(held) == worktree)
            });
            if used {
                return Err(rejected(CompanionRejection::WorktreeProtected));
            }
            match next {
                Some(next) => cursor = Some(next),
                None => return Ok(()),
            }
        }
    }

    async fn restack(&self) -> Result<RestackSource> {
        let branch =
            head_of(&self.local()?)?.1.ok_or_else(|| rejected(CompanionRejection::DetachedHead))?;
        let listing = read_stack_listing(&self.session, self.path.clone()).await?;
        let stack = listing
            .stacks
            .into_iter()
            .find(|stack| stack.nodes.iter().any(|node| node.branch_name == branch))
            .ok_or_else(nothing)?;
        Ok(RestackSource {
            stack,
            identity: self.session.stack_identity(&self.path)?,
            data_dir: workspace_runtime::app_data::app_data_dir()?,
        })
    }

    async fn lease_push(&self) -> Result<Planned> {
        let local = self.local()?;
        let (Some(head), Some(_)) = head_of(&local)? else {
            return Err(rejected(CompanionRejection::DetachedHead));
        };
        let (check, target) = push_target(&self.session, &self.path, false).await?;
        let mut request = PushRefspecRequest {
            expected_local_oid: Some(head.clone()),
            expected_remote_oid: None,
            no_verify: false,
            ..target
        };
        let mut services = self.session.read_services();
        services.remote_credentials =
            Some(Arc::new(GitConfigCredentialSource::unattended(self.path.clone())));
        let operation =
            ReadOperation::RejectedPush { request: request.clone(), list_limit: MAX_SHOWN_COMMITS };
        let remote = execute_read(
            self.session.repository_scope(),
            &self.session.scheduler(),
            services,
            self.path.clone(),
            operation,
            None,
            GitEnvironmentPolicy::HonourCaller,
        )
        .await?
        .into_rejected_push()?;
        let tip = remote.remote_oid.ok_or_else(nothing)?;
        let RemoteCommitLoss::Known { commits, total, .. } = remote.comparison else {
            return Err(rejected(CompanionRejection::PushRefused));
        };
        if total == 0 {
            return Err(nothing());
        }
        request.expected_remote_oid = Some(tip.clone());
        let destination = shown_target(&check, &request);
        let exact = [head, tip, check.seen().to_owned()];
        let shown = Shown {
            name: format!("{}/{}", destination.remote, destination.branch),
            default_branch: remote.is_default_branch == Some(true),
            count: total as u64,
            commits: commits
                .into_iter()
                .take(MAX_SHOWN_COMMITS)
                .map(|commit| CompanionRewriteCommit {
                    subject: text(&commit.subject),
                    author: Some(text(&commit.author)),
                })
                .collect(),
            ..Shown::default()
        };
        let effect = Effect::LeasePush(Box::new((check, request)));
        shown.planned(&local, &CompanionRewrite::LeasePush, &exact, effect)
    }
}

impl RepositoryReader {
    pub(super) async fn rewrite_preview(
        &self,
        rewrite: CompanionRewrite,
    ) -> Result<CompanionReply> {
        let source = Source {
            session: Arc::clone(&self.session),
            path: self.repository.path.clone(),
            common: self.repository.common.clone(),
        };
        let planned = source
            .plan(rewrite)
            .await
            .map_err(|error| super::work::refusal(error, CompanionRejection::HostRefused))?;
        Ok(CompanionReply::RewritePreview { preview: planned.preview })
    }
}

impl RepositoryJob {
    pub(super) async fn rewrite(&self, rewrite: CompanionRewrite, stamp: String) -> Result<()> {
        let source = Source {
            session: Arc::clone(&self.session),
            path: self.path.clone(),
            common: self.common.clone(),
        };
        if matches!(rewrite, CompanionRewrite::Restack) {
            return self.restack(source.restack().await?, stamp).await;
        }
        let planned = source.plan(rewrite.clone()).await?;
        if planned.preview.stamp != stamp {
            return Err(gone());
        }
        match planned.effect {
            Effect::Mutation(operation) => self.rewrite_locally(*operation, rewrite, stamp).await,
            Effect::LeasePush(push) => {
                let (check, request) = *push;
                let operation = TransportOperation::PushRefspec { request };
                self.transport(operation, Some(check)).await?;
                Ok(())
            }
            Effect::Restack(_) => Err(rejected(CompanionRejection::MalformedRequest)),
        }
    }

    async fn rewrite_locally(
        &self,
        operation: MutationOperation,
        rewrite: CompanionRewrite,
        stamp: String,
    ) -> Result<()> {
        let rebasing = matches!(rewrite, CompanionRewrite::Rebase { .. });
        let before = changed_files(&self.seen.path)?;
        let outcome =
            self.mutate(operation, move |path| unchanged_since(path, &rewrite, &stamp)).await;
        match outcome {
            Ok(MutationResult::RunNativeRebase(execution)) if execution.pause.is_some() => {
                Err(rejected(CompanionRejection::EndedMidway))
            }
            Ok(MutationResult::RestorePaths(kept))
                if kept.not_saved.is_some() || !kept.unsaved_paths.is_empty() =>
            {
                Err(rejected(CompanionRejection::EndedMidway))
            }
            Ok(_) => Ok(()),
            Err(Error::Discard { reason: DiscardRejection::SaveRequired { .. } }) => {
                Err(rejected(CompanionRejection::DiscardNotSaved))
            }
            Err(Error::DiscardInterrupted { .. }) => Err(rejected(CompanionRejection::EndedMidway)),
            Err(Error::RebaseConflict { .. }) if rebasing => self.undo_rebase().await,
            Err(error) if rebasing => self.interrupted(&before, error),
            Err(error) => Err(error),
        }
    }

    async fn undo_rebase(&self) -> Result<()> {
        let undone = self
            .session
            .mutate_checked(
                self.path.clone(),
                MutationOperation::AbortNativeRebase {},
                Some(PHONE_COMMAND_LIMIT),
                || Ok(()),
            )
            .await;
        if let Err(error) = undone {
            tracing::warn!(code = error.code(), "a phone rebase was not undone");
        }
        if operation_in_progress(&self.seen.path)? {
            return Err(rejected(CompanionRejection::OperationInProgress));
        }
        if !self.seen.holds_head()? {
            return Err(rejected(CompanionRejection::EndedMidway));
        }
        Err(rejected(CompanionRejection::RebaseConflicts))
    }

    async fn restack(&self, source: RestackSource, stamp: String) -> Result<()> {
        let store = self.session.store();
        let seen: Seen = self.seen.clone();
        let job = JobId { query_key: RESTACK_JOB_KEY.to_owned(), sequence: 0 };
        let interruption = MutationInterruption::ResumableAtSafePoint;
        let applied = self
            .session
            .stack_mutation(self.path.clone(), interruption, move |canonical, context| {
                seen.unchanged()?;
                let (planned, preview) = source.plan(&seen.path)?;
                if planned.preview.stamp != stamp {
                    return Err(gone());
                }
                seen.pass();
                let scope = StackExecutionScope { services: &STACK_SERVICES, store, canonical };
                apply_stack_restack_impl(
                    scope,
                    source.stack,
                    preview,
                    job,
                    NODE_BOUNDARY_CANCELLATION,
                    &context,
                )
            })
            .await;
        let operation = match applied {
            Ok(operation) => operation,
            Err(error) if !self.seen.passed() => return Err(error),
            Err(error) => {
                tracing::warn!(code = error.code(), "a phone restack stopped");
                return Err(rejected(if operation_in_progress(&self.seen.path)? {
                    CompanionRejection::OperationInProgress
                } else {
                    CompanionRejection::RepositoryOutcomeUnknown
                }));
            }
        };
        match operation.state {
            StackOperationState::Completed => Ok(()),
            StackOperationState::Paused { .. } => {
                let id = operation.id.as_str().to_owned();
                let undone = abort_restack(&self.session, self.path.clone(), id).await?;
                Err(rejected(match undone.state {
                    StackOperationState::Aborted => CompanionRejection::RebaseConflicts,
                    StackOperationState::Planned
                    | StackOperationState::Running
                    | StackOperationState::Paused { .. }
                    | StackOperationState::Completed
                    | StackOperationState::Failed { .. } => CompanionRejection::EndedMidway,
                }))
            }
            StackOperationState::Planned
            | StackOperationState::Running
            | StackOperationState::Aborted
            | StackOperationState::Failed { .. } => Err(rejected(CompanionRejection::EndedMidway)),
        }
    }
}
