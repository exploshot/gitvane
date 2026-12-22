use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use futures_util::future::BoxFuture;
use providers::companion_iroh::{CompanionAdmission, CompanionService};
use providers_remote::HostPaths;
use qrcodegen::{QrCode, QrCodeEcc};
use sha2::{Digest, Sha256};
use shared_errors::{CompanionRejection, Error, Result};
use shared_types::agent_runtime::{AgentRun, AgentRunId, AgentRunStep, RunState};
use shared_types::companion::{
    CompanionApproval, CompanionCapability, CompanionDevice, CompanionFile, CompanionReply,
    CompanionRepository, CompanionRequest, CompanionReview, CompanionReviewComment,
    CompanionReviewFile, CompanionReviewSummary, CompanionRun, CompanionRunStep, CompanionStatus,
    CompanionWorktree, MAX_COMPANION_TEXT_CHARACTERS, PairingLink,
};
use shared_types::flow::{FlowExecution, FlowExecutionState};
use shared_types::provider::{ProviderChangedFile, ProviderReviewComment};
use shared_types::pull_request_snapshot::PullRequestSnapshotKey;
use shared_types::text_safety::{bounded_line, bounded_passage};
use shared_types::{BranchRef, RepositoryStatus, StatusEntry, WorkingTreeStatus, Worktree};
use team_docs::{DeviceId, encode_hex};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::Instant;
use workspace_runtime::agent_history::AgentHistoryService;
use workspace_runtime::agent_runs::RunServices;
use workspace_runtime::app_data::app_data_dir;
use workspace_runtime::blocking::run_blocking;
use workspace_runtime::dashboard::summarize;
use workspace_runtime::dashboard_session::DashboardSession;
use workspace_runtime::flow_service::{self, FlowService};
use workspace_runtime::jobs::JobLane;
use workspace_runtime::multiplan::now_ms;
use workspace_runtime::reads::ReadOperation;
use workspace_runtime::repository_scope::GrantSource;

use crate::flow_start::{installed_check_guest, live_flow_runner};
use crate::pull_requests::map_store_pr_state_to_filter;
use crate::repository_pull_requests::{RepositorySource, stored_repository};

const COMPANION_OPERATION: &str = "companion";
const HOST_NAME_PREFIX: &str = "GitVane ";
const PAIRING_SECRET_BYTES: usize = 32;
const PAIRING_LIFETIME: Duration = Duration::from_secs(120);
const MAX_PAIRING_ADDRESSES: usize = 4;
const MAX_STATUS_PATH_BYTES: usize = 64 * 1024;
const MAX_REVIEWS: usize = 50;
const MAX_REVIEW_FILES: usize = 300;
const MAX_REVIEW_COMMENTS: usize = 200;
const MAX_REVIEW_FILE_BYTES: usize = 64 * 1024;
const MAX_REVIEW_COMMENT_BYTES: usize = 96 * 1024;
const MAX_REVIEW_PATH_CHARACTERS: usize = 1024;
const MAX_COMMENT_CHARACTERS: usize = 4000;
const GIT_DIRECTORY: &str = ".git";
const MAX_WORKTREES: usize = 100;
const MAX_APPROVALS: usize = 50;
const RUN_PAGE: u32 = 50;
const STEP_PAGE: u32 = 100;
const WATCH_INTERVAL: Duration = Duration::from_secs(1);
const ACTIVITY_INTERVAL_MS: i64 = 60_000;
const ACTION_SETTLE: Duration = Duration::from_secs(5);
const SESSION_ENDED: &str = "companion session ended";

pub type RunServicesSource = Arc<dyn Fn() -> Result<Arc<RunServices>> + Send + Sync>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PairingStage {
    Scan(PairingLink),
    Confirm(CompanionDevice),
}

struct Pairing {
    stage: PairingStage,
    secret: [u8; 32],
    expires: Instant,
    confirm: Option<oneshot::Sender<BTreeSet<CompanionCapability>>>,
}

impl Pairing {
    fn open(&self) -> bool {
        Instant::now() < self.expires
    }

    fn waits_for(&self, device: &str) -> bool {
        self.open() && matches!(&self.stage, PairingStage::Confirm(phone) if phone.id == device)
    }
}

struct OpenRepository {
    id: String,
    path: PathBuf,
    common: PathBuf,
}

