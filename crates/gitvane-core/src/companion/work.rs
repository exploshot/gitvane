use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use git_engine::GitEnvironmentPolicy;
use providers::git_config_credentials::GitConfigCredentialSource;
use shared_errors::{
    CommitCause, CompanionRejection, Error, Result, StashMutationRefusal, SwitchMutationRefusal,
};
use shared_types::companion::{
    CompanionCapability, CompanionReply, CompanionRepositoryWork, CompanionRepositoryWrite,
    CompanionSwitchChoice, CompanionWorkBlocker, CompanionWorkFile, CompanionWorkspace,
    MAX_COMPANION_TEXT_CHARACTERS,
};
use shared_types::{
    BranchRef, CommitRequest, FetchRequest, PullRefusalReason, PullRequest, PullStatus,
    PushRefspecRequest, RefKind, RemoteEntry, RepositoryStatus, StashApplyRequest, StashEntry,
    StashPopRequest, StashSaveRequest, StatusEntry, SwitchChangesChoice, SwitchWithChangesRequest,
    WorkingTreeStatus,
};
use team_docs::{DeviceId, encode_hex};
use workspace_runtime::blocking::run_blocking;
use workspace_runtime::dashboard_session::DashboardSession;
use workspace_runtime::jobs::JobLane;
use workspace_runtime::mutations::MutationOperation;
use workspace_runtime::reads::ReadOperation;
use workspace_runtime::transport::TransportOperation;

use super::{
    COMPANION_OPERATION, CompanionHost, MAX_COMMENT_CHARACTERS, MAX_STATUS_PATH_BYTES, Right, Work,
    digest, is_staged, is_unstaged, rejected, shown_path, take_budget, text,
};
use crate::review_checkout::default_remote_name;
use crate::team_document_endpoint::local_key_vault;

const MAX_WORK_FILES: usize = 500;
const LOCAL_BRANCH_PREFIX: &str = "refs/heads/";
const REMOTE_BRANCH_PREFIX: &str = "refs/remotes/";

#[derive(Clone)]
struct Seen {
    right: Right,
    path: String,
    head: Option<String>,
    branch: Option<String>,
    passed: Arc<AtomicBool>,
}

impl Seen {
    fn unchanged(&self) -> Result<()> {
        self.right.require()?;
        if operation_in_progress(&self.path)? {
            return Err(rejected(CompanionRejection::OperationInProgress));
        }
        let (head, branch) = git_engine::resolve_head_state(&self.path)?;
        if head != self.head || branch != self.branch {
            return Err(rejected(CompanionRejection::StateChanged));
        }
        Ok(())
    }

    fn pass(&self) {
        self.passed.store(true, Ordering::SeqCst);
    }

    fn check(&self, also: impl FnOnce(&str) -> Result<()>) -> Result<()> {
        self.unchanged()?;
        also(&self.path)?;
        self.pass();
        Ok(())
    }

    fn branch(&self) -> Result<&str> {
        self.branch.as_deref().ok_or_else(|| rejected(CompanionRejection::DetachedHead))
    }

    fn refusal(&self, error: Error) -> Error {
        let otherwise = if self.passed.load(Ordering::SeqCst) {
            CompanionRejection::OutcomeUnknown
        } else {
            CompanionRejection::HostRefused
        };
        refusal(error, otherwise)
    }
}

struct RepositoryJob {
    session: Arc<DashboardSession>,
    path: PathBuf,
    seen: Seen,
}

