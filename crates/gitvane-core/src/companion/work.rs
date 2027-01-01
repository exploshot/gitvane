use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use engine_git::{GitEnvironmentPolicy, TransportCheckpointPhase};
use shared_errors::{
    CommitCause, CompanionRejection, Error, Result, StashMutationRefusal, SwitchMutationRefusal,
};
use shared_types::companion::{
    CompanionOutcome, CompanionPushTarget, CompanionReply, CompanionRepositoryWork,
    CompanionRepositoryWrite, CompanionSwitchChoice, CompanionWorkBlocker, CompanionWorkFile,
    CompanionWorkNote, CompanionWorkspace, MAX_COMPANION_TEXT_CHARACTERS,
};
use shared_types::{
    BranchRef, CommitRequest, FetchRequest, PullRefusalReason, PullRequest, PullStatus,
    PushRefspecRequest, RefKind, RemoteEntry, RepositoryStatus, StashApplyRequest, StashEntry,
    StashPopRequest, StashSaveRequest, StatusEntry, SwitchChangesChoice, SwitchReturnStatus,
    SwitchWithChangesOutcome, SwitchWithChangesRequest, WorkingTreeStatus,
};
use team_docs::encode_hex;
use workspace_runtime::blocking::run_blocking;
use workspace_runtime::dashboard_session::DashboardSession;
use workspace_runtime::jobs::JobLane;
use workspace_runtime::jujutsu::with_own_head;
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, ReadResult};
use workspace_runtime::transport::{TransportOperation, TransportResult};

use super::repository::RepositoryReader;
use super::{
    COMPANION_OPERATION, CompanionHost, MAX_COMMENT_CHARACTERS, MAX_STATUS_PATH_BYTES, Right, Work,
    digest, is_staged, is_unstaged, rejected, shown_path, take_budget, text,
};
use crate::provider_environment::ProviderEnvironment;
use crate::review_checkout::default_remote_name;
use crate::stack_submission_session::session_credentials;
use crate::team_document_endpoint::local_key_vault;

const MAX_WORK_FILES: usize = 500;
const LOCAL_BRANCH_PREFIX: &str = "refs/heads/";
const REMOTE_BRANCH_PREFIX: &str = "refs/remotes/";
pub(super) const PHONE_COMMAND_LIMIT: Duration = Duration::from_secs(5 * 60);
const SIGNING_ENABLED: &str = "true";
const UNEXPECTED_PUSH_TARGET: &str = "the push target read returned another result";

pub(super) type Noted = Arc<OnceLock<CompanionOutcome>>;

#[derive(Clone)]
pub(super) struct Seen {
    right: Right,
    pub(super) path: String,
    head: Option<String>,
    branch: Option<String>,
    passed: Arc<AtomicBool>,
}

impl Seen {
    pub(super) fn unchanged(&self) -> Result<()> {
        self.right.require()?;
        if operation_in_progress(&self.path)? {
            return Err(rejected(CompanionRejection::OperationInProgress));
        }
        let (head, branch) = head_of(&self.path)?;
        if head != self.head || branch.as_deref().map(text) != self.branch {
            return Err(rejected(CompanionRejection::StateChanged));
        }
        Ok(())
    }

    pub(super) fn passed(&self) -> bool {
        self.passed.load(Ordering::SeqCst)
    }

    pub(super) fn holds_head(&self) -> Result<bool> {
        Ok(head_of(&self.path)?.0 == self.head)
    }

    pub(super) fn pass(&self) {
        self.passed.store(true, Ordering::SeqCst);
    }

    fn check(&self, also: impl FnOnce(&str) -> Result<()>) -> Result<()> {
        self.unchanged()?;
        also(&self.path)?;
        self.pass();
        Ok(())
    }

    fn branch(&self) -> Result<String> {
        let shown =
            self.branch.as_ref().ok_or_else(|| rejected(CompanionRejection::DetachedHead))?;
        head_of(&self.path)?
            .1
            .filter(|name| text(name) == *shown)
            .ok_or_else(|| rejected(CompanionRejection::StateChanged))
    }