pub struct CompanionHost {
    session: Arc<DashboardSession>,
    runs: RunServicesSource,
    pairing: watch::Sender<Option<Pairing>>,
}

impl CompanionHost {
    pub fn new(session: Arc<DashboardSession>, runs: RunServicesSource) -> Self {
        Self { session, runs, pairing: watch::Sender::new(None) }
    }

    pub fn open_pairing(
        &self,
        host: &DeviceId,
        relay: Option<String>,
        addresses: Vec<SocketAddr>,
    ) -> Result<PairingLink> {
        let addresses = addresses
            .into_iter()
            .filter(|address| !address.ip().is_loopback())
            .take(MAX_PAIRING_ADDRESSES)
            .collect::<Vec<_>>();
        if relay.is_none() && addresses.is_empty() {
            return Err(rejected(CompanionRejection::NoAddress));
        }
        let mut secret = [0; PAIRING_SECRET_BYTES];
        getrandom::fill(&mut secret).map_err(|_| rejected(CompanionRejection::CodeUnavailable))?;
        let secret = encode_hex(&secret);
        let link = PairingLink {
            node: host.to_hex(),
            host: format!("{HOST_NAME_PREFIX}{}", host.fingerprint()),
            relay,
            addresses,
            secret: secret.clone(),
        };
        self.pairing.send_replace(Some(Pairing {
            stage: PairingStage::Scan(link.clone()),
            secret: digest(secret.as_bytes()),
            expires: Instant::now() + PAIRING_LIFETIME,
            confirm: None,
        }));
        Ok(link)
    }

    pub fn pairing(&self) -> Option<PairingStage> {
        self.pairing.borrow().as_ref().filter(|held| held.open()).map(|held| held.stage.clone())
    }

    pub async fn next_pairing(&self, seen: Option<&PairingStage>) -> Option<PairingStage> {
        let mut changes = self.pairing.subscribe();
        loop {
            let held = changes
                .borrow_and_update()
                .as_ref()
                .filter(|held| held.open())
                .map(|held| (held.expires, held.stage.clone()));
            let (expires, stage) = held?;
            if Some(&stage) != seen {
                return Some(stage);
            }
            tokio::select! {
                _ = changes.changed() => {}
                () = tokio::time::sleep_until(expires) => return None,
            }
        }
    }

    pub async fn confirm_pairing(&self, device: &str) -> Result<CompanionDevice> {
        let (phone, confirm) = self.take_waiting(device)?;
        if confirm.is_closed() {
            return Err(rejected(CompanionRejection::PairingRefused));
        }
        let store = self.session.store();
        let paired =
            run_blocking(COMPANION_OPERATION, move || store::pair_companion_device(&store, &phone))
                .await?;
        tracing::info!(device = %paired.fingerprint, "companion device paired");
        if confirm.send(paired.capabilities.clone()).is_err() {
            tracing::debug!(device = %paired.fingerprint, "companion left before it was confirmed");
        }
        Ok(paired)
    }

    pub fn decline_pairing(&self, device: &str) -> Result<()> {
        self.take_waiting(device).map(drop)
    }

    fn take_waiting(
        &self,
        device: &str,
    ) -> Result<(CompanionDevice, oneshot::Sender<BTreeSet<CompanionCapability>>)> {
        let mut taken = None;
        self.pairing.send_if_modified(|held| {
            let waits = held.as_ref().is_some_and(|held| held.waits_for(device));
            if waits {
                taken = held.take();
            }
            waits
        });
        match taken {
            Some(Pairing {
                stage: PairingStage::Confirm(phone), confirm: Some(confirm), ..
            }) => Ok((phone, confirm)),
            _ => Err(rejected(CompanionRejection::PairingRefused)),
        }
    }

    fn take_offer(
        &self,
        secret: [u8; 32],
        phone: CompanionDevice,
        confirm: oneshot::Sender<BTreeSet<CompanionCapability>>,
    ) -> Option<(Instant, String)> {
        let mut taken = None;
        self.pairing.send_if_modified(|held| {
            let Some(held) = held.as_mut().filter(|held| held.open() && held.secret == secret)
            else {
                return false;
            };
            let PairingStage::Scan(link) = &held.stage else {
                return false;
            };
            taken = Some((held.expires, link.host.clone()));
            held.stage = PairingStage::Confirm(phone);
            held.confirm = Some(confirm);
            true
        });
        taken
    }

