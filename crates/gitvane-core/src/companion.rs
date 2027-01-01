use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use futures_util::future::BoxFuture;
use providers::companion_iroh::{CompanionAdmission, CompanionService};
use providers::feedback::redact_for_remote;
use providers_remote::HostPaths;
use qrcodegen::{QrCode, QrCodeEcc};
use sha2::{Digest, Sha256};
use shared_errors::{CompanionRejection, Error, Result, RunHostUnavailableReason};
use shared_types::agent_history::{AgentRunLog, AgentRunLogCursor};
use shared_types::agent_runtime::{AgentRun, AgentRunId, AgentRunStep, RunState};
use shared_types::agent_tooling::WaitingToolCall;
use shared_types::companion::{
    COMPANION_AGENT_START_TARGET, COMPANION_FILE_STAGING_TARGET, COMPANION_PROTOCOL,
    CompanionAction, CompanionActionRecord, CompanionAgentWork, CompanionAnchor, CompanionApproval,
    CompanionCapability, CompanionChange, CompanionDevice, CompanionDeviceInfo,
    CompanionDiffContent, CompanionDiffLine, CompanionDiffLineKind, CompanionFile,
    CompanionFileComment, CompanionFileDiff, CompanionIssueChange, CompanionNewPullRequest,
    CompanionOutcome, CompanionReply, CompanionRepository, CompanionRepositoryWork,
    CompanionRequest, CompanionReview, CompanionReviewComment, CompanionReviewFile,
    CompanionReviewSummary, CompanionRewrite, CompanionRun, CompanionRunStep, CompanionRuns,
    CompanionStatus, CompanionToolCall, CompanionWorktree, CompanionWrite,
    MAX_COMPANION_TEXT_CHARACTERS, PairingLink, bounded_host_addresses, pairing_addresses,
    valid_relay_scheme,
};
use shared_types::flow::{FlowExecution, FlowExecutionState};
use shared_types::provider::{ProviderChangedFile, ProviderReviewComment};
use shared_types::pull_request_snapshot::{PullRequestSnapshotKey, PullRequestSnapshotManifest};
use shared_types::text_safety::{bounded_line, bounded_passage, revealed};
use shared_types::{
    BranchRef, DiffFileStatus, DiffHunk, DiffLineOrigin, DiffSide, RepositoryStatus, StatusEntry,
    WorkingTreeStatus, Worktree,
};
use store::AgentRunRecord;
use team_docs::{DeviceId, encode_hex};
use tokio::sync::OnceCell;
use tokio::sync::{Notify, broadcast, mpsc, oneshot, watch};
use tokio::time::Instant;
use workspace_runtime::agent_history::AgentHistoryService;
use workspace_runtime::agent_run_remote::{AgentRunOperation, RunInstruction};
use workspace_runtime::agent_runs::RunServices;
use workspace_runtime::app_data::app_data_dir;
use workspace_runtime::blocking::run_blocking;
use workspace_runtime::dashboard::summarize;
use workspace_runtime::dashboard_session::DashboardSession;
use workspace_runtime::flow_remote::FlowOperation;
use workspace_runtime::flow_service::{self, FlowService};
use workspace_runtime::gitvane_account::AccountRelay;
use workspace_runtime::jobs::JobLane;
use workspace_runtime::multiplan::now_ms;
use workspace_runtime::pull_request_snapshot::{complete_file_at_head, complete_files_at_head};
use workspace_runtime::reads::ReadOperation;
use workspace_runtime::repository_operation::RepositoryOperation;
use workspace_runtime::repository_scope::GrantSource;

use crate::flow_start::{installed_check_guest, live_flow_runner};
use crate::gitvane_account::GitVaneAccountRelay;
use crate::provider_adapter::{Adapter, holds_quick_action};
use crate::provider_environment::ProviderEnvironment;
use crate::provider_patch::parse_provider_patch;
use crate::pull_requests::map_store_pr_state_to_filter;
use crate::repository_pull_requests::{RepositorySource, stored_repository};
use crate::run_host::{self, RunOwner, RunOwners};
use crate::team_document_endpoint::uses_account_relay;
use crate::waiting_tool_calls::{
    HostedToolCall, calls_waiting_here_for_companion, companion_calls_waiting_elsewhere, shown_call,
};

mod agents;
mod inbox;
mod issues;
mod pull_request;
mod refresh;
mod repository;
mod rewrite;
mod work;
mod writing;

pub use agents::flow_starters;

use repository::RepositoryRead;
use writing::comment_rights;

const COMPANION_OPERATION: &str = "companion";
const HOST_NAME_PREFIX: &str = "GitVane ";
const PAIRING_SECRET_BYTES: usize = 32;
const PAIRING_LIFETIME: Duration = Duration::from_secs(120);
const MAX_STATUS_PATH_BYTES: usize = 64 * 1024;
const MAX_STATUS_FILES: usize = 1_000;
const MAX_REVIEWS: usize = 50;
const MAX_REVIEW_FILES: usize = 300;
const MAX_REVIEW_COMMENTS: usize = 200;
const MAX_REVIEW_FILE_BYTES: usize = 96 * 1024;
const MAX_REVIEW_COMMENT_BYTES: usize = 96 * 1024;
const MAX_REVIEW_PATH_CHARACTERS: usize = 1024;
const MAX_COMMENT_CHARACTERS: usize = 4000;
const MAX_DESCRIPTION_CHARACTERS: usize = 4_000;
const CUT_MARK: char = '…';
const MAX_DIFF_REPLY_BYTES: usize = 256 * 1024;
const REPLY_UNENCODABLE: &str = "companion reply could not be encoded";
const MAX_DIFF_LINE_CHARACTERS: usize = 1_000;
const GIT_DIRECTORY: &str = ".git";
const MAX_WORKTREES: usize = 100;
const MAX_APPROVALS: usize = 50;
const RUN_PAGE: u32 = 50;
const STEP_PAGE: u32 = 100;
const WATCH_INTERVAL: Duration = Duration::from_secs(1);
const ACTIVITY_INTERVAL_MS: i64 = 60_000;
const REGISTRATION_INTERVAL: Duration = Duration::from_secs(60);
const UNSUPPORTED_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);
const ACTION_SETTLE: Duration = Duration::from_secs(5);
const ACTION_NOTICES: usize = 32;
const MAX_ACTIONS_SHOWN: usize = 25;
const KEY_BLOCK_START: &str = "-----BEGIN ";
const KEY_BLOCK_END: &str = "-----END ";
const SESSION_ENDED: &str = "companion session ended";

type Work = BoxFuture<'static, Result<()>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FlowStep {
    Approve,
    Reject,
    Resume,
    Stop,
}

impl FlowStep {
    fn operation(self, id: String, expected_revision: u64) -> FlowOperation {
        match self {
            Self::Approve => FlowOperation::Approve { id, expected_revision },
            Self::Reject => FlowOperation::Reject { id, expected_revision },
            Self::Resume => FlowOperation::Resume { id, expected_revision },
            Self::Stop => FlowOperation::Stop { id, expected_revision },
        }
    }
}

pub type RunServicesSource = Arc<dyn Fn() -> Result<Arc<RunServices>> + Send + Sync>;

pub type DeviceRoutesSource = Arc<
    dyn Fn() -> BoxFuture<'static, Result<(DeviceId, Option<String>, Vec<SocketAddr>)>>
        + Send
        + Sync,
>;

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

#[derive(Clone)]
struct Right {
    store: Arc<store::SqlStore>,
    device: String,
    capability: CompanionCapability,
}