impl RepositoryJob {
    async fn run(self, work: CompanionRepositoryWork) -> Result<()> {
        match work {
            CompanionRepositoryWork::Stage { file, seen } => self.stage(file, seen).await,
            CompanionRepositoryWork::Unstage { file, seen } => self.unstage(file, seen).await,
            CompanionRepositoryWork::Commit { message, seen } => self.commit(message, seen).await,
            CompanionRepositoryWork::Stash { message, untracked, seen } => {
                self.stash(message, untracked, seen).await
            }
            CompanionRepositoryWork::ApplyStash { stash } => self.apply_stash(stash, false).await,
            CompanionRepositoryWork::PopStash { stash } => self.apply_stash(stash, true).await,
            CompanionRepositoryWork::SwitchBranch { target, choice } => {
                self.switch(target, choice).await
            }
            CompanionRepositoryWork::Fetch => self.fetch().await,
            CompanionRepositoryWork::Pull => self.pull().await,
            CompanionRepositoryWork::Push { publish } => self.push(publish).await,
        }
    }

    async fn mutate(
        &self,
        operation: MutationOperation,
        also: impl FnOnce(&str) -> Result<()> + Send + 'static,
    ) -> Result<()> {
        let seen = self.seen.clone();
        self.session
            .mutate_checked(self.path.clone(), operation, move || seen.check(also))
            .await
            .map(drop)
    }

    async fn status(&self) -> Result<RepositoryStatus> {
        self.session.read_status(self.path.clone(), JobLane::Interactive).await
    }

    async fn stage(&self, file: Option<String>, seen: String) -> Result<()> {
        let status = self.status().await?;
        let operation = match file {
            Some(key) => {
                let entry = listed_entry(&status, &key)?;
                if entry.is_conflicted() {
                    return Err(rejected(CompanionRejection::ConflictedFile));
                }
                MutationOperation::StageFile { path: entry.path.clone() }
            }
            None => {
                if status.entries.iter().any(StatusEntry::is_conflicted) {
                    return Err(rejected(CompanionRejection::ConflictedFile));
                }
                MutationOperation::StagePathspec { paths: vec![String::new()], force: false }
            }
        };
        self.mutate(operation, move |path| same_files(path, &seen)).await
    }

    async fn unstage(&self, file: Option<String>, seen: String) -> Result<()> {
        let status = self.status().await?;
        let chosen: Vec<&StatusEntry> = match file {
            Some(key) => vec![listed_entry(&status, &key)?],
            None => status.entries.iter().filter(|entry| is_staged(entry)).collect(),
        };
        if chosen.iter().any(|entry| !is_staged(entry)) || chosen.is_empty() {
            return Err(rejected(CompanionRejection::NothingStaged));
        }
        let paths = chosen
            .into_iter()
            .flat_map(|entry| std::iter::once(&entry.path).chain(entry.orig_path.as_ref()))
            .cloned()
            .collect();
        let operation = MutationOperation::UnstagePaths { paths };
        self.mutate(operation, move |path| same_files(path, &seen)).await
    }

    async fn commit(&self, message: String, seen: String) -> Result<()> {
        self.seen.branch()?;
        if message.trim().is_empty()
            || message.contains('\0')
            || message.chars().count() > MAX_COMMENT_CHARACTERS
        {
            return Err(rejected(CompanionRejection::MessageInvalid));
        }
        let identity = self
            .session
            .read(self.path.clone(), ReadOperation::CommitIdentity {})
            .await?
            .into_get_commit_identity()?
            .ok_or_else(|| rejected(CompanionRejection::IdentityMissing))?;
        let request = CommitRequest {
            message,
            author: git_engine::current_author_signature(identity.name, identity.email)?,
            author_date: None,
            committer_date: None,
            no_verify: false,
        };
        self.mutate(MutationOperation::CreateCommit { request }, move |path| {
            let status = git_engine::get_repository_status(path)?;
            if !status.entries.iter().any(is_staged) {
                return Err(rejected(CompanionRejection::NothingStaged));
            }
            if git_engine::staged_fingerprint(path)? != seen {
                return Err(rejected(CompanionRejection::StateChanged));
            }
            Ok(())
        })
        .await
    }