    async fn pair(
        &self,
        device: DeviceId,
        secret: &str,
        name: &str,
        replies: &mpsc::Sender<CompanionReply>,
    ) -> Result<()> {
        let name = text(name);
        if name.is_empty() {
            return Err(rejected(CompanionRejection::MalformedRequest));
        }
        let now = now_ms()?;
        let phone = CompanionDevice {
            id: device.to_hex(),
            fingerprint: device.fingerprint(),
            name,
            paired_at_ms: now,
            last_active_ms: Some(now),
            capabilities: BTreeSet::new(),
        };
        let refused = || rejected(CompanionRejection::PairingRefused);
        let (confirm, confirmed) = oneshot::channel();
        let (expires, host) =
            self.take_offer(digest(secret.as_bytes()), phone, confirm).ok_or_else(refused)?;
        deliver(replies, CompanionReply::Waiting).await?;
        let capabilities = tokio::time::timeout_at(expires, confirmed)
            .await
            .map_err(|_| refused())?
            .map_err(|_| refused())?;
        deliver(replies, CompanionReply::Paired { host, capabilities }).await
    }

    fn require(
        &self,
        device: &DeviceId,
        capability: Option<CompanionCapability>,
    ) -> Result<CompanionDevice> {
        let paired = store::companion_device(&self.session.store(), &device.to_hex())?
            .ok_or_else(|| rejected(CompanionRejection::NotPaired))?;
        match capability {
            Some(capability) if !paired.capabilities.contains(&capability) => {
                Err(rejected(CompanionRejection::CapabilityMissing))
            }
            _ => Ok(paired),
        }
    }

    async fn record_activity(&self, phone: CompanionDevice) -> Result<()> {
        let now = now_ms()?;
        if phone.last_active_ms.is_some_and(|at| now.saturating_sub(at) < ACTIVITY_INTERVAL_MS) {
            return Ok(());
        }
        let store = self.session.store();
        run_blocking(COMPANION_OPERATION, move || {
            store::record_companion_activity(&store, &phone.id, now)
        })
        .await
    }

    fn repositories(&self) -> Result<Vec<OpenRepository>> {
        let scope = self.session.repository_scope();
        let mut open = BTreeMap::new();
        for (_, entry) in scope.list()? {
            if entry.granted == GrantSource::LinkedWorktree || entry.endpoint.local_path().is_none()
            {
                continue;
            }
            if let Some(common) = scope.granted_common_for_path(&entry.canonical)? {
                open.insert(common, entry.canonical);
            }
        }
        Ok(open
            .into_iter()
            .map(|(common, path)| OpenRepository { id: repository_id(&common), path, common })
            .collect())
    }

    fn repository(&self, id: &str) -> Result<OpenRepository> {
        self.repositories()?
            .into_iter()
            .find(|repository| repository.id == id)
            .ok_or_else(|| rejected(CompanionRejection::RepositoryUnknown))
    }

    async fn status(&self, repository: &str) -> Result<CompanionReply> {
        let path = self.repository(repository)?.path;
        let (status, branches) = tokio::try_join!(
            self.session.read_status(path.clone(), JobLane::Interactive),
            self.session.read(path, ReadOperation::Branches {}),
        )?;
        Ok(CompanionReply::Status { status: status_summary(status, &branches.into_branches()?) })
    }

    async fn worktrees(&self, repository: &str) -> Result<CompanionReply> {
        let path = self.repository(repository)?.path;
        let listed = self.session.read(path, ReadOperation::Worktrees {}).await?;
        let worktrees = listed
            .into_list_worktrees()?
            .into_iter()
            .take(MAX_WORKTREES)
            .map(|worktree| worktree_summary(&worktree))
            .collect();
        Ok(CompanionReply::Worktrees { worktrees })
    }

    async fn runs(&self, repository: &str) -> Result<CompanionReply> {
        let common = self.repository(repository)?.common;
        let id = common.to_str().ok_or_else(|| rejected(CompanionRejection::RepositoryUnknown))?;
        let page = self.session.store().list_agent_runs(id.to_owned(), None, RUN_PAGE).await?;
        Ok(CompanionReply::Runs { runs: page.into_parts().0.iter().map(run_summary).collect() })
    }