    fn signs_commits(&self) -> Result<bool> {
        let environment = GitEnvironmentPolicy::ScrubInherited;
        let settings = engine_git::get_signing_settings(Some(&self.path), environment)?;
        Ok(settings
            .effective
            .is_some_and(|held| held.commit_sign.value.as_deref() == Some(SIGNING_ENABLED)))
    }

    fn refusal(&self, error: Error) -> Error {
        match error {
            Error::Commit { cause: CommitCause::Other, .. } => match self.signs_commits() {
                Ok(true) => rejected(CompanionRejection::SigningFailed),
                Ok(false) => rejected(CompanionRejection::HostRefused),
                Err(unreadable) => refusal(unreadable, CompanionRejection::HostRefused),
            },
            Error::Transport { .. } if !self.passed() => {
                rejected(CompanionRejection::RemoteUnreachable)
            }
            error if self.passed() => refusal(error, CompanionRejection::RepositoryOutcomeUnknown),
            error => refusal(error, CompanionRejection::HostRefused),
        }
    }
}

pub(super) struct PushCheck {
    publish: bool,
    remembered: Option<String>,
    seen: String,
}

impl PushCheck {
    pub(super) fn seen(&self) -> &str {
        &self.seen
    }

    fn require(&self, path: &str) -> Result<()> {
        let environment = GitEnvironmentPolicy::HonourCaller;
        let target = with_own_head(Path::new(path), || {
            if self.publish {
                engine_git::publish_push_target(path, self.remembered.as_deref(), environment)
            } else {
                engine_git::configured_push_target(path, environment)
            }
        })?;
        if target_key(path, &target)? != self.seen {
            return Err(rejected(CompanionRejection::StateChanged));
        }
        Ok(())
    }
}

pub(super) async fn push_target(
    session: &DashboardSession,
    path: &Path,
    publish: bool,
) -> Result<(PushCheck, PushRefspecRequest)> {
    let remotes: Vec<RemoteEntry> =
        session.read(path.to_path_buf(), ReadOperation::Remotes {}).await?.into_list_remotes()?;
    let listed = |name: &str| remotes.iter().any(|remote| remote.name == name);
    let remembered = if publish {
        session.command_options(path.to_path_buf()).await?.push_remote.filter(|name| listed(name))
    } else {
        None
    };
    let operation = if publish {
        ReadOperation::PublishPushTarget { remote_name: remembered.clone() }
    } else {
        ReadOperation::ConfiguredPushTarget {}
    };
    let target = match session.read(path.to_path_buf(), operation).await? {
        ReadResult::PublishPushTarget(target) | ReadResult::ConfiguredPushTarget(target) => target,
        _ => return Err(Error::Ipc { detail: UNEXPECTED_PUSH_TARGET.to_owned() }),
    };
    if !listed(&target.remote_name) {
        return Err(rejected(CompanionRejection::NoPushTarget));
    }
    let local =
        path.to_str().ok_or_else(|| rejected(CompanionRejection::RepositoryUnknown))?.to_owned();
    let (seen, target) =
        run_blocking(COMPANION_OPERATION, move || Ok((target_key(&local, &target)?, target)))
            .await?;
    Ok((PushCheck { publish, remembered, seen }, target))
}

fn target_key(path: &str, target: &PushRefspecRequest) -> Result<String> {
    let environment = GitEnvironmentPolicy::HonourCaller;
    let address = engine_git::push_address_digest(path, &target.remote_name, environment)?;
    let spelled =
        [&target.remote_name, &target.source_branch, &target.destination_branch, &address]
            .map(String::as_str)
            .join("\0");
    Ok(encode_hex(&digest(spelled.as_bytes())))
}

fn short_branch(branch: &str) -> &str {
    match branch.strip_prefix(LOCAL_BRANCH_PREFIX) {
        Some(name) => name,
        None => branch,
    }
}

pub(super) fn shown_target(check: &PushCheck, target: &PushRefspecRequest) -> CompanionPushTarget {
    let branch = &target.destination_branch;
    CompanionPushTarget {
        remote: text(&target.remote_name),
        branch: text(short_branch(branch)),
        seen: check.seen.clone(),
    }
}

pub(super) fn head_of(path: &str) -> Result<(Option<String>, Option<String>)> {
    with_own_head(Path::new(path), || match engine_git::resolve_head_state(path)? {
        (None, None) => Ok((None, engine_git::unborn_branch(path)?)),
        held => Ok(held),
    })
}