    async fn stash(&self, message: Option<String>, untracked: bool, seen: String) -> Result<()> {
        let message = message.map(|message| message.trim().to_owned()).filter(|m| !m.is_empty());
        let unfit = |message: &String| {
            message.chars().count() > MAX_COMPANION_TEXT_CHARACTERS
                || message.chars().any(char::is_control)
        };
        if message.as_ref().is_some_and(unfit) {
            return Err(rejected(CompanionRejection::MessageInvalid));
        }
        let request = StashSaveRequest { message, include_untracked: untracked, keep_index: false };
        let operation = MutationOperation::SaveStash { request };
        self.mutate(operation, move |path| same_files(path, &seen)).await
    }

    async fn apply_stash(&self, stash: String, pop: bool) -> Result<()> {
        let listed = self
            .session
            .read(self.path.clone(), ReadOperation::Stashes {})
            .await?
            .into_list_stashes()?;
        let StashEntry { index, oid, .. } = listed
            .entries
            .into_iter()
            .find(|entry| entry.oid == stash)
            .ok_or_else(|| rejected(CompanionRejection::StateChanged))?;
        let operation = if pop {
            let request = StashPopRequest { index, oid, reinstate_index: false };
            MutationOperation::PopStash { request }
        } else {
            let request = StashApplyRequest { index, oid, reinstate_index: false };
            MutationOperation::ApplyStash { request }
        };
        self.mutate(operation, |_| Ok(())).await
    }

    async fn branches(&self) -> Result<Vec<BranchRef>> {
        self.session.read(self.path.clone(), ReadOperation::Branches {}).await?.into_branches()
    }

    async fn switch(&self, target: String, choice: Option<CompanionSwitchChoice>) -> Result<()> {
        let local = self.branches().await?.into_iter().any(|branch| {
            matches!(branch.kind, RefKind::LocalBranch) && branch.full_name == target
        });
        if !local {
            return Err(rejected(CompanionRejection::StateChanged));
        }
        let (choice, include_untracked) = match choice {
            None => (SwitchChangesChoice::Unspecified, false),
            Some(CompanionSwitchChoice::TakeAlong) => (SwitchChangesChoice::Carry, true),
            Some(CompanionSwitchChoice::Stash) => (SwitchChangesChoice::StashAndSwitch, true),
        };
        let request = SwitchWithChangesRequest {
            target,
            choice,
            include_untracked,
            expected_head_oid: self.seen.head.clone(),
            expected_branch: self.seen.branch.clone(),
        };
        let operation = MutationOperation::SwitchWithChanges { request };
        self.mutate(operation, |_| Ok(())).await
    }

    async fn transport(&self, operation: TransportOperation) -> Result<()> {
        let seen = self.seen.clone();
        let fetching = matches!(operation, TransportOperation::Fetch { .. });
        let source = Arc::new(GitConfigCredentialSource::unattended(self.path.clone()));
        let settled = self
            .session
            .transport_checked(
                self.path.clone(),
                operation,
                source,
                Arc::new(local_key_vault()),
                move || {
                    if fetching {
                        seen.right.require()?;
                        seen.pass();
                        return Ok(());
                    }
                    seen.check(|_| Ok(()))
                },
            )
            .await;
        if let Some(warning) = settled.warning {
            tracing::warn!(%warning, "companion transport credentials");
        }
        match settled.result? {
            workspace_runtime::transport::TransportResult::Pull(outcome) => {
                pulled(outcome.status, outcome.refusal_reason)
            }
            _ => Ok(()),
        }
    }

    async fn remotes(&self) -> Result<Vec<RemoteEntry>> {
        self.session.read(self.path.clone(), ReadOperation::Remotes {}).await?.into_list_remotes()
    }

    async fn fetch_request(&self, remote_name: String, prune: bool, tags: bool) -> Result<()> {
        let refspecs = self
            .session
            .read(
                self.path.clone(),
                ReadOperation::ConfiguredFetchRefspecs { remote_name: remote_name.clone() },
            )
            .await?
            .into_configured_fetch_refspecs()?;
        let request = FetchRequest { remote_name, refspecs, prune, download_tags: tags };
        self.transport(TransportOperation::Fetch { request }).await
    }