    async fn review(
        &self,
        repository: &store::RecordId,
        number: u64,
    ) -> Result<Option<CompanionReview>> {
        let stored =
            i32::try_from(number).map_err(|_| rejected(CompanionRejection::MalformedRequest))?;
        let record = self
            .session
            .store()
            .find_pull_request_by_provider_repository_and_number(repository.clone(), stored)
            .await?;
        Ok(record.map(|record| CompanionReview {
            number,
            title: text(&record.title),
            author: record.author.as_deref().map(text),
            decision: record.shared_review_decision(),
            state: map_store_pr_state_to_filter(record.state),
            updated_at: record.provider_updated_at,
        }))
    }

    async fn reviews(&self, repository: &str) -> Result<CompanionReply> {
        let source = RepositorySource::from(self.repository(repository)?.path);
        let store = self.session.store();
        let mut reviews = Vec::new();
        if let Some(stored) = stored_repository(&store, &source).await? {
            let mut held = store.list_pull_request_snapshots(stored.id.as_str().to_owned()).await?;
            held.sort_by_key(|snapshot| Reverse(snapshot.opened_at));
            for snapshot in held.into_iter().take(MAX_REVIEWS) {
                reviews.extend(self.review(&stored.id, snapshot.key.number).await?);
            }
        }
        Ok(CompanionReply::Reviews { reviews })
    }

    async fn review_summary(&self, repository: &str, number: u64) -> Result<CompanionReply> {
        let unknown = || rejected(CompanionRejection::ReviewUnknown);
        let source = RepositorySource::from(self.repository(repository)?.path);
        let store = self.session.store();
        let stored = stored_repository(&store, &source).await?.ok_or_else(unknown)?;
        let review = self.review(&stored.id, number).await?.ok_or_else(unknown)?;
        let key = PullRequestSnapshotKey {
            provider_repository_id: stored.id.as_str().to_owned(),
            number,
        };
        let head =
            store.read_pull_request_snapshot(key.clone()).await?.ok_or_else(unknown)?.head_oid;
        let files: Vec<ProviderChangedFile> =
            store.read_pull_request_snapshot_bodies(key.clone()).await?;
        let comments: Vec<ProviderReviewComment> =
            store.read_pull_request_snapshot_bodies(key).await?;
        Ok(CompanionReply::ReviewSummary {
            summary: review_summary(review, head, &files, comments),
        })
    }

    async fn approvals(&self) -> Result<CompanionReply> {
        let mut approvals = Vec::new();
        for execution in flow_service::list_live_executions(&self.session.store()).await? {
            if approvals.len() == MAX_APPROVALS {
                break;
            }
            if waits_for_decision(execution.state)
                && let Some(repository) = self.repository_of(&execution)
            {
                approvals.push(approval_summary(execution, repository));
            }
        }
        Ok(CompanionReply::Approvals { approvals })
    }

    fn repository_of(&self, execution: &FlowExecution) -> Option<String> {
        self.session
            .granted_common(Path::new(&execution.package.repository_path))
            .ok()
            .map(|common| repository_id(&common))
    }

    async fn require_run(&self, run_id: AgentRunId) -> Result<()> {
        let record = self.session.store().get_agent_run(run_id).await?;
        self.session
            .repository_scope()
            .require_granted_common_directory(Path::new(&record.run.repository_id))
            .map_err(|_| rejected(CompanionRejection::RepositoryUnknown))
    }

    async fn watch(
        &self,
        run_id: AgentRunId,
        replies: &mpsc::Sender<CompanionReply>,
    ) -> Result<()> {
        let history = AgentHistoryService::new(self.session.store(), app_data_dir()?);
        let services = (self.runs)()
            .inspect_err(|error| {
                tracing::warn!(code = error.code(), "live run output is unavailable");
            })
            .ok();
        let (mut shown, mut after, mut attempt, mut read) = (None, None, None, 0);
        loop {
            self.require_run(run_id).await?;
            let detail = history.detail(run_id, after, None, STEP_PAGE).await?;
            for step in &detail.steps {
                after = Some(step.sequence);
                deliver(replies, CompanionReply::Step { step: step_summary(step) }).await?;
            }
            if shown != Some(detail.run.revision) {
                shown = Some(detail.run.revision);
                let run = run_summary(&detail.run);
                deliver(replies, CompanionReply::Run { run }).await?;
            }
            if attempt.replace(detail.run.attempt) != Some(detail.run.attempt) {
                read = 0;
            }
            if let Some(services) = &services
                && let Some(live) = services.live_output(run_id, read).await?
            {
                read = live.end;
                let text = self.without_host_paths(&detail.run, &live.text)?;
                deliver(replies, CompanionReply::LiveOutput { text }).await?;
            }
            if detail.next_step_sequence.is_some() {
                continue;
            }
            if is_terminal(detail.run.state) {
                return match history.run_output_text(run_id).await? {
                    Some(text) => {
                        let text = self.without_host_paths(&detail.run, &text)?;
                        deliver(replies, CompanionReply::Output { text }).await
                    }
                    None => Ok(()),
                };
            }
            tokio::time::sleep(WATCH_INTERVAL).await;
        }
    }