pub(super) struct RepositoryJob {
    pub(super) session: Arc<DashboardSession>,
    pub(super) providers: Arc<ProviderEnvironment>,
    pub(super) path: PathBuf,
    pub(super) common: PathBuf,
    pub(super) seen: Seen,
    noted: Noted,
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
            CompanionRepositoryWork::Push { publish, seen } => self.push(publish, seen).await,
            CompanionRepositoryWork::Rewrite { rewrite, stamp } => {
                self.rewrite(rewrite, stamp).await
            }
        }
    }

    pub(super) async fn mutate(
        &self,
        operation: MutationOperation,
        also: impl FnOnce(&str) -> Result<()> + Send + 'static,
    ) -> Result<MutationResult> {
        let seen = self.seen.clone();
        let limit = Some(PHONE_COMMAND_LIMIT);
        self.session
            .mutate_checked(self.path.clone(), operation, limit, move || seen.check(also))
            .await
    }

    fn note(&self, note: CompanionWorkNote) {
        if self.noted.set(CompanionOutcome::Noted { note }).is_err() {
            tracing::debug!(?note, "a second note of one phone action is not kept");
        }
    }

    async fn status(&self) -> Result<RepositoryStatus> {
        self.session.read_status(self.path.clone(), JobLane::Interactive).await
    }

    async fn stage(&self, file: Option<String>, seen: String) -> Result<()> {
        let status = self.status().await?;
        match file {
            Some(key) => {
                let entry = listed_entry(&self.seen.path, &status, &key)?;
                if entry.is_conflicted() {
                    return Err(rejected(CompanionRejection::ConflictedFile));
                }
                let operation = MutationOperation::StageFile { path: entry.path.clone() };
                self.mutate(operation, move |path| same_file(path, &key)).await?;
            }
            None => {
                if status.entries.iter().any(StatusEntry::is_conflicted) {
                    return Err(rejected(CompanionRejection::ConflictedFile));
                }
                let paths = vec![String::new()];
                let operation = MutationOperation::StagePathspec { paths, force: false };
                self.mutate(operation, move |path| same_files(path, &seen)).await?;
            }
        }
        Ok(())
    }

    async fn unstage(&self, file: Option<String>, seen: String) -> Result<()> {
        let status = self.status().await?;
        let chosen: Vec<&StatusEntry> = match &file {
            Some(key) => vec![listed_entry(&self.seen.path, &status, key)?],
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
        self.mutate(operation, move |path| match file {
            Some(key) => same_file(path, &key),
            None => same_files(path, &seen),
        })
        .await?;
        Ok(())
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
            author: engine_git::current_author_signature(identity.name, identity.email)?,
            author_date: None,
            committer_date: None,
            no_verify: false,
        };
        let operation = MutationOperation::CreateCommit { request };
        let committed = self
            .mutate(operation, move |path| {
                let status = engine_git::get_repository_status(path)?;
                if !status.entries.iter().any(is_staged) {
                    return Err(rejected(CompanionRejection::NothingStaged));
                }
                if engine_git::staged_fingerprint(path)? != seen {
                    return Err(rejected(CompanionRejection::StateChanged));
                }
                Ok(())
            })
            .await;
        match committed {
            Ok(_) => Ok(()),
            Err(error @ Error::OperationTimedOut { .. }) => {
                if head_of(&self.seen.path)?.0 == self.seen.head {
                    return Err(error);
                }
                self.note(CompanionWorkNote::HookReported);
                Ok(())
            }
            Err(error) => Err(error),
        }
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
        let request = StashSaveRequest {
            message,
            include_untracked: untracked,
            keep_index: false,
            paths: Vec::new(),
        };
        let operation = MutationOperation::SaveStash { request };
        self.mutate(operation, move |path| same_files(path, &seen)).await?;
        Ok(())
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
        let applied = oid.clone();
        let operation = if pop {
            let request = StashPopRequest { index, oid, reinstate_index: false };
            MutationOperation::PopStash { request }
        } else {
            let request = StashApplyRequest { index, oid, reinstate_index: false };
            MutationOperation::ApplyStash { request }
        };
        self.mutate(operation, move |path| {
            if engine_git::stash_apply_would_conflict(path, &applied)? {
                return Err(rejected(CompanionRejection::StashConflicts));
            }
            Ok(())
        })
        .await?;
        Ok(())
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
            expected_branch: match &self.seen.head {
                Some(_) => self.seen.branch.as_ref().map(|_| self.seen.branch()).transpose()?,
                None => None,
            },
        };
        let operation = MutationOperation::SwitchWithChanges { request };
        let before = changed_files(&self.seen.path)?;
        match self.mutate(operation, |_| Ok(())).await {
            Ok(MutationResult::SwitchWithChanges(outcome)) => {
                if let Some(note) = switch_note(&outcome) {
                    self.note(note);
                }
                Ok(())
            }
            Ok(_) => Ok(()),
            Err(error) => self.interrupted(&before, error),
        }
    }

    pub(super) fn interrupted(&self, before: &[String], error: Error) -> Result<()> {
        if !self.seen.passed() {
            return Err(error);
        }
        if operation_in_progress(&self.seen.path)? {
            return Err(rejected(CompanionRejection::OperationInProgress));
        }
        if changed_files(&self.seen.path)? != before {
            return Err(rejected(CompanionRejection::EndedMidway));
        }
        let moved = head_of(&self.seen.path)?.0 != self.seen.head;
        let timed_out = matches!(error, Error::OperationTimedOut { .. });
        match (moved, timed_out) {
            (true, true) => {
                self.note(CompanionWorkNote::HookReported);
                Ok(())
            }
            (true, false) => Err(rejected(CompanionRejection::RepositoryOutcomeUnknown)),
            (false, true) => Err(rejected(CompanionRejection::EndedMidway)),
            (false, false) => Err(error),
        }
    }

    pub(super) async fn transport(
        &self,
        operation: TransportOperation,
        push: Option<PushCheck>,
    ) -> Result<TransportResult> {
        let seen = self.seen.clone();
        let fetching = matches!(operation, TransportOperation::Fetch { .. });
        let source = session_credentials(&self.session, &self.path, true)?;
        let check = move |phase: TransportCheckpointPhase| {
            if fetching {
                seen.right.require()?;
            } else {
                seen.unchanged()?;
            }
            if let Some(push) = &push {
                push.require(&seen.path)?;
            }
            if phase != TransportCheckpointPhase::BeforeDispatch {
                seen.pass();
            }
            Ok(())
        };
        let settled = self
            .session
            .transport_checked(
                self.path.clone(),
                operation,
                source,
                Arc::new(local_key_vault()),
                Some(PHONE_COMMAND_LIMIT),
                check,
            )
            .await;
        if let Some(warning) = settled.warning {
            tracing::warn!(%warning, "companion transport credentials");
        }
        settled.result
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
        self.transport(TransportOperation::Fetch { request }, None).await?;
        Ok(())
    }

    async fn fetch(&self) -> Result<()> {
        let options = self.session.command_options(self.path.clone()).await?;
        let remotes = self.remotes().await?;
        let remote = default_remote_name(&remotes, options.fetch_remote.as_deref())
            .ok_or_else(|| rejected(CompanionRejection::NoRemote))?;
        self.fetch_request(remote.to_owned(), options.fetch_prune, options.fetch_tags).await
    }

    async fn pull(&self) -> Result<()> {
        let branch = self.seen.branch()?;
        let options = self.session.command_options(self.path.clone()).await?;
        let request = PullRequest {
            target: None,
            expected_branch: Some(branch),
            policy: options.pull_policy,
        };
        let operation = TransportOperation::PullAbortingConflicts { request };
        let before = changed_files(&self.seen.path)?;
        match self.transport(operation, None).await {
            Ok(TransportResult::Pull(outcome)) => pulled(outcome.status, outcome.refusal_reason),
            Ok(_) => Ok(()),
            Err(error) => match self.interrupted(&before, error) {
                Err(error) if self.seen.passed() => {
                    let otherwise = if before.is_empty() && self.seen.signs_commits()? {
                        CompanionRejection::SigningFailed
                    } else {
                        CompanionRejection::HostRefused
                    };
                    Err(refusal(error, otherwise))
                }
                settled => settled,
            },
        }
    }

    async fn push(&self, publish: bool, seen: String) -> Result<()> {
        let branch = self.seen.branch()?;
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
        let (check, target) = push_target(&self.session, &self.path, publish)
            .await
            .map_err(|error| refusal(error, CompanionRejection::NoPushTarget))?;
        if check.seen != seen {
            return Err(rejected(CompanionRejection::StateChanged));
        }
        let request = PushRefspecRequest {
            expected_address_digest: None,
            skip_lfs_push: false,
            expected_local_oid: self.seen.head.clone(),
            expected_remote_oid: None,
            no_verify: false,
            ..target
        };
        let remote_name = request.remote_name.clone();
        let destination = request.destination_branch.clone();
        let operation = TransportOperation::PushRefspec { request };
        self.transport(operation, Some(check)).await?;
        if publish && let Err(error) = self.follow(branch, remote_name, &destination).await {
            tracing::warn!(code = error.code(), "pushed, but the upstream was not set");
            self.note(CompanionWorkNote::PushedWithoutUpstream);
        }
        Ok(())
    }

    async fn follow(&self, branch: String, remote: String, destination: &str) -> Result<()> {
        let name = short_branch(destination);
        let upstream_ref = format!("{REMOTE_BRANCH_PREFIX}{remote}/{name}");
        let branch_name = format!("{LOCAL_BRANCH_PREFIX}{branch}");
        let request =
            shared_types::BranchUpstreamRequest { branch_name, upstream_ref, automatic: false };
        self.mutate(MutationOperation::SetBranchUpstream { request }, |_| Ok(())).await?;
        Ok(())
    }
}