    async fn fetch(&self) -> Result<()> {
        let options = self.session.command_options(self.path.clone()).await?;
        let remotes = self.remotes().await?;
        let remote = default_remote_name(&remotes, options.fetch_remote.as_deref())
            .ok_or_else(|| rejected(CompanionRejection::NoRemote))?;
        self.fetch_request(remote.to_owned(), options.fetch_prune, options.fetch_tags).await
    }

    async fn pull(&self) -> Result<()> {
        let branch = self.seen.branch()?.to_owned();
        let options = self.session.command_options(self.path.clone()).await?;
        let request = PullRequest {
            target: None,
            expected_branch: Some(branch),
            policy: options.pull_policy,
        };
        self.transport(TransportOperation::PullAbortingConflicts { request }).await
    }

    async fn push(&self, publish: bool) -> Result<()> {
        let branch = self.seen.branch()?.to_owned();
        let tracked = self.branches().await?.into_iter().any(|held| {
            matches!(held.kind, RefKind::LocalBranch)
                && held.name == branch
                && held.upstream.is_some()
        });
        match (tracked, publish) {
            (true, true) => return Err(rejected(CompanionRejection::StateChanged)),
            (false, false) => return Err(rejected(CompanionRejection::NoUpstream)),
            _ => {}
        }
        let remote = if publish {
            let options = self.session.command_options(self.path.clone()).await?;
            let remotes = self.remotes().await?;
            let remote = default_remote_name(&remotes, options.push_remote.as_deref())
                .ok_or_else(|| rejected(CompanionRejection::NoRemote))?;
            Some(remote.to_owned())
        } else {
            None
        };
        let path = self.seen.path.clone();
        let target = run_blocking(COMPANION_OPERATION, move || {
            let environment = GitEnvironmentPolicy::HonourCaller;
            match remote {
                Some(remote) => git_engine::publish_push_target(&path, Some(&remote), environment),
                None => git_engine::configured_push_target(&path, environment),
            }
        })
        .await?;
        let request = PushRefspecRequest {
            expected_local_oid: self.seen.head.clone(),
            expected_remote_oid: None,
            no_verify: false,
            ..target
        };
        let remote_name = request.remote_name.clone();
        let destination = request.destination_branch.clone();
        self.transport(TransportOperation::PushRefspec { request }).await?;
        if publish { self.follow(branch, remote_name, &destination).await } else { Ok(()) }
    }

    async fn follow(&self, branch: String, remote: String, destination: &str) -> Result<()> {
        let name = destination
            .strip_prefix(LOCAL_BRANCH_PREFIX)
            .ok_or_else(|| rejected(CompanionRejection::OutcomeUnknown))?;
        let upstream_ref = format!("{REMOTE_BRANCH_PREFIX}{remote}/{name}");
        let refspec = format!("+{destination}:{upstream_ref}");
        let request = FetchRequest {
            remote_name: remote,
            refspecs: vec![refspec],
            prune: false,
            download_tags: false,
        };
        self.transport(TransportOperation::Fetch { request }).await?;
        let request = shared_types::BranchUpstreamRequest { branch_name: branch, upstream_ref };
        self.mutate(MutationOperation::SetBranchUpstream { request }, |_| Ok(())).await
    }
}

fn pulled(status: PullStatus, reason: Option<PullRefusalReason>) -> Result<()> {
    let refused = match status {
        PullStatus::UpToDate
        | PullStatus::FastForwarded
        | PullStatus::Merged
        | PullStatus::Rebased => return Ok(()),
        PullStatus::Paused | PullStatus::Cancelled => CompanionRejection::OutcomeUnknown,
        PullStatus::Refused => match reason {
            Some(PullRefusalReason::MissingUpstream) => CompanionRejection::NoUpstream,
            Some(PullRefusalReason::DetachedHead) => CompanionRejection::DetachedHead,
            Some(PullRefusalReason::DirtyWorktree) => CompanionRejection::LocalChangesInTheWay,
            Some(PullRefusalReason::OperationInProgress) => CompanionRejection::OperationInProgress,
            Some(PullRefusalReason::Diverged | PullRefusalReason::UnrelatedHistories) => {
                CompanionRejection::PullDiverged
            }
            Some(PullRefusalReason::HeadChanged | PullRefusalReason::RemoteChanged) => {
                CompanionRejection::StateChanged
            }
            None => CompanionRejection::HostRefused,
        },
    };
    Err(rejected(refused))
}