    fn without_host_paths(&self, run: &AgentRun, text: &str) -> Result<String> {
        let mut roots = Vec::new();
        for repository in self.repositories()? {
            if repository.common.file_name().is_some_and(|name| name == GIT_DIRECTORY) {
                roots.extend(repository.common.parent().map(Path::to_path_buf));
            }
            roots.extend([repository.path, repository.common]);
        }
        let known = roots.iter().filter_map(|root| root.to_str());
        Ok(HostPaths::for_roots(known.chain(run.worktree_path.as_deref()))?.redact(text))
    }

    async fn decide(&self, execution: String, revision: u64, approve: bool) -> Result<()> {
        let store = self.session.store();
        let current = store.get_flow_execution(execution.clone()).await?;
        if self.repository_of(&current).is_none() {
            return Err(rejected(CompanionRejection::RepositoryUnknown));
        }
        if !waits_for_decision(current.state) || current.revision != revision {
            return Err(rejected(CompanionRejection::ApprovalSettled));
        }
        let runner = live_flow_runner(
            (self.runs)()?,
            Arc::clone(&store),
            installed_check_guest()?,
            self.session.repository_scope(),
        );
        let service = FlowService::new(store, runner);
        settle(async move {
            if approve {
                service.approve_remote(execution, revision).await.map(drop)
            } else {
                service.reject_remote(execution, revision).await.map(drop)
            }
        })
        .await
    }

    async fn cancel(&self, run_id: AgentRunId, revision: u64) -> Result<()> {
        self.require_run(run_id).await?;
        let services = (self.runs)()?;
        settle(async move { services.cancel(run_id, revision).await.map(drop) }).await
    }

    async fn reply(
        &self,
        device: DeviceId,
        request: CompanionRequest,
        replies: mpsc::Sender<CompanionReply>,
    ) -> Result<()> {
        if let CompanionRequest::Pair { secret, name } = &request {
            return self.pair(device, secret, name, &replies).await;
        }
        let action = match &request {
            CompanionRequest::Decide { .. } => Some(CompanionCapability::DecideApprovals),
            CompanionRequest::CancelRun { .. } => Some(CompanionCapability::CancelRuns),
            _ => None,
        };
        let phone = self.require(&device, action)?;
        self.record_activity(phone).await?;
        if let Some(action) = action {
            tracing::info!(device = %device.fingerprint(), ?action, "companion action requested");
        }
        let reply = match request {
            CompanionRequest::Pair { .. } => {
                return Err(rejected(CompanionRejection::MalformedRequest));
            }
            CompanionRequest::Repositories => CompanionReply::Repositories {
                repositories: self.repositories()?.iter().map(repository_summary).collect(),
            },
            CompanionRequest::Status { repository } => self.status(&repository).await?,
            CompanionRequest::Worktrees { repository } => self.worktrees(&repository).await?,
            CompanionRequest::Runs { repository } => self.runs(&repository).await?,
            CompanionRequest::Reviews { repository } => self.reviews(&repository).await?,
            CompanionRequest::ReviewSummary { repository, number } => {
                self.review_summary(&repository, number).await?
            }
            CompanionRequest::Approvals => self.approvals().await?,
            CompanionRequest::WatchRun { run_id } => return self.watch(run_id, &replies).await,
            CompanionRequest::Decide { execution, revision, approve } => {
                self.decide(execution, revision, approve).await?;
                CompanionReply::Accepted
            }
            CompanionRequest::CancelRun { run_id, revision } => {
                self.cancel(run_id, revision).await?;
                CompanionReply::Accepted
            }
        };
        deliver(&replies, reply).await
    }
}