fn switch_note(outcome: &SwitchWithChangesOutcome) -> Option<CompanionWorkNote> {
    let returned = outcome.switch_return.as_ref().map(|returned| returned.status);
    if outcome.stash_left_aside().is_some() || returned == Some(SwitchReturnStatus::Kept) {
        Some(CompanionWorkNote::SwitchedStashKept)
    } else if returned == Some(SwitchReturnStatus::AppliedEntryKept) {
        Some(CompanionWorkNote::SwitchedStashEntryKept)
    } else {
        outcome.post_checkout_warning.as_ref().map(|_| CompanionWorkNote::HookReported)
    }
}

fn pulled(status: PullStatus, reason: Option<PullRefusalReason>) -> Result<()> {
    let refused = match status {
        PullStatus::UpToDate
        | PullStatus::FastForwarded
        | PullStatus::Merged
        | PullStatus::Rebased => return Ok(()),
        PullStatus::Paused | PullStatus::Cancelled => CompanionRejection::RepositoryOutcomeUnknown,
        PullStatus::Refused => match reason {
            Some(PullRefusalReason::MissingUpstream | PullRefusalReason::UpstreamGone) => {
                CompanionRejection::NoUpstream
            }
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

pub(super) fn refusal(error: Error, otherwise: CompanionRejection) -> Error {
    use CompanionRejection as Refused;
    let reason = match error {
        Error::Companion { .. } => return error,
        Error::WorktreeOccupiedByAgent { .. } | Error::RepositoryLeaseBusy { .. } => {
            Refused::RepositoryBusy
        }
        Error::Commit { cause: CommitCause::Other, .. } => Refused::HostRefused,
        Error::OperationTimedOut { .. } => Refused::CommandTimedOut,
        Error::Commit { cause: CommitCause::HookRejected, .. }
        | Error::PushHookRejected { .. }
        | Error::ReferenceTransactionHookRejected { .. } => Refused::HookRefused,
        Error::Signing { .. } => Refused::SigningFailed,
        Error::Authentication { .. }
        | Error::SshKeyRejected { .. }
        | Error::MissingCredential { .. }
        | Error::CredentialHelper { .. }
        | Error::AccountRefused { .. }
        | Error::CredentialStoreUnavailable { .. }
        | Error::CredentialFile { .. } => Refused::SignInNeeded,
        Error::PushRejected { .. } | Error::PushNonFastForward { .. } => Refused::PushRefused,
        Error::RevertFileRefused { reason, .. } => match reason {
            shared_errors::RevertFileRefusal::LocalChanges
            | shared_errors::RevertFileRefusal::StagedChanges
            | shared_errors::RevertFileRefusal::Occupied => Refused::LocalChangesInTheWay,
            _ => Refused::HostRefused,
        },
        Error::AutomaticFetchRefused { .. } | Error::AutomaticFetchAsks { .. } => {
            Refused::RemoteNeedsComputer
        }
        Error::PullConflict { .. } | Error::RebaseConflict { .. } => Refused::PullConflicts,
        Error::StashMutationRefused { reason, .. } => match reason {
            StashMutationRefusal::NoLocalChanges => Refused::NothingToStash,
            StashMutationRefusal::ConflictsOnApply { .. } => Refused::StashConflicts,
            StashMutationRefusal::LocalChangesWouldBeOverwritten { .. } => {
                Refused::LocalChangesInTheWay
            }
            StashMutationRefusal::IndexOutOfRange { .. }
            | StashMutationRefusal::EntryMoved { .. } => Refused::StateChanged,
            StashMutationRefusal::IntentToAddEntry { .. }
            | StashMutationRefusal::MarkedFilesChanged { .. }
            | StashMutationRefusal::UnsavedFilesInUntrackedFolder { .. }
            | StashMutationRefusal::UntrackedFilesReplaced { .. }
            | StashMutationRefusal::UntrackedFilesAlreadyTracked { .. }
            | StashMutationRefusal::RenamedFileChanged { .. }
            | StashMutationRefusal::PathsConflicted { .. }
            | StashMutationRefusal::PathsNotSeparable { .. }
            | StashMutationRefusal::UntrackedNotIncluded { .. } => Refused::StashRefused,
            StashMutationRefusal::FilesChangedWhileSaved { .. } => Refused::StashSavedFilesKept,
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
            SwitchMutationRefusal::StashOperationFailed { .. } => Refused::RepositoryOutcomeUnknown,
        },
        _ => otherwise,
    };
    rejected(reason)
}

pub(super) fn operation_in_progress(path: &str) -> Result<bool> {
    let running = engine_git::in_progress_operations(path)?;
    Ok(running.merging
        || running.rebasing
        || running.cherry_picking
        || running.reverting
        || running.open_sequence.is_some())
}

pub(super) fn changed_files(path: &str) -> Result<Vec<String>> {
    let status = workspace_runtime::status_cache::current_status(path)?;
    let mut changed: Vec<String> = status
        .entries
        .iter()
        .map(|entry| format!("{:?}{:?}\0{}", entry.index_status, entry.worktree_status, entry.path))
        .collect();
    changed.sort_unstable();
    Ok(changed)
}

fn file_stamp(root: &str, path: &str) -> Result<String> {
    let file = Path::new(root).join(path);
    let unreadable = |error: std::io::Error| Error::Repo {
        operation: COMPANION_OPERATION,
        path: Some(file.clone()),
        detail: error.to_string(),
    };
    match std::fs::symlink_metadata(&file) {
        Ok(held) => Ok(format!("{} {:?}", held.len(), held.modified().map_err(unreadable)?)),
        Err(error) if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {
            Ok(String::new())
        }
        Err(error) => Err(unreadable(error)),
    }
}

pub(super) fn file_key(root: &str, entry: &StatusEntry) -> Result<String> {
    let state = format!(
        "{:?}{:?}\0{}\0{}",
        entry.index_status,
        entry.worktree_status,
        entry.path,
        file_stamp(root, &entry.path)?
    );
    Ok(encode_hex(&digest(state.as_bytes())))
}

pub(super) fn list_id(root: &str, status: &RepositoryStatus) -> Result<String> {
    let mut keys =
        status.entries.iter().map(|entry| file_key(root, entry)).collect::<Result<Vec<_>>>()?;
    keys.sort_unstable();
    Ok(encode_hex(&digest(keys.concat().as_bytes())))
}

fn same_files(path: &str, seen: &str) -> Result<()> {
    if list_id(path, &engine_git::get_repository_status(path)?)? != seen {
        return Err(rejected(CompanionRejection::StateChanged));
    }
    Ok(())
}

fn same_file(path: &str, key: &str) -> Result<()> {
    listed_entry(path, &engine_git::get_repository_status(path)?, key).map(drop)
}

pub(super) fn listed_entry<'a>(
    root: &str,
    status: &'a RepositoryStatus,
    key: &str,
) -> Result<&'a StatusEntry> {
    for entry in &status.entries {
        if file_key(root, entry)? == key {
            return Ok(entry);
        }
    }
    Err(rejected(CompanionRejection::StateChanged))
}

fn work_file(root: &str, entry: &StatusEntry) -> Result<CompanionWorkFile> {
    Ok(CompanionWorkFile {
        key: file_key(root, entry)?,
        path: shown_path(&entry.path),
        staged: is_staged(entry),
        unstaged: is_unstaged(entry),
        untracked: matches!(entry.worktree_status, WorkingTreeStatus::Untracked),
        conflicted: entry.is_conflicted(),
    })
}

impl RepositoryReader {
    pub(super) async fn workspace(
        &self,
        may_change: bool,
        may_sync: bool,
        may_rewrite: bool,
        may_overwrite: bool,
    ) -> Result<CompanionReply> {
        let path = self.repository.path.clone();
        let local = path
            .to_str()
            .ok_or_else(|| rejected(CompanionRejection::RepositoryUnknown))?
            .to_owned();
        let (status, branches) = tokio::try_join!(
            self.session.read_status(path.clone(), JobLane::Interactive),
            self.session.read(path.clone(), ReadOperation::Branches {}),
        )?;
        let listed: Vec<StatusEntry> = status
            .entries
            .iter()
            .filter(|entry| entry.is_conflicted() || is_staged(entry) || is_unstaged(entry))
            .cloned()
            .collect();
        let count = listed.len() as u64;
        let ((head, branch), staged_seen, running, files_seen, files) =
            run_blocking(COMPANION_OPERATION, move || {
                let mut remaining = MAX_STATUS_PATH_BYTES;
                let mut files = Vec::new();
                for entry in listed.iter().take(MAX_WORK_FILES) {
                    let file = work_file(&local, entry)?;
                    if !take_budget(&mut remaining, file.path.len()) {
                        break;
                    }
                    files.push(file);
                }
                Ok((
                    head_of(&local)?,
                    engine_git::staged_fingerprint(&local)?,
                    operation_in_progress(&local)?,
                    list_id(&local, &status)?,
                    files,
                ))
            })
            .await?;
        let tracked = branches.into_branches()?.into_iter().find(|held| {
            matches!(held.kind, RefKind::LocalBranch) && Some(&held.name) == branch.as_ref()
        });
        let upstream = tracked.as_ref().and_then(|held| held.upstream.as_deref()).map(text);
        let diverged = tracked.filter(|held| held.upstream.is_some());
        let push_target = match &head {
            Some(_) if branch.is_some() => {
                match push_target(&self.session, &path, diverged.is_none()).await {
                    Ok((check, target)) => Some(shown_target(&check, &target)),
                    Err(error) => {
                        tracing::debug!(code = error.code(), "no push target for the phone");
                        None
                    }
                }
            }
            _ => None,
        };
        let blocker = if running {
            Some(CompanionWorkBlocker::OperationInProgress)
        } else {
            branch.is_none().then_some(CompanionWorkBlocker::DetachedHead)
        };
        Ok(CompanionReply::Workspace {
            workspace: CompanionWorkspace {
                head,
                branch: branch.as_deref().map(text),
                upstream,
                push_target,
                ahead: diverged.as_ref().map(|held| held.ahead),
                behind: diverged.as_ref().map(|held| held.behind),
                files,
                count,
                files_seen,
                staged_seen,
                blocker,
                may_change,
                may_sync,
                may_rewrite,
                may_overwrite,
            },
        })
    }
}

impl CompanionHost {
    pub(super) async fn change_repository(
        &self,
        write: CompanionRepositoryWrite,
        right: Right,
        noted: Noted,
    ) -> Result<Work> {
        let repository = self.repository(&write.repository)?;
        let (path, common) = (repository.path, repository.common);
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
        let job = RepositoryJob {
            session: Arc::clone(&self.session),
            providers: Arc::clone(&self.providers),
            path,
            common,
            seen,
            noted,
        };
        Ok(Box::pin(async move {
            let seen = job.seen.clone();
            job.run(write.work).await.map_err(|error| seen.refusal(error))
        }))
    }
}