fn refusal(error: Error, otherwise: CompanionRejection) -> Error {
    use CompanionRejection as Refused;
    let reason = match error {
        Error::Companion { .. } => return error,
        Error::WorktreeOccupiedByAgent { .. } | Error::RepositoryLeaseBusy { .. } => {
            Refused::RepositoryBusy
        }
        Error::Commit { cause: CommitCause::HookRejected, .. }
        | Error::PushHookRejected { .. }
        | Error::ReferenceTransactionHookRejected { .. } => Refused::HookRefused,
        Error::Signing { .. } => Refused::SigningFailed,
        Error::Authentication { .. }
        | Error::MissingCredential { .. }
        | Error::CredentialStoreUnavailable { .. }
        | Error::CredentialFile { .. } => Refused::SignInNeeded,
        Error::PushRejected { .. } | Error::PushNonFastForward { .. } => Refused::PushRefused,
        Error::PullConflict { .. } | Error::RebaseConflict { .. } => Refused::PullConflicts,
        Error::StashMutationRefused { reason, .. } => match reason {
            StashMutationRefusal::NoLocalChanges => Refused::NothingToStash,
            StashMutationRefusal::MissingIdentity => Refused::IdentityMissing,
            StashMutationRefusal::ConflictsOnApply { .. } => Refused::StashConflicts,
            _ => Refused::LocalChangesInTheWay,
        },
        Error::SwitchMutationRefused { reason, .. } => match reason {
            SwitchMutationRefusal::FilesInTheWay { ref ignored, .. } if !ignored.is_empty() => {
                Refused::LocalChangesInTheWay
            }
            SwitchMutationRefusal::FilesInTheWay { carry_available: true, .. } => {
                Refused::SwitchBlockedCanCarry
            }
            SwitchMutationRefusal::FilesInTheWay { .. }
            | SwitchMutationRefusal::UntrackedConsentRequired { .. } => Refused::SwitchBlocked,
            SwitchMutationRefusal::StaleHead => Refused::StateChanged,
            SwitchMutationRefusal::AgentWorktree => Refused::RepositoryBusy,
            SwitchMutationRefusal::CheckedOutElsewhere { .. } => Refused::BranchElsewhere,
            SwitchMutationRefusal::SubmoduleChanges { .. } => Refused::SubmoduleChanged,
            SwitchMutationRefusal::DetachedHead => Refused::DetachedHead,
            SwitchMutationRefusal::StashOperationFailed { .. } => Refused::OutcomeUnknown,
        },
        _ => otherwise,
    };
    rejected(reason)
}

fn operation_in_progress(path: &str) -> Result<bool> {
    let running = git_engine::in_progress_operations(path)?;
    Ok(running.merging
        || running.rebasing
        || running.cherry_picking
        || running.reverting
        || running.open_sequence.is_some())
}

fn file_key(entry: &StatusEntry) -> String {
    let state = format!("{:?}{:?}\0{}", entry.index_status, entry.worktree_status, entry.path);
    encode_hex(&digest(state.as_bytes()))
}

fn list_id(status: &RepositoryStatus) -> String {
    let mut keys: Vec<String> = status.entries.iter().map(file_key).collect();
    keys.sort_unstable();
    encode_hex(&digest(keys.concat().as_bytes()))
}