impl CompanionService for CompanionHost {
    fn admission(&self, device: &DeviceId) -> Result<CompanionAdmission> {
        if store::companion_device(&self.session.store(), &device.to_hex())?.is_some() {
            return Ok(CompanionAdmission::Paired);
        }
        Ok(match self.pairing() {
            Some(PairingStage::Scan(_)) => CompanionAdmission::Pairing,
            Some(PairingStage::Confirm(_)) | None => CompanionAdmission::Refused,
        })
    }

    fn idle(&self) -> Result<bool> {
        Ok(self.pairing().is_none()
            && store::list_companion_devices(&self.session.store())?.is_empty())
    }

    fn answer(
        &self,
        device: DeviceId,
        request: CompanionRequest,
        replies: mpsc::Sender<CompanionReply>,
    ) -> BoxFuture<'_, Result<()>> {
        Box::pin(self.reply(device, request, replies))
    }
}

pub fn pairing_code(link: &PairingLink) -> Result<Vec<Vec<bool>>> {
    let code = QrCode::encode_text(&link.url()?, QrCodeEcc::Low)
        .map_err(|_| rejected(CompanionRejection::CodeUnavailable))?;
    let side = 0..code.size();
    Ok(side.clone().map(|y| side.clone().map(|x| code.get_module(x, y)).collect()).collect())
}

pub fn allow_companion(
    store: &store::SqlStore,
    device: &str,
    capability: CompanionCapability,
    allowed: bool,
) -> Result<CompanionDevice> {
    let device = DeviceId::from_hex(device)?.to_hex();
    store::set_companion_capability(store, &device, capability, allowed)
}

pub fn revoke_companion(store: &store::SqlStore, device: &str) -> Result<()> {
    if store::revoke_companion_device(store, &DeviceId::from_hex(device)?.to_hex())? {
        return Ok(());
    }
    Err(rejected(CompanionRejection::NotPaired))
}

async fn deliver(replies: &mpsc::Sender<CompanionReply>, reply: CompanionReply) -> Result<()> {
    replies.send(reply).await.map_err(|_| Error::Ipc { detail: SESSION_ENDED.to_owned() })
}

async fn settle(work: impl Future<Output = Result<()>> + Send + 'static) -> Result<()> {
    let action = tokio::spawn(async move {
        let outcome = work.await;
        if let Err(error) = &outcome {
            tracing::warn!(code = error.code(), "companion action failed");
        }
        outcome
    });
    match tokio::time::timeout(ACTION_SETTLE, action).await {
        Ok(Ok(outcome)) => outcome,
        Ok(Err(error)) => Err(Error::Ipc { detail: error.to_string() }),
        Err(_) => Ok(()),
    }
}

fn rejected(reason: CompanionRejection) -> Error {
    Error::Companion { reason }
}