impl Right {
    fn require(&self) -> Result<CompanionDevice> {
        let phone = store::companion_device(&self.store, &self.device)?
            .ok_or_else(|| rejected(CompanionRejection::NotPaired))?;
        if phone.capabilities.contains(&self.capability) {
            return Ok(phone);
        }
        Err(rejected(CompanionRejection::CapabilityMissing))
    }
}

struct LiveOutput<'a> {
    services: Option<Arc<RunServices>>,
    owners: &'a RunOwners,
    owner: Option<Arc<RunOwner>>,
}

impl LiveOutput<'_> {
    async fn read(
        &mut self,
        run: &AgentRun,
        after: Option<AgentRunLogCursor>,
        raw: bool,
    ) -> Result<Option<AgentRunLog>> {
        if let Some(services) = &self.services
            && let Some(log) = services.live_log(run.run_id, after)?
            && log.next.attempt == run.attempt
        {
            return Ok(Some(log));
        }
        if !raw
            || !matches!(run.state, RunState::Running | RunState::Pausing | RunState::Cancelling)
        {
            self.owner = None;
            return Ok(None);
        }
        let owner = match self.owner.take() {
            Some(owner) => owner,
            None => self.owners.shared(Path::new(&run.repository_id)).await,
        };
        let log = owner.log(run.run_id, after).await;
        self.owner = Some(owner);
        Ok(log)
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
    providers: Arc<ProviderEnvironment>,
    routes: DeviceRoutesSource,
    pairing: watch::Sender<Option<Pairing>>,
    acted: broadcast::Sender<CompanionActionRecord>,
    owners: RunOwners,
    refreshes: Arc<refresh::Refreshes>,
    history: Arc<repository::HistoryReads>,
    phones_changed: Notify,
    phone_revoked: AtomicBool,
    registration_failure: watch::Sender<Option<Arc<Error>>>,
    serving_since_ms: OnceCell<i64>,
}

type PhoneList = (String, Vec<DeviceId>);

pub struct PhoneRegistration {
    store: Arc<store::SqlStore>,
    account: Arc<GitVaneAccountRelay>,
    accepted: Option<PhoneList>,
    unsupported: Option<(PhoneList, Instant)>,
    removal_due: bool,
    started: bool,
}

impl PhoneRegistration {
    pub fn new(store: Arc<store::SqlStore>, account: Arc<GitVaneAccountRelay>) -> Self {
        Self {
            store,
            account,
            accepted: None,
            unsupported: None,
            removal_due: false,
            started: false,
        }
    }

    pub fn phone_revoked(&mut self) {
        self.removal_due = true;
    }

    pub async fn refresh(&mut self) -> Result<()> {
        let signed_at = now_ms()?;
        let store = Arc::clone(&self.store);
        let (used, mut phones) = run_blocking(COMPANION_OPERATION, move || {
            let paired = store::list_companion_devices(&store)?;
            let phones = paired.iter().map(|phone| DeviceId::from_hex(&phone.id));
            Ok((uses_account_relay(&store)?, phones.collect::<Result<Vec<_>>>()?))
        })
        .await?;
        if !used {
            self.removal_due |= !self.started && !phones.is_empty();
            phones.clear();
        }
        self.started = true;
        if phones.is_empty() && !self.removal_due {
            return Ok(());
        }
        let account = Arc::clone(&self.account);
        let signed_in = run_blocking(COMPANION_OPERATION, move || account.local_status()).await?;
        let Some(computer) = signed_in.device_id else {
            self.accepted = None;
            self.removal_due = false;
            return Ok(());
        };
        let mut wanted = (computer, phones);
        if self.accepted.as_ref() == Some(&wanted) {
            self.removal_due = !wanted.1.is_empty();
            return Ok(());
        }
        let waits = self
            .unsupported
            .as_ref()
            .is_some_and(|(list, until)| *list == wanted && Instant::now() < *until);
        if waits && !self.removal_due {
            return Ok(());
        }
        if !wanted.1.is_empty() {
            match self.account.offers_relay().await {
                Ok(true) => self.removal_due = true,
                Ok(false) => {
                    self.ask_again_later(wanted.clone());
                    if !self.removal_due {
                        return Ok(());
                    }
                    wanted.1.clear();
                }
                Err(error) => {
                    self.removal_due = true;
                    return Err(error);
                }
            }
        }
        if self.account.replace_phones(signed_at, &wanted.1).await? {
            self.removal_due = !wanted.1.is_empty();
            self.accepted = Some(wanted);
        } else {
            self.removal_due = false;
            self.ask_again_later(wanted);
        }
        Ok(())
    }

    fn ask_again_later(&mut self, list: PhoneList) {
        self.unsupported = Some((list, Instant::now() + UNSUPPORTED_INTERVAL));
    }
}

impl CompanionHost {
    pub fn new(
        session: Arc<DashboardSession>,
        runs: RunServicesSource,
        providers: Arc<ProviderEnvironment>,
        routes: DeviceRoutesSource,
    ) -> Self {
        let acted = broadcast::Sender::new(ACTION_NOTICES);
        let pairing = watch::Sender::new(None);
        let owners = RunOwners::default();
        Self {
            session,
            runs,
            providers,
            routes,
            pairing,
            acted,
            owners,
            refreshes: Arc::default(),
            history: Arc::default(),
            phones_changed: Notify::new(),
            phone_revoked: AtomicBool::new(false),
            registration_failure: watch::Sender::new(None),
            serving_since_ms: OnceCell::new(),
        }
    }

    pub async fn watch_repositories(&self) {
        self.session.service().activate().await;
    }

    pub async fn keep_phones_registered(&self, account: Arc<GitVaneAccountRelay>) {
        let mut registration = PhoneRegistration::new(self.session.store(), account);
        loop {
            if self.phone_revoked.swap(false, Ordering::AcqRel) {
                registration.phone_revoked();
            }
            let failure = registration.refresh().await.err();
            if let Some(error) = &failure {
                tracing::info!(code = error.code(), "phones are not registered at the relay yet");
            }
            self.registration_failure.send_replace(failure.map(Arc::new));
            tokio::select! {
                () = self.phones_changed.notified() => {}
                () = tokio::time::sleep(REGISTRATION_INTERVAL) => {}
            }
        }
    }

    pub async fn revoke(&self, device: String) -> Result<()> {
        let store = self.session.store();
        run_blocking(COMPANION_OPERATION, move || revoke_companion(&store, &device)).await?;
        self.phone_revoked.store(true, Ordering::Release);
        self.phones_changed.notify_one();
        Ok(())
    }

    pub fn registration_failure(&self) -> Option<Arc<Error>> {
        self.registration_failure.borrow().clone()
    }

    pub fn acted(&self) -> broadcast::Receiver<CompanionActionRecord> {
        self.acted.subscribe()
    }