fn same_files(path: &str, seen: &str) -> Result<()> {
    if list_id(&git_engine::get_repository_status(path)?) != seen {
        return Err(rejected(CompanionRejection::StateChanged));
    }
    Ok(())
}

fn listed_entry<'a>(status: &'a RepositoryStatus, key: &str) -> Result<&'a StatusEntry> {
    status
        .entries
        .iter()
        .find(|entry| file_key(entry) == key)
        .ok_or_else(|| rejected(CompanionRejection::StateChanged))
}

fn work_file(entry: &StatusEntry) -> CompanionWorkFile {
    CompanionWorkFile {
        key: file_key(entry),
        path: shown_path(&entry.path),
        staged: is_staged(entry),
        unstaged: is_unstaged(entry),
        untracked: entry.worktree_status == WorkingTreeStatus::Untracked,
        conflicted: entry.is_conflicted(),
    }
}

impl CompanionHost {
    pub(super) async fn workspace(
        &self,
        device: &DeviceId,
        repository: &str,
    ) -> Result<CompanionReply> {
        let rights = self.require(device)?.capabilities;
        let path = self.repository(repository)?.path;
        let local = path
            .to_str()
            .ok_or_else(|| rejected(CompanionRejection::RepositoryUnknown))?
            .to_owned();
        let (status, branches) = tokio::try_join!(
            self.session.read_status(path.clone(), JobLane::Interactive),
            self.session.read(path, ReadOperation::Branches {}),
        )?;
        let ((head, branch), staged_seen, running) = run_blocking(COMPANION_OPERATION, move || {
            Ok((
                git_engine::resolve_head_state(&local)?,
                git_engine::staged_fingerprint(&local)?,
                operation_in_progress(&local)?,
            ))
        })
        .await?;
        let tracked = branches.into_branches()?.into_iter().find(|held| {
            matches!(held.kind, RefKind::LocalBranch) && Some(&held.name) == branch.as_ref()
        });
        let upstream = tracked.as_ref().and_then(|held| held.upstream.as_deref()).map(text);
        let diverged = tracked.filter(|held| held.upstream.is_some());
        let blocker = if running {
            Some(CompanionWorkBlocker::OperationInProgress)
        } else {
            branch.is_none().then_some(CompanionWorkBlocker::DetachedHead)
        };
        let listed: Vec<&StatusEntry> = status
            .entries
            .iter()
            .filter(|entry| entry.is_conflicted() || is_staged(entry) || is_unstaged(entry))
            .collect();
        let mut remaining = MAX_STATUS_PATH_BYTES;
        let files = listed
            .iter()
            .take(MAX_WORK_FILES)
            .map(|entry| work_file(entry))
            .take_while(|file| take_budget(&mut remaining, file.path.len()))
            .collect();
        Ok(CompanionReply::Workspace {
            workspace: CompanionWorkspace {
                head,
                branch: branch.as_deref().map(text),
                upstream,
                ahead: diverged.as_ref().map(|held| held.ahead),
                behind: diverged.as_ref().map(|held| held.behind),
                files,
                count: listed.len() as u64,
                files_seen: list_id(&status),
                staged_seen,
                blocker,
                may_change: rights.contains(&CompanionCapability::ChangeRepository),
                may_sync: rights.contains(&CompanionCapability::SyncRepository),
            },
        })
    }

    pub(super) async fn change_repository(
        &self,
        write: CompanionRepositoryWrite,
        right: Right,
    ) -> Result<Work> {
        let path = self.repository(&write.repository)?.path;
        let local = path
            .to_str()
            .ok_or_else(|| rejected(CompanionRejection::RepositoryUnknown))?
            .to_owned();
        let seen = Seen {
            right,
            path: local,
            head: write.head,
            branch: write.branch,
            passed: Arc::default(),
        };
        let job = RepositoryJob { session: Arc::clone(&self.session), path, seen };
        Ok(Box::pin(async move {
            let seen = job.seen.clone();
            job.run(write.work).await.map_err(|error| seen.refusal(error))
        }))
    }
}