fn digest(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

fn repository_id(common: &Path) -> String {
    encode_hex(&digest(common.as_os_str().as_encoded_bytes()))
}

fn text(value: &str) -> String {
    bounded_line(value, MAX_COMPANION_TEXT_CHARACTERS)
}

fn file_name(path: &Path) -> String {
    path.file_name().map_or_else(String::new, |name| text(&name.to_string_lossy()))
}

fn is_terminal(state: RunState) -> bool {
    matches!(
        state,
        RunState::Completed | RunState::Failed | RunState::Cancelled | RunState::RecoveryBlocked
    )
}

fn waits_for_decision(state: FlowExecutionState) -> bool {
    matches!(
        state,
        FlowExecutionState::WaitingReview
            | FlowExecutionState::WaitingDelivery
            | FlowExecutionState::WaitingGateRetry
    )
}

fn repository_summary(repository: &OpenRepository) -> CompanionRepository {
    CompanionRepository { id: repository.id.clone(), name: file_name(&repository.path) }
}

fn is_staged(entry: &StatusEntry) -> bool {
    use WorkingTreeStatus::{Ignored, Unmodified, Untracked};
    !entry.is_conflicted() && !matches!(entry.index_status, Unmodified | Ignored | Untracked)
}

fn is_unstaged(entry: &StatusEntry) -> bool {
    use WorkingTreeStatus::{Ignored, Unmodified};
    !entry.is_conflicted() && !matches!(entry.worktree_status, Unmodified | Ignored)
}

fn status_summary(status: RepositoryStatus, branches: &[BranchRef]) -> CompanionStatus {
    let summary = summarize(&status, Some(branches), None);
    let staged = status.entries.iter().filter(|entry| is_staged(entry)).count();
    let unstaged = status.entries.iter().filter(|entry| is_unstaged(entry)).count();
    let mut remaining = MAX_STATUS_PATH_BYTES;
    let files = status
        .entries
        .into_iter()
        .map(|entry| CompanionFile {
            conflicted: entry.is_conflicted(),
            staged: is_staged(&entry),
            unstaged: is_unstaged(&entry),
            path: entry.path,
        })
        .filter(|file| file.conflicted || file.staged || file.unstaged)
        .take_while(|file| take_budget(&mut remaining, file.path.len()))
        .collect();
    CompanionStatus {
        branch: status.head.as_deref().map(text),
        head: status.head_sha,
        ahead: summary.ahead,
        behind: summary.behind,
        changed: summary.dirty,
        conflicted: summary.conflicts,
        staged,
        unstaged,
        files,
    }
}

fn take_budget(remaining: &mut usize, wanted: usize) -> bool {
    match remaining.checked_sub(wanted) {
        Some(left) => {
            *remaining = left;
            true
        }
        None => false,
    }
}

fn review_summary(
    review: CompanionReview,
    head: String,
    files: &[ProviderChangedFile],
    mut comments: Vec<ProviderReviewComment>,
) -> CompanionReviewSummary {
    let path = |path: &str| bounded_line(path, MAX_REVIEW_PATH_CHARACTERS);
    let (mut file_bytes, mut comment_bytes) = (MAX_REVIEW_FILE_BYTES, MAX_REVIEW_COMMENT_BYTES);
    comments.retain(|comment| !comment.body.trim().is_empty());
    comments.sort_by(|left, right| left.created_at.cmp(&right.created_at));
    CompanionReviewSummary {
        review,
        head,
        file_count: files.len(),
        files: files
            .iter()
            .take(MAX_REVIEW_FILES)
            .map(|file| CompanionReviewFile {
                path: path(&file.path),
                kind: file.kind,
                additions: file.additions,
                deletions: file.deletions,
            })
            .take_while(|file| take_budget(&mut file_bytes, file.path.len()))
            .collect(),
        comment_count: comments.len(),
        comments: comments
            .iter()
            .take(MAX_REVIEW_COMMENTS)
            .map(|comment| CompanionReviewComment {
                author: text(&comment.author.login),
                body: bounded_passage(&comment.body, MAX_COMMENT_CHARACTERS),
                path: comment.path.as_deref().map(path),
                line: comment.line,
                thread: comment.thread_id.as_deref().map(text),
                resolved: comment.resolved,
                created_at: text(&comment.created_at),
            })
            .take_while(|comment| {
                let path = comment.path.as_ref().map_or(0, String::len);
                take_budget(&mut comment_bytes, comment.body.len() + path)
            })
            .collect(),
    }
}

fn worktree_summary(worktree: &Worktree) -> CompanionWorktree {
    CompanionWorktree {
        name: file_name(Path::new(&worktree.path)),
        branch: worktree.branch_name.as_deref().map(text),
        locked: worktree.locked,
        current: worktree.is_current,
    }
}

fn run_summary(run: &AgentRun) -> CompanionRun {
    CompanionRun {
        id: run.run_id,
        title: run.display_name.as_deref().map(text),
        kind: run.kind,
        state: run.state,
        revision: run.revision,
        created_at_ms: run.created_at_ms,
        updated_at_ms: run.updated_at_ms,
    }
}

fn step_summary(step: &AgentRunStep) -> CompanionRunStep {
    CompanionRunStep {
        sequence: step.sequence,
        kind: step.kind,
        state: step.state,
        started_at_ms: step.started_at_ms,
        finished_at_ms: step.finished_at_ms,
    }
}

fn approval_summary(execution: FlowExecution, repository: String) -> CompanionApproval {
    CompanionApproval {
        revision: execution.revision,
        state: execution.state,
        repository,
        flow: text(&execution.definition.name),
        title: text(&execution.package.title),
        target_branch: text(&execution.package.target_branch),
        updated_at_ms: execution.updated_at_ms,
        execution: execution.id,
    }
}