    pub fn open_pairing(
        &self,
        host: &DeviceId,
        relay: Option<String>,
        addresses: Vec<SocketAddr>,
    ) -> Result<PairingLink> {
        let relay = relay.filter(|relay| valid_relay_scheme(relay));
        let addresses = pairing_addresses(addresses);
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

    pub fn pairing_remaining(&self) -> Option<Duration> {
        self.pairing
            .borrow()
            .as_ref()
            .filter(|held| held.open())
            .map(|held| held.expires.saturating_duration_since(Instant::now()))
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
        let (phone, confirm) = self.claim_waiting(device)?;
        if confirm.is_closed() {
            self.close_pairing(device);
            return Err(rejected(CompanionRejection::PairingRefused));
        }
        let store = self.session.store();
        let stored =
            run_blocking(COMPANION_OPERATION, move || store::pair_companion_device(&store, &phone))
                .await;
        self.close_pairing(device);
        let paired = stored?;
        self.phones_changed.notify_one();
        tracing::info!(device = %paired.fingerprint, "companion device paired");
        if confirm.send(paired.capabilities.clone()).is_err() {
            tracing::debug!(device = %paired.fingerprint, "companion left before it was confirmed");
        }
        Ok(paired)
    }

    pub fn decline_pairing(&self, device: &str) -> Result<()> {
        self.claim_waiting(device)?;
        self.close_pairing(device);
        Ok(())
    }

    fn claim_waiting(
        &self,
        device: &str,
    ) -> Result<(CompanionDevice, oneshot::Sender<BTreeSet<CompanionCapability>>)> {
        let mut claimed = None;
        self.pairing.send_if_modified(|held| {
            if let Some(held) = held.as_mut().filter(|held| held.waits_for(device))
                && let PairingStage::Confirm(phone) = &held.stage
                && let Some(confirm) = held.confirm.take()
            {
                held.expires = Instant::now() + PAIRING_LIFETIME;
                claimed = Some((phone.clone(), confirm));
            }
            false
        });
        claimed.ok_or_else(|| rejected(CompanionRejection::PairingRefused))
    }

    fn close_pairing(&self, device: &str) {
        self.pairing.send_if_modified(|held| {
            let waits = held.as_ref().is_some_and(|held| held.waits_for(device));
            if waits {
                *held = None;
            }
            waits
        });
    }

    fn withdraw_unclaimed(&self, device: &str) -> bool {
        self.pairing.send_if_modified(|held| {
            let unclaimed = held.as_ref().is_some_and(|held| {
                held.confirm.is_some()
                    && matches!(&held.stage, PairingStage::Confirm(phone) if phone.id == device)
            });
            if unclaimed {
                *held = None;
            }
            unclaimed
        })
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
        let mut confirmed = confirmed;
        let answer = match tokio::time::timeout_at(expires, &mut confirmed).await {
            Ok(answer) => answer,
            Err(_) if self.withdraw_unclaimed(&device.to_hex()) => return Err(refused()),
            Err(_) => confirmed.await,
        };
        let mut capabilities = answer.map_err(|_| refused())?;
        capabilities.retain(|held| CompanionCapability::UNANNOUNCED.contains(held));
        deliver(replies, CompanionReply::Paired { host, capabilities }).await
    }

    fn require(&self, device: &DeviceId) -> Result<CompanionDevice> {
        store::companion_device(&self.session.store(), &device.to_hex())?
            .ok_or_else(|| rejected(CompanionRejection::NotPaired))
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
        let listed = listed.into_list_worktrees()?;
        let count = listed.len();
        let worktrees = listed
            .into_iter()
            .take(MAX_WORKTREES)
            .map(|worktree| worktree_summary(&worktree))
            .collect();
        Ok(CompanionReply::Worktrees { worktrees, count })
    }

    async fn runs(&self, repository: &str) -> Result<CompanionReply> {
        let common = self.repository(repository)?.common;
        let id = common.to_str().ok_or_else(|| rejected(CompanionRejection::RepositoryUnknown))?;
        let page = self.session.store().list_agent_runs(id.to_owned(), None, RUN_PAGE).await?;
        let runs = page.into_parts().0.iter().map(run_summary).collect();
        Ok(CompanionReply::Runs { runs: CompanionRuns { runs, unknown: 0 } })
    }

    async fn pull_request(
        &self,
        repository: &store::RecordId,
        number: u64,
    ) -> Result<Option<store::PullRequestRecord>> {
        let number =
            i32::try_from(number).map_err(|_| rejected(CompanionRejection::MalformedRequest))?;
        self.session
            .store()
            .find_pull_request_by_provider_repository_and_number(repository.clone(), number)
            .await
    }

    async fn review(
        &self,
        repository: &store::RecordId,
        number: u64,
    ) -> Result<Option<(CompanionReview, Option<String>)>> {
        let record = self.pull_request(repository, number).await?;
        Ok(record.map(|record| {
            let review = CompanionReview {
                number,
                title: text(&record.title),
                author: record.author.as_deref().map(text),
                decision: record.shared_review_decision(),
                state: map_store_pr_state_to_filter(record.state),
                updated_at: record.provider_updated_at,
            };
            (review, record.display.description)
        }))
    }

    async fn stored_repository(
        &self,
        repository: &str,
    ) -> Result<(RepositorySource, store::RecordId)> {
        let source = RepositorySource::from(self.repository(repository)?.path);
        let stored = stored_repository(&self.session.store(), &source)
            .await?
            .ok_or_else(|| rejected(CompanionRejection::ReviewUnknown))?;
        Ok((source, stored.id))
    }

    async fn held_head(
        &self,
        repository: &store::RecordId,
        number: u64,
    ) -> Result<(PullRequestSnapshotKey, PullRequestSnapshotManifest)> {
        let key = PullRequestSnapshotKey {
            provider_repository_id: repository.as_str().to_owned(),
            number,
        };
        let held = self
            .session
            .store()
            .read_pull_request_snapshot(key.clone())
            .await?
            .ok_or_else(|| rejected(CompanionRejection::ReviewUnknown))?;
        Ok((key, held))
    }

    async fn reviews(&self, repository: &str) -> Result<CompanionReply> {
        let source = RepositorySource::from(self.repository(repository)?.path);
        let store = self.session.store();
        let mut reviews = Vec::new();
        let mut left_out = 0;
        if let Some(stored) = stored_repository(&store, &source).await? {
            let mut held = store.list_pull_request_snapshots(stored.id.as_str().to_owned()).await?;
            held.sort_by_key(|snapshot| Reverse(snapshot.opened_at));
            left_out = held.len().saturating_sub(MAX_REVIEWS);
            for snapshot in held.into_iter().take(MAX_REVIEWS) {
                let held = self.review(&stored.id, snapshot.key.number).await?;
                reviews.extend(held.map(|(review, _)| review));
            }
        }
        let count = reviews.len() + left_out;
        Ok(CompanionReply::Reviews { reviews, count })
    }

    async fn review_summary(
        &self,
        device: &DeviceId,
        repository: &str,
        number: u64,
    ) -> Result<CompanionReply> {
        let (_, stored) = self.stored_repository(repository).await?;
        let (review, description) = self
            .review(&stored, number)
            .await?
            .ok_or_else(|| rejected(CompanionRejection::ReviewUnknown))?;
        let (key, held) = self.held_head(&stored, number).await?;
        let head = held.head_oid;
        let store = self.session.store();
        let files = complete_files_at_head(&store, key.clone(), head.clone()).await?;
        let files_loading = files.is_none();
        let comments: Vec<ProviderReviewComment> =
            store.read_pull_request_snapshot_bodies(key).await?;
        let description = description
            .map(|description| description_passage(&description))
            .filter(|description| !description.is_empty());
        let files = files.into_iter().flatten().collect::<Vec<_>>();
        let writes =
            self.require(device)?.capabilities.contains(&CompanionCapability::WriteReviews);
        let writing = Some(self.writing(&stored, number, writes).await?);
        Ok(CompanionReply::ReviewSummary {
            summary: CompanionReviewSummary {
                writing,
                description,
                files_loading,
                ..review_summary(review, head, &files, comments)?
            },
        })
    }

    async fn review_file(
        &self,
        repository: &str,
        number: u64,
        head: &str,
        file: String,
        from: u64,
    ) -> Result<CompanionReply> {
        let (_, stored) = self.stored_repository(repository).await?;
        let (key, held) = self.held_head(&stored, number).await?;
        if held.head_oid != head {
            return Err(rejected(CompanionRejection::StateChanged));
        }
        let store = self.session.store();
        let file = complete_file_at_head(&store, key.clone(), held.head_oid, file)
            .await?
            .ok_or_else(|| rejected(CompanionRejection::FilesNotLoaded))?
            .ok_or_else(|| rejected(CompanionRejection::ReviewUnknown))?;
        let comments = if from == 0 {
            file_comments(&file.path, store.read_pull_request_snapshot_bodies(key).await?)?
        } else {
            Vec::new()
        };
        Ok(CompanionReply::ReviewFile { file: file_diff(file, from, comments)? })
    }

    async fn approvals(&self) -> Result<CompanionReply> {
        let mut approvals = Vec::new();
        let mut count = 0;
        for execution in flow_service::list_live_executions(&self.session.store()).await? {
            if waits_for_decision(execution.state)
                && let Some(repository) = self.repository_of(&execution)
            {
                count += 1;
                if approvals.len() < MAX_APPROVALS {
                    approvals.push(approval_summary(execution, repository));
                }
            }
        }
        Ok(CompanionReply::Approvals { approvals, count })
    }

    fn repository_of(&self, execution: &FlowExecution) -> Option<String> {
        self.session
            .granted_common(Path::new(&execution.package.repository_path))
            .ok()
            .map(|common| repository_id(&common))
    }

    async fn require_run(&self, run_id: AgentRunId) -> Result<AgentRunRecord> {
        let record = self.session.store().get_agent_run(run_id).await?;
        self.session
            .repository_scope()
            .require_granted_common_directory(Path::new(&record.run.repository_id))
            .map_err(|_| rejected(CompanionRejection::RepositoryUnknown))?;
        Ok(record)
    }

    async fn require_revision(&self, run_id: AgentRunId, revision: u64) -> Result<AgentRun> {
        let run = self.require_run(run_id).await?.run;
        if run.revision != revision {
            return Err(rejected(CompanionRejection::StateChanged));
        }
        Ok(run)
    }

    fn reads_tool_output(&self, device: &DeviceId) -> Result<bool> {
        Ok(self.require(device)?.capabilities.contains(&CompanionCapability::ReadToolOutput))
    }

    fn live_services(&self) -> Option<Arc<RunServices>> {
        (self.runs)()
            .inspect_err(|error| {
                tracing::warn!(code = error.code(), "runs of this process are unavailable");
            })
            .ok()
    }

    async fn waiting_tool_calls(&self) -> Result<Vec<(HostedToolCall, AgentRun)>> {
        let mut waiting = match self.live_services() {
            Some(services) => calls_waiting_here_for_companion(&services)?,
            None => Vec::new(),
        };
        let mut owners = Vec::new();
        for repository in self.repositories()? {
            owners.push(self.owners.shared(&repository.common).await);
        }
        waiting.extend(companion_calls_waiting_elsewhere(&owners).await);
        let mut open = Vec::new();
        for held in waiting {
            match self.require_run(held.call.run_id).await {
                Ok(record) => open.push((held, record.run)),
                Err(error) => {
                    tracing::debug!(code = error.code(), "a waiting tool call is not shown");
                }
            }
        }
        Ok(open)
    }

    async fn pending_tool_calls(&self, device: &DeviceId) -> Result<CompanionReply> {
        let phone = self.require(device)?;
        if !phone.capabilities.contains(&CompanionCapability::DecideToolCalls) {
            return Err(rejected(CompanionRejection::CapabilityMissing));
        }
        let mut calls = Vec::new();
        for (held, run) in self.waiting_tool_calls().await? {
            let arguments = self.without_private_data(&run, &held.call.arguments)?;
            calls.push(tool_call_summary(held.call, &run, arguments));
        }
        Ok(CompanionReply::PendingToolCalls { calls })
    }

    async fn decide_tool_call(
        &self,
        call_id: &str,
        argument_sha256: &str,
        approve: bool,
        right: Right,
        target: &mut String,
    ) -> Result<Work> {
        let waiting = self.waiting_tool_calls().await?;
        if let Some((held, run)) = waiting.iter().find(|(held, _)| held.call.call_id == call_id) {
            let tool = held.call.tool.wire_name();
            *target = format!("{}: {tool} {call_id}", run.run_id.to_hex());
        }
        let waiting = waiting.into_iter().map(|(held, _)| held).collect();
        let shown = shown_call(waiting, call_id, argument_sha256)?;
        Ok(Box::pin(async move {
            right.require()?;
            shown.answer_from_phone(approve, right.device).await
        }))
    }

    async fn watch(
        &self,
        device: &DeviceId,
        run_id: AgentRunId,
        replies: &mpsc::Sender<CompanionReply>,
    ) -> Result<()> {
        let history = AgentHistoryService::new(self.session.store(), app_data_dir()?);
        let services = self.live_services();
        let mut live_output = LiveOutput { services, owners: &self.owners, owner: None };
        let (mut shown, mut after, mut read, mut answered) = (None, None, None, None);
        let mut in_key_block = false;
        loop {
            self.require_run(run_id).await?;
            let raw = self.reads_tool_output(device)?;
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
            if !is_terminal(detail.run.state)
                && let Some(live) = live_output.read(&detail.run, read, raw).await?
            {
                read = Some(live.next);
                let live = if self.reads_tool_output(device)? {
                    outside_key_block(&live.text, &mut in_key_block).to_owned()
                } else {
                    ::agents::agent_messages(&live.text)
                };
                if !live.trim().is_empty() {
                    let text = self.without_private_data(&detail.run, &live)?;
                    deliver(replies, CompanionReply::LiveOutput { text }).await?;
                }
            }
            if detail.next_step_sequence.is_some() {
                continue;
            }
            let ended = is_terminal(detail.run.state);
            if ended || (detail.run.state == RunState::Idle && answered != shown) {
                answered = shown;
                self.deliver_output(device, &history, &detail.run, replies).await?;
            }
            if ended {
                return Ok(());
            }
            tokio::time::sleep(WATCH_INTERVAL).await;
        }
    }

    async fn deliver_output(
        &self,
        device: &DeviceId,
        history: &AgentHistoryService,
        run: &AgentRun,
        replies: &mpsc::Sender<CompanionReply>,
    ) -> Result<()> {
        let output = history.run_output_text(run.run_id).await?;
        let raw = self.reads_tool_output(device)?;
        let output = output.map(|text| match raw {
            true => text,
            false => ::agents::agent_messages(&text),
        });
        match output.filter(|text| !text.trim().is_empty()) {
            Some(text) => {
                let text = self.without_private_data(run, &text)?;
                deliver(replies, CompanionReply::Output { text }).await
            }
            None => Ok(()),
        }
    }

    fn without_private_data(&self, run: &AgentRun, text: &str) -> Result<String> {
        let mut roots = Vec::new();
        for repository in self.repositories()? {
            if repository.common.file_name().is_some_and(|name| name == GIT_DIRECTORY) {
                roots.extend(repository.common.parent().map(Path::to_path_buf));
            }
            roots.extend([repository.path, repository.common]);
        }
        let known = roots.iter().filter_map(|root| root.to_str());
        let paths = HostPaths::for_roots(known.chain(run.worktree_path.as_deref()))?;
        redact_for_remote(&paths.redact(text))
    }

    async fn decide(
        &self,
        execution: String,
        revision: u64,
        approve: bool,
        right: Right,
    ) -> Result<Work> {
        let store = self.session.store();
        let current = store.get_flow_execution(execution.clone()).await?;
        if self.repository_of(&current).is_none() {
            return Err(rejected(CompanionRejection::RepositoryUnknown));
        }
        if !waits_for_decision(current.state) || current.revision != revision {
            return Err(rejected(CompanionRejection::ApprovalSettled));
        }
        let step = if approve { FlowStep::Approve } else { FlowStep::Reject };
        self.flow_step(execution, revision, step, right).await
    }

    async fn flow_step(
        &self,
        execution: String,
        revision: u64,
        step: FlowStep,
        right: Right,
    ) -> Result<Work> {
        let store = self.session.store();
        let current = store.get_flow_execution(execution.clone()).await?;
        if current.revision != revision {
            return Err(rejected(CompanionRejection::StateChanged));
        }
        if current.release.is_some() {
            let reason = shared_errors::FlowRejection::ReleaseNotAvailableHere;
            return Err(Error::Flow { reason });
        }
        let after = move |error: Error| match step {
            FlowStep::Approve | FlowStep::Reject => error,
            FlowStep::Resume | FlowStep::Stop => agents::after_check(error),
        };
        let services = (self.runs)()?;
        let owner = match services.bus() {
            Some(_) => None,
            None => {
                let repository = Path::new(&current.package.repository_path);
                let common = self.session.granted_common(repository)?;
                Some(self.owners.shared(&common).await)
            }
        };
        let scope = self.session.repository_scope();
        Ok(Box::pin(async move {
            if let Some(owner) = owner {
                let probe = RepositoryOperation::Flow(FlowOperation::Get { id: execution.clone() });
                if let Some(host) = owner.serving(&probe).await? {
                    let operation = step.operation(execution, revision);
                    right.require()?;
                    let answered = host.request(RepositoryOperation::Flow(operation)).await;
                    return answered.map(drop).map_err(after);
                }
            }
            let guest = installed_check_guest(services.as_ref(), &current.package.repository_path)?;
            let runner = live_flow_runner(services, Arc::clone(&store), guest, scope);
            let service = FlowService::new(store, runner);
            right.require()?;
            let done = match step {
                FlowStep::Approve => service.approve_remote(execution, revision).await,
                FlowStep::Reject => service.reject_remote(execution, revision).await,
                FlowStep::Resume => service.resume_remote(execution, revision).await,
                FlowStep::Stop => service.stop_remote(execution, revision).await,
            };
            done.map(drop).map_err(after)
        }))
    }

    async fn cancel(&self, run_id: AgentRunId, revision: u64, right: Right) -> Result<Work> {
        self.require_revision(run_id, revision).await?;
        let services = (self.runs)()?;
        Ok(Box::pin(async move {
            let admitted = |current: u64| {
                right.require()?;
                if current == revision {
                    return Ok(());
                }
                Err(rejected(CompanionRejection::StateChanged))
            };
            run_host::cancel(&services, run_id, revision, admitted).await.map(drop)
        }))
    }

    async fn steer(
        &self,
        run_id: AgentRunId,
        revision: u64,
        body: &str,
        right: Right,
        idempotency_key: String,
    ) -> Result<Work> {
        let body = bounded_passage(body, MAX_COMMENT_CHARACTERS);
        if body.is_empty() {
            return Err(rejected(CompanionRejection::MalformedRequest));
        }
        let run = self.require_revision(run_id, revision).await?;
        if is_terminal(run.state) {
            return Err(rejected(CompanionRejection::RunNotListening));
        }
        let services = (self.runs)()?;
        let phone = right.require()?.fingerprint;
        let instruction = RunInstruction { run_id, phone, body, idempotency_key };
        if let Some(bus) = services.bus().cloned() {
            return Ok(Box::pin(async move {
                services.instruct(bus, instruction, || right.require().map(drop)).await
            }));
        }
        let owner = self.owners.shared(Path::new(&run.repository_id)).await;
        let probe = RepositoryOperation::AgentRun(AgentRunOperation::Show { run_id });
        Ok(Box::pin(async move {
            let host = owner.serving(&probe).await?.ok_or(Error::AgentRunHostUnavailable {
                reason: RunHostUnavailableReason::InitializationFailed,
            })?;
            right.require()?;
            host.agent_run(AgentRunOperation::Steer { revision, instruction }).await.map(drop)
        }))
    }

    fn repository_name(&self, id: &str) -> Result<String> {
        let known = self.repositories()?.into_iter().find(|held| held.id == id);
        Ok(known.map_or_else(|| text(id), |held| file_name(&held.path)))
    }

    fn target_of(&self, action: &CompanionAction) -> Result<String> {
        Ok(match action {
            CompanionAction::Decide { execution, .. } => text(execution),
            CompanionAction::CancelRun { run_id, .. } => run_id.to_hex(),
            CompanionAction::TriggerAgentStep { run_id, text, .. } => {
                let instruction = bounded_passage(text, MAX_COMMENT_CHARACTERS);
                format!("{}: {instruction:?}", run_id.to_hex())
            }
            CompanionAction::DecideToolCall { call_id, .. } => text(call_id),
            CompanionAction::PullRequest(write) => {
                let changed = match &write.change {
                    CompanionChange::RerunFailed => "rerun failed checks".to_owned(),
                    CompanionChange::SetDraft { draft: true } => "convert to draft".to_owned(),
                    CompanionChange::SetDraft { draft: false } => "mark ready".to_owned(),
                    CompanionChange::AddReviewer { login } => format!("request {login:?}"),
                    CompanionChange::RemoveReviewer { login } => format!("unrequest {login:?}"),
                    CompanionChange::AddLabel { label } => format!("add label {label:?}"),
                    CompanionChange::RemoveLabel { label } => format!("remove label {label:?}"),
                    CompanionChange::Merge { method, target_branch } => {
                        format!("merge {method:?} into {target_branch:?}")
                    }
                    CompanionChange::SetText { .. } => "edit title and text".to_owned(),
                };
                let repository = self.repository_name(&write.repository)?;
                text(&format!("{repository} #{} {} {changed}", write.number, write.head))
            }
            CompanionAction::NewPullRequest(new) => {
                let repository = self.repository_name(&new.repository)?;
                let CompanionNewPullRequest { source, target, .. } = new;
                text(&format!("{repository} new pull request {source:?} into {target:?}"))
            }
            CompanionAction::Issue(write) => {
                let changed = match &write.change {
                    CompanionIssueChange::Comment { .. } => "comment".to_owned(),
                    CompanionIssueChange::Move { id } => format!("move to {id:?}"),
                };
                let repository = self.repository_name(&write.repository)?;
                text(&format!("{repository} {} {changed}", write.key))
            }
            CompanionAction::Repository(write) => {
                let changed = match &write.work {
                    CompanionRepositoryWork::Stage { .. } => "stage",
                    CompanionRepositoryWork::Unstage { .. } => "unstage",
                    CompanionRepositoryWork::Commit { .. } => "commit",
                    CompanionRepositoryWork::Stash { .. } => "stash",
                    CompanionRepositoryWork::ApplyStash { .. } => "apply stash",
                    CompanionRepositoryWork::PopStash { .. } => "pop stash",
                    CompanionRepositoryWork::SwitchBranch { .. } => "switch branch",
                    CompanionRepositoryWork::Fetch => "fetch",
                    CompanionRepositoryWork::Pull => "pull",
                    CompanionRepositoryWork::Push { .. } => "push",
                    CompanionRepositoryWork::Rewrite { rewrite, .. } => rewrite_name(rewrite),
                };
                let repository = self.repository_name(&write.repository)?;
                let subject = match &write.work {
                    CompanionRepositoryWork::SwitchBranch { target, .. }
                    | CompanionRepositoryWork::Rewrite {
                        rewrite:
                            CompanionRewrite::DeleteBranch { reference: target }
                            | CompanionRewrite::DeleteTag { name: target },
                        ..
                    } => Some(target),
                    _ => write.branch.as_ref(),
                };
                let subject = subject.map_or("", String::as_str);
                let line = format!("{repository} {changed} {subject:?}");
                match &write.work {
                    CompanionRepositoryWork::Stage { file: Some(_), .. }
                    | CompanionRepositoryWork::Unstage { file: Some(_), .. } => {
                        text(&format!("{COMPANION_FILE_STAGING_TARGET} {line}"))
                    }
                    _ => text(&line),
                }
            }
            CompanionAction::Agent(write) => {
                let repository = self.repository_name(&write.repository)?;
                let line = match &write.work {
                    CompanionAgentWork::StartRun { task, .. } => {
                        let title = &task.title;
                        format!("{COMPANION_AGENT_START_TARGET} {repository} {title:?}")
                    }
                    CompanionAgentWork::StartFlow { task, .. } => {
                        let title = &task.title;
                        format!("{COMPANION_AGENT_START_TARGET} {repository} flow {title:?}")
                    }
                    CompanionAgentWork::PauseRun { run_id, .. } => {
                        format!("{repository} pause {}", run_id.to_hex())
                    }
                    CompanionAgentWork::ResumeRun { run_id, .. } => {
                        format!("{repository} resume {}", run_id.to_hex())
                    }
                    CompanionAgentWork::StopFlow { execution, .. } => {
                        format!("{repository} stop flow {execution:?}")
                    }
                    CompanionAgentWork::ResumeFlow { execution, .. } => {
                        format!("{repository} resume flow {execution:?}")
                    }
                };
                text(&line)
            }
            CompanionAction::Review(review) => {
                let written = match &review.write {
                    CompanionWrite::Reply { .. } => "reply".to_owned(),
                    CompanionWrite::Resolve { resolved: true, .. } => "resolve".to_owned(),
                    CompanionWrite::Resolve { resolved: false, .. } => "unresolve".to_owned(),
                    CompanionWrite::Edit { .. } => "edit comment".to_owned(),
                    CompanionWrite::Delete { .. } => "delete comment".to_owned(),
                    CompanionWrite::Comment { anchor, .. } => anchor_target("comment", anchor),
                    CompanionWrite::AddDraft { anchor, .. } => anchor_target("pending", anchor),
                    CompanionWrite::EditDraft { .. } => "edit pending comment".to_owned(),
                    CompanionWrite::RemoveDraft { .. } => "remove pending comment".to_owned(),
                    CompanionWrite::Submit { .. } => "submit".to_owned(),
                };
                let repository = self.repository_name(&review.repository)?;
                text(&format!("{repository} #{} {} {written}", review.number, review.head))
            }
        })
    }

    async fn workspace_read(&self, device: &DeviceId, repository: &str) -> Result<CompanionReply> {
        let rights = self.require(device)?.capabilities;
        let read = RepositoryRead::Workspace {
            may_change: rights.contains(&CompanionCapability::ChangeRepository),
            may_sync: rights.contains(&CompanionCapability::SyncRepository),
            may_rewrite: rights.contains(&CompanionCapability::RewriteRepository),
            may_overwrite: rights.contains(&CompanionCapability::OverwriteRemote),
        };
        self.repository_read(device, repository, read).await
    }

    async fn rewrite_read(
        &self,
        device: &DeviceId,
        repository: &str,
        rewrite: CompanionRewrite,
        shows_unchecked_protection: bool,
    ) -> Result<CompanionReply> {
        if !self.require(device)?.capabilities.contains(&rewrite.capability()) {
            return Err(rejected(CompanionRejection::CapabilityMissing));
        }
        let read = RepositoryRead::Rewrite(rewrite);
        match self.repository_read(device, repository, read).await? {
            CompanionReply::RewritePreview { preview }
                if preview.protection_unknown && !shows_unchecked_protection =>
            {
                Err(rejected(CompanionRejection::PushRefused))
            }
            reply => Ok(reply),
        }
    }

    async fn agent_read(
        &self,
        device: &DeviceId,
        repository: &str,
        executions_only: bool,
    ) -> Result<CompanionReply> {
        if !self.require(device)?.capabilities.contains(&CompanionCapability::StartAgents) {
            return Err(rejected(CompanionRejection::CapabilityMissing));
        }
        let read = RepositoryRead::Agents { services: (self.runs)()?, executions_only };
        self.repository_read(device, repository, read).await
    }

    async fn prepare(
        &self,
        action: CompanionAction,
        right: Right,
        idempotency_key: String,
        target: &mut String,
        noted: work::Noted,
    ) -> Result<Work> {
        match action {
            CompanionAction::Decide { execution, revision, approve } => {
                self.decide(execution, revision, approve, right).await
            }
            CompanionAction::CancelRun { run_id, revision } => {
                self.cancel(run_id, revision, right).await
            }
            CompanionAction::TriggerAgentStep { run_id, revision, text } => {
                self.steer(run_id, revision, &text, right, idempotency_key).await
            }
            CompanionAction::DecideToolCall { call_id, argument_sha256, approve } => {
                self.decide_tool_call(&call_id, &argument_sha256, approve, right, target).await
            }
            CompanionAction::Review(review) => self.write_review(review, right).await,
            CompanionAction::PullRequest(write) => self.change_pull_request(write, right).await,
            CompanionAction::NewPullRequest(new) => self.new_pull_request(new, right).await,
            CompanionAction::Issue(write) => self.write_issue(write, right).await,
            CompanionAction::Repository(write) => self.change_repository(write, right, noted).await,
            CompanionAction::Agent(write) => self.change_agents(write, right, noted, target).await,
        }
    }

    async fn act(&self, device: &DeviceId, sequence: u64, action: CompanionAction) -> Result<()> {
        let phone = self.require(device)?;
        let requested = CompanionActionRecord {
            device: phone.id,
            fingerprint: phone.fingerprint,
            name: phone.name,
            sequence,
            capability: action.capability(),
            approve: action.approves(),
            target: self.target_of(&action)?,
            at_ms: now_ms()?,
            outcome: CompanionOutcome::Started,
        };
        let log = self.session.store();
        let mut record = run_blocking(COMPANION_OPERATION, move || {
            store::begin_companion_action(&log, &requested)
        })
        .await?;
        if record.outcome != CompanionOutcome::Started {
            tracing::warn!(device = %record.fingerprint, "phone tried an action without its right");
            announce(&self.acted, record);
            return Err(rejected(CompanionRejection::CapabilityMissing));
        }
        let right = Right {
            store: self.session.store(),
            device: record.device.clone(),
            capability: record.capability,
        };
        let key = format!("{COMPANION_OPERATION}-{}-{sequence}", record.device);
        let noted = work::Noted::default();
        let work = self.prepare(action, right, key, &mut record.target, Arc::clone(&noted)).await;
        let (log, acted) = (self.session.store(), self.acted.clone());
        settle(async move {
            let outcome = match work {
                Ok(work) => work.await,
                Err(error) => Err(error),
            };
            record.outcome = match &outcome {
                Ok(()) => match noted.get() {
                    Some(outcome) => outcome.clone(),
                    None => CompanionOutcome::Done,
                },
                Err(error) => CompanionOutcome::Failed { code: error.code().to_owned() },
            };
            let finished = record.clone();
            let logged = run_blocking(COMPANION_OPERATION, move || {
                store::finish_companion_action(&log, &finished)
            })
            .await;
            if let Err(error) = logged {
                tracing::warn!(code = error.code(), "companion action outcome was not recorded");
            }
            announce(&acted, record);
            outcome
        })
        .await
    }

    async fn device(
        &self,
        device: &DeviceId,
        knows: &BTreeSet<CompanionCapability>,
    ) -> Result<CompanionReply> {
        let mut phone = self.require(device)?;
        phone
            .capabilities
            .retain(|held| knows.contains(held) || CompanionCapability::UNANNOUNCED.contains(held));
        let (own, relay, addresses) = (self.routes)().await?;
        let relay = relay.filter(|relay| valid_relay_scheme(relay));
        let addresses = bounded_host_addresses(addresses);
        Ok(CompanionReply::Device {
            device: CompanionDeviceInfo {
                host: format!("{HOST_NAME_PREFIX}{}", own.fingerprint()),
                protocol: COMPANION_PROTOCOL,
                capabilities: phone.capabilities,
                relay,
                addresses,
            },
        })
    }

    async fn serving_since_ms(&self) -> Result<i64> {
        self.serving_since_ms.get_or_try_init(|| async { now_ms() }).await.copied()
    }

    async fn actions(&self, device: String) -> Result<(Vec<CompanionActionRecord>, usize)> {
        let since = self.serving_since_ms().await?;
        let store = self.session.store();
        run_blocking(COMPANION_OPERATION, move || {
            let mut actions = store::list_companion_actions(&store, Some(&device))?;
            let count = actions.len();
            actions.truncate(MAX_ACTIONS_SHOWN);
            let interrupted = actions.iter_mut().filter(|action| {
                action.outcome == CompanionOutcome::Started && action.at_ms < since
            });
            for action in interrupted {
                let reason = match action.capability {
                    CompanionCapability::ChangeRepository
                    | CompanionCapability::SyncRepository
                    | CompanionCapability::RewriteRepository
                    | CompanionCapability::OverwriteRemote => {
                        CompanionRejection::RepositoryOutcomeUnknown
                    }
                    _ => CompanionRejection::OutcomeUnknown,
                };
                let code = rejected(reason).code().to_owned();
                let outcome = CompanionOutcome::Failed { code };
                let settled = CompanionActionRecord { outcome, ..action.clone() };
                *action = store::settle_companion_action(&store, &settled)?;
            }
            Ok((actions, count))
        })
        .await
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
        self.serving_since_ms().await?;
        self.record_activity(self.require(&device)?).await?;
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
                self.review_summary(&device, &repository, number).await?
            }
            CompanionRequest::ReviewFile { repository, number, head, file, from } => {
                self.review_file(&repository, number, &head, file, from).await?
            }
            CompanionRequest::PullRequest { repository, number } => {
                self.pull_request_standing(&device, &repository, number).await?
            }
            CompanionRequest::JobLog { repository, check } => {
                self.job_log(&repository, check).await?
            }
            CompanionRequest::ReviewerCandidates { repository, query } => {
                self.reviewer_candidates(&repository, &query).await?
            }
            CompanionRequest::PullRequestBranches { repository } => {
                self.pull_request_branches(&device, &repository).await?
            }
            CompanionRequest::Inbox { from, refresh } => self.inbox(from, refresh).await?,
            CompanionRequest::Dashboard { refresh } => self.dashboard(refresh).await?,
            CompanionRequest::Issues(query) => self.issues(query).await?,
            CompanionRequest::Issue { repository, tracker, key } => {
                self.issue(&device, &repository, tracker, &key).await?
            }
            CompanionRequest::History { repository, reference, after } => {
                let read = RepositoryRead::History { reference, after };
                self.repository_read(&device, &repository, read).await?
            }
            CompanionRequest::Changes { repository, commit, stash } => {
                let read = RepositoryRead::Changes { commit, stash };
                self.repository_read(&device, &repository, read).await?
            }
            CompanionRequest::ChangeFile { repository, commit, stash, file, from } => {
                let read = RepositoryRead::ChangeFile { commit, stash, key: file, from };
                self.repository_read(&device, &repository, read).await?
            }
            CompanionRequest::FileHistory { repository, revision, file } => {
                let read = RepositoryRead::FileHistory { revision, file };
                self.repository_read(&device, &repository, read).await?
            }
            CompanionRequest::Refs { repository } => {
                self.repository_read(&device, &repository, RepositoryRead::Refs).await?
            }
            CompanionRequest::Stashes { repository } => {
                self.repository_read(&device, &repository, RepositoryRead::Stashes).await?
            }
            CompanionRequest::Workspace { repository } => {
                self.workspace_read(&device, &repository).await?
            }
            CompanionRequest::RewritePreview {
                repository,
                rewrite,
                shows_unchecked_protection,
            } => {
                self.rewrite_read(&device, &repository, rewrite, shows_unchecked_protection).await?
            }
            CompanionRequest::AgentOptions { repository, executions_only } => {
                self.agent_read(&device, &repository, executions_only).await?
            }
            CompanionRequest::Approvals => self.approvals().await?,
            CompanionRequest::PendingToolCalls => self.pending_tool_calls(&device).await?,
            CompanionRequest::Device { knows, .. } => self.device(&device, &knows).await?,
            CompanionRequest::WatchRun { run_id } => {
                return self.watch(&device, run_id, &replies).await;
            }
            CompanionRequest::Actions => {
                let (actions, count) = self.actions(device.to_hex()).await?;
                CompanionReply::Actions { actions, count }
            }
            CompanionRequest::Act { sequence, action } => {
                self.act(&device, sequence, action).await?;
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
    capabilities: &[CompanionCapability],
    allowed: bool,
) -> Result<CompanionDevice> {
    let device = DeviceId::from_hex(device)?.to_hex();
    store::set_companion_capabilities(store, &device, capabilities, allowed)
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

fn announce(acted: &broadcast::Sender<CompanionActionRecord>, record: CompanionActionRecord) {
    if acted.send(record).is_err() {
        tracing::debug!("no one follows companion actions");
    }
}

fn rewrite_name(rewrite: &CompanionRewrite) -> &'static str {
    match rewrite {
        CompanionRewrite::DeleteBranch { .. } => "delete branch",
        CompanionRewrite::DeleteTag { .. } => "delete tag",
        CompanionRewrite::DeleteStash { .. } => "delete stash",
        CompanionRewrite::DeleteWorktree { .. } => "delete worktree",
        CompanionRewrite::Discard { .. } => "discard changes",
        CompanionRewrite::Rebase { .. } => "rebase",
        CompanionRewrite::Restack => "restack",
        CompanionRewrite::LeasePush => "force push with lease",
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

fn outside_key_block<'a>(text: &'a str, inside: &mut bool) -> &'a str {
    let shown = match (*inside, text.split_once(KEY_BLOCK_END)) {
        (false, _) => text,
        (true, Some((_, after))) => after,
        (true, None) => return "",
    };
    *inside = shown.rfind(KEY_BLOCK_START) > shown.rfind(KEY_BLOCK_END);
    shown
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
        .take(MAX_STATUS_FILES)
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

fn reply_bytes(value: &impl serde::Serialize) -> Result<usize> {
    serde_json::to_vec(value)
        .map(|encoded| encoded.len() + 1)
        .map_err(|_| Error::Ipc { detail: REPLY_UNENCODABLE.to_owned() })
}

fn within_budget<T: serde::Serialize>(
    items: impl Iterator<Item = T>,
    mut remaining: usize,
) -> Result<Vec<T>> {
    let mut kept = Vec::new();
    for item in items {
        if !take_budget(&mut remaining, reply_bytes(&item)?) {
            break;
        }
        kept.push(item);
    }
    Ok(kept)
}

fn review_summary(
    review: CompanionReview,
    head: String,
    files: &[ProviderChangedFile],
    mut comments: Vec<ProviderReviewComment>,
) -> Result<CompanionReviewSummary> {
    order_comments(&mut comments);
    let listed = files.iter().take(MAX_REVIEW_FILES).map(|file| CompanionReviewFile {
        key: file.path.clone(),
        path: shown_path(&file.path),
        kind: file.kind,
        additions: file.additions,
        deletions: file.deletions,
    });
    Ok(CompanionReviewSummary {
        review,
        head,
        file_count: files.len(),
        files: within_budget(listed, MAX_REVIEW_FILE_BYTES)?,
        comment_count: comments.len(),
        comments: within_budget(
            comments.iter().take(MAX_REVIEW_COMMENTS).map(shown_comment),
            MAX_REVIEW_COMMENT_BYTES,
        )?,
        description: None,
        files_loading: false,
        writing: None,
    })
}

fn anchor_target(written: &str, anchor: &CompanionAnchor) -> String {
    format!("{written} {}:{}", anchor.path, anchor.line)
}

fn description_passage(description: &str) -> String {
    let shown = bounded_passage(description, MAX_DESCRIPTION_CHARACTERS + 1);
    if shown.chars().count() <= MAX_DESCRIPTION_CHARACTERS {
        return shown;
    }
    shown.chars().take(MAX_DESCRIPTION_CHARACTERS - 1).chain([CUT_MARK]).collect()
}

async fn sendable(
    environment: &ProviderEnvironment,
    connection_id: &str,
    texts: &[&str],
    read_only: CompanionRejection,
) -> Result<()> {
    let connection = environment.provider().connection(connection_id).await?;
    if !connection.can_review() {
        return Err(rejected(read_only));
    }
    let gitlab = matches!(connection.adapter, Adapter::GitLab(_));
    if gitlab && texts.iter().any(|text| holds_quick_action(text)) {
        return Err(rejected(CompanionRejection::QuickAction));
    }
    Ok(())
}

fn shown_path(path: &str) -> String {
    let (mut shown, cut) = revealed(path, MAX_REVIEW_PATH_CHARACTERS, |_| false);
    if cut {
        shown.push(CUT_MARK);
    }
    shown
}

fn order_comments(comments: &mut Vec<ProviderReviewComment>) {
    comments.retain(|comment| !comment.body.trim().is_empty());
    comments.sort_by(|left, right| left.created_at.cmp(&right.created_at));
}

fn shown_comment(comment: &ProviderReviewComment) -> CompanionReviewComment {
    let rights = comment_rights(comment);
    CompanionReviewComment {
        id: comment.node_id.as_deref().map(text),
        can_reply: rights.reply,
        can_resolve: rights.resolve,
        can_edit: rights.edit,
        can_delete: rights.delete,
        author: text(&comment.author.login),
        body: bounded_passage(&comment.body, MAX_COMMENT_CHARACTERS),
        path: comment.path.as_deref().map(shown_path),
        line: comment.line,
        thread: comment.thread_id.as_deref().map(text),
        resolved: comment.resolved,
        created_at: text(&comment.created_at),
    }
}

fn file_comments(
    path: &str,
    mut comments: Vec<ProviderReviewComment>,
) -> Result<Vec<CompanionFileComment>> {
    comments.retain(|comment| comment.path.as_deref() == Some(path));
    order_comments(&mut comments);
    let shown = comments.iter().take(MAX_REVIEW_COMMENTS).map(|comment| CompanionFileComment {
        old_side: comment.side == Some(DiffSide::Old),
        comment: shown_comment(comment),
    });
    within_budget(shown, MAX_REVIEW_COMMENT_BYTES)
}

fn diff_content(file: &ProviderChangedFile, has_lines: bool) -> CompanionDiffContent {
    let moved = matches!(file.kind, DiffFileStatus::Renamed | DiffFileStatus::Copied)
        || file.mode_change.is_some();
    if file.binary == Some(true) {
        CompanionDiffContent::Binary
    } else if has_lines {
        CompanionDiffContent::Text
    } else if moved && file.additions == Some(0) && file.deletions == Some(0) {
        CompanionDiffContent::Unchanged
    } else {
        CompanionDiffContent::Omitted
    }
}

fn diff_row(
    kind: CompanionDiffLineKind,
    old: Option<u32>,
    new: Option<u32>,
    content: &str,
) -> CompanionDiffLine {
    let mut content = content.split_terminator('\n').next().into_iter().collect::<String>();
    if content.ends_with('\r') {
        content.pop();
    }
    let (text, cut) = revealed(&content, MAX_DIFF_LINE_CHARACTERS, |character| character == '\t');
    CompanionDiffLine { kind, old, new, text, cut }
}

fn diff_rows(hunk: DiffHunk) -> impl Iterator<Item = CompanionDiffLine> {
    let header = diff_row(CompanionDiffLineKind::Hunk, None, None, &hunk.header);
    std::iter::once(header).chain(hunk.lines.into_iter().map(|line| {
        let kind = match line.origin {
            DiffLineOrigin::Context => CompanionDiffLineKind::Context,
            DiffLineOrigin::Addition => CompanionDiffLineKind::Addition,
            DiffLineOrigin::Deletion => CompanionDiffLineKind::Deletion,
        };
        diff_row(kind, line.old_lineno, line.new_lineno, &line.content)
    }))
}

fn file_diff(
    file: ProviderChangedFile,
    from: u64,
    comments: Vec<CompanionFileComment>,
) -> Result<CompanionFileDiff> {
    let hunks = parse_provider_patch(file.patch.as_deref())?;
    let content = diff_content(&file, !hunks.is_empty());
    let diff = CompanionFileDiff {
        path: shown_path(&file.path),
        previous_path: file.previous_path.as_deref().map(shown_path),
        kind: file.kind,
        additions: file.additions,
        deletions: file.deletions,
        content,
        lines: Vec::new(),
        next: Some(u64::MAX),
        comments,
    };
    paged_diff(diff, hunks, from)
}

fn paged_diff(
    mut diff: CompanionFileDiff,
    hunks: Vec<DiffHunk>,
    from: u64,
) -> Result<CompanionFileDiff> {
    let start =
        usize::try_from(from).map_err(|_| rejected(CompanionRejection::MalformedRequest))?;
    let mut remaining = MAX_DIFF_REPLY_BYTES;
    if !take_budget(&mut remaining, reply_bytes(&diff)?) {
        return Err(Error::Ipc { detail: REPLY_UNENCODABLE.to_owned() });
    }
    let mut rows = hunks.into_iter().flat_map(diff_rows).skip(start).peekable();
    while let Some(row) = rows.peek() {
        if !take_budget(&mut remaining, reply_bytes(row)?) {
            break;
        }
        diff.lines.extend(rows.next());
    }
    diff.next = rows.peek().is_some().then(|| from + diff.lines.len() as u64);
    Ok(diff)
}

fn worktree_summary(worktree: &Worktree) -> CompanionWorktree {
    CompanionWorktree {
        key: rewrite::worktree_key(worktree),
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

fn tool_call_summary(
    call: WaitingToolCall,
    run: &AgentRun,
    arguments: String,
) -> CompanionToolCall {
    let replaced = usize::from(arguments != call.arguments);
    let removed = call.arguments.chars().count().saturating_sub(arguments.chars().count());
    CompanionToolCall {
        call_id: call.call_id,
        repository: repository_id(Path::new(&run.repository_id)),
        run_id: call.run_id,
        run_title: run.display_name.as_deref().map(text),
        fence: call.fence,
        sequence: call.sequence,
        tool: call.tool,
        argument_sha256: call.argument_sha256,
        arguments,
        hidden_characters: call.hidden_characters + removed.max(replaced),
        asked_at_ms: call.asked_at_ms,
        deadline_ms: call.deadline_ms,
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
