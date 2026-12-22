use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use futures_util::future::BoxFuture;
use providers::companion_iroh::{CompanionAdmission, CompanionService};
use qrcodegen::{QrCode, QrCodeEcc};
use sha2::{Digest, Sha256};
use shared_errors::{CompanionRejection, Error, Result};
use shared_types::agent_runtime::{AgentRun, AgentRunId, AgentRunStep, RunState};
use shared_types::companion::{
    CompanionApproval, CompanionCapability, CompanionDevice, CompanionFile, CompanionReply,
    CompanionRepository, CompanionRequest, CompanionRun, CompanionRunStep, CompanionStatus,
    CompanionWorktree, MAX_COMPANION_TEXT_CHARACTERS, PairingLink,
};
use shared_types::flow::{FlowExecution, FlowExecutionState};
use shared_types::text_safety::bounded_line;
use shared_types::{RepositoryStatus, Worktree};
use team_docs::{DeviceId, encode_hex};
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;
use workspace_runtime::agent_history::AgentHistoryService;
use workspace_runtime::agent_runs::RunServices;
use workspace_runtime::app_data::app_data_dir;
use workspace_runtime::blocking::run_blocking;
use workspace_runtime::dashboard_session::DashboardSession;
use workspace_runtime::flow_service::{self, FlowService};
use workspace_runtime::jobs::JobLane;
use workspace_runtime::multiplan::now_ms;
use workspace_runtime::reads::ReadOperation;
use workspace_runtime::repository_scope::GrantSource;

use crate::flow_start::{installed_check_guest, live_flow_runner};

const COMPANION_OPERATION: &str = "companion";
const HOST_NAME_PREFIX: &str = "GitVane ";
const PAIRING_SECRET_BYTES: usize = 32;
const PAIRING_LIFETIME: Duration = Duration::from_secs(120);
const MAX_PAIRING_ADDRESSES: usize = 4;
const MAX_STATUS_PATH_BYTES: usize = 64 * 1024;
const MAX_WORKTREES: usize = 100;
const MAX_APPROVALS: usize = 50;
const RUN_PAGE: u32 = 50;
const STEP_PAGE: u32 = 100;
const WATCH_INTERVAL: Duration = Duration::from_secs(1);
const ACTION_SETTLE: Duration = Duration::from_secs(5);
const OFFER_LOCK_POISONED: &str = "companion pairing lock is poisoned";
const SESSION_ENDED: &str = "companion session ended";

pub type RunServicesSource = Arc<dyn Fn() -> Result<Arc<RunServices>> + Send + Sync>;

struct PairingOffer {
    link: PairingLink,
    secret: [u8; 32],
    expires: Instant,
}

impl PairingOffer {
    fn open(&self) -> bool {
        Instant::now() < self.expires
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
    offer: Mutex<Option<PairingOffer>>,
    paired: watch::Sender<()>,
}

impl CompanionHost {
    pub fn new(session: Arc<DashboardSession>, runs: RunServicesSource) -> Self {
        Self { session, runs, offer: Mutex::new(None), paired: watch::Sender::new(()) }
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
        *self.offer()? = Some(PairingOffer {
            link: link.clone(),
            secret: digest(secret.as_bytes()),
            expires: Instant::now() + PAIRING_LIFETIME,
        });
        Ok(link)
    }

    pub fn pairing(&self) -> Result<Option<PairingLink>> {
        Ok(self.offer()?.as_ref().filter(|offer| offer.open()).map(|offer| offer.link.clone()))
    }

    pub async fn pairing_settled(&self) -> Result<()> {
        let mut paired = self.paired.subscribe();
        let expires = self.offer()?.as_ref().map(|offer| offer.expires);
        if let Some(expires) = expires {
            tokio::select! {
                _ = paired.changed() => {}
                () = tokio::time::sleep_until(expires) => {}
            }
        }
        Ok(())
    }

    fn offer(&self) -> Result<MutexGuard<'_, Option<PairingOffer>>> {
        self.offer.lock().map_err(|_| Error::Ipc { detail: OFFER_LOCK_POISONED.to_owned() })
    }

    async fn pair(&self, device: DeviceId, secret: &str, name: &str) -> Result<CompanionReply> {
        let name = bounded_line(name, MAX_COMPANION_TEXT_CHARACTERS);
        if name.is_empty() {
            return Err(rejected(CompanionRejection::MalformedRequest));
        }
        let secret = digest(secret.as_bytes());
        let taken = self.offer()?.take_if(|offer| offer.open() && offer.secret == secret);
        let offer = taken.ok_or_else(|| rejected(CompanionRejection::PairingRefused))?;
        let store = self.session.store();
        let paired = run_blocking(COMPANION_OPERATION, move || {
            store::pair_companion_device(&store, &device.to_hex(), &name, now_ms()?)
        })
        .await?;
        self.paired.send_replace(());
        tracing::info!(device = %device.fingerprint(), "companion device paired");
        Ok(CompanionReply::Paired { host: offer.link.host, capabilities: paired.capabilities })
    }

    fn require(&self, device: &DeviceId, capability: Option<CompanionCapability>) -> Result<()> {
        let paired = store::companion_device(&self.session.store(), &device.to_hex())?
            .ok_or_else(|| rejected(CompanionRejection::NotPaired))?;
        match capability {
            Some(capability) if !paired.capabilities.contains(&capability) => {
                Err(rejected(CompanionRejection::CapabilityMissing))
            }
            _ => Ok(()),
        }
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
        let status = self.session.read_status(path, JobLane::Interactive).await?;
        Ok(CompanionReply::Status { status: status_summary(status) })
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
        self.require_run(run_id).await?;
        let history = AgentHistoryService::new(self.session.store(), app_data_dir()?);
        let (mut shown, mut after) = (None, None);
        loop {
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
            if detail.next_step_sequence.is_some() {
                continue;
            }
            if is_terminal(detail.run.state) {
                return match history.run_output_text(run_id).await? {
                    Some(text) => deliver(replies, CompanionReply::Output { text }).await,
                    None => Ok(()),
                };
            }
            tokio::time::sleep(WATCH_INTERVAL).await;
        }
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
            let paired = self.pair(device, secret, name).await?;
            return deliver(&replies, paired).await;
        }
        let action = match &request {
            CompanionRequest::Decide { .. } => Some(CompanionCapability::DecideApprovals),
            CompanionRequest::CancelRun { .. } => Some(CompanionCapability::CancelRuns),
            _ => None,
        };
        self.require(&device, action)?;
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
        Ok(match self.pairing()? {
            Some(_) => CompanionAdmission::Pairing,
            None => CompanionAdmission::Refused,
        })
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

fn status_summary(status: RepositoryStatus) -> CompanionStatus {
    let changed = status.entries.len();
    let conflicted = status.entries.iter().filter(|entry| entry.is_conflicted()).count();
    let mut remaining = MAX_STATUS_PATH_BYTES;
    let files = status
        .entries
        .into_iter()
        .map_while(|entry| {
            remaining = remaining.checked_sub(entry.path.len())?;
            Some(CompanionFile { conflicted: entry.is_conflicted(), path: entry.path })
        })
        .collect();
    CompanionStatus {
        branch: status.head.as_deref().map(text),
        head: status.head_sha,
        changed,
        conflicted,
        files,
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
