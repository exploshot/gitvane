use std::collections::BTreeSet;
use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use serde::de::{Deserializer, Error as _, IgnoredAny};
use serde::{Deserialize, Serialize};
use shared_errors::{CompanionRejection, Error, Result};
use url::{Url, form_urlencoded};

use crate::agent_runtime::{AgentRunId, RunKind, RunState, RunStepKind, RunStepState};
use crate::agent_tooling::GitVaneTool;
use crate::check_outcome::CheckOutcome;
use crate::daemon_artifact::valid_sha256_hex;
use crate::flow::FlowExecutionState;
use crate::pr_query::PrQueryState;
use crate::provider::{ProviderMergeMethod, ProviderReviewerCandidate};
use crate::text_safety::bounded_line;
use crate::{DiffFileStatus, PrReviewDecision};

pub const COMPANION_ALPN: &[u8] = b"gitvane/rpc/0";
pub const MAX_COMPANION_REQUEST_BYTES: usize = 16 * 1024;
pub const MAX_COMPANION_REPLY_BYTES: usize = 512 * 1024;
pub const COMPANION_FRAME_LENGTH_BYTES: usize = size_of::<u32>();
pub const COMPANION_CLOSE_REFUSED: u32 = 1;
pub const COMPANION_CLOSE_BUSY: u32 = 2;
pub const COMPANION_CLOSE_INTERNAL: u32 = 3;
pub const MAX_COMPANION_TEXT_CHARACTERS: usize = 200;
pub const MAX_PAIRING_ADDRESSES: usize = 4;
pub const MAX_DEVICE_ADDRESSES: usize = 12;
const VPN_V4_PREFIX: (u8, u8, u8) = (100, 64, 0xc0);
const VPN_V6_PREFIX: [u16; 3] = [0xfd7a, 0x115c, 0xa1e0];
const MAX_PAIRING_LINK_BYTES: usize = 2 * 1024;
const PAIRING_URL: &str = "gitvane://pair";
const PAIRING_VERSION: &str = "1";
const PAIRING_QUERY: char = '?';
const PAIRING_FRAGMENT: char = '#';
const PAIRING_RELAY_SCHEME: &str = "https";
const PAIRING_RELAY_PATH: &str = "/";

pub fn companion_frame(message: &impl Serialize, limit: usize) -> Option<Vec<u8>> {
    let mut frame = Vec::with_capacity(MAX_COMPANION_REQUEST_BYTES);
    frame.extend_from_slice(&[0; COMPANION_FRAME_LENGTH_BYTES]);
    serde_json::to_writer(&mut frame, message).ok()?;
    let length = frame.len().checked_sub(COMPANION_FRAME_LENGTH_BYTES)?;
    let prefix = u32::try_from(length).ok().filter(|_| length <= limit)?.to_be_bytes();
    *frame.first_chunk_mut()? = prefix;
    Some(frame)
}

pub fn companion_frame_length(
    prefix: [u8; COMPANION_FRAME_LENGTH_BYTES],
    limit: usize,
) -> Option<usize> {
    usize::try_from(u32::from_be_bytes(prefix)).ok().filter(|length| *length <= limit)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CompanionCapability {
    DecideApprovals,
    CancelRuns,
    SteerRuns,
    SubmitReviews,
    ReadToolOutput,
    DecideToolCalls,
    WriteReviews,
    ManagePullRequests,
    MergePullRequests,
    WriteIssues,
    ChangeRepository,
    SyncRepository,
    RewriteRepository,
    StartAgents,
    OverwriteRemote,
}

impl CompanionCapability {
    pub const ALL: [Self; 15] = [
        Self::DecideApprovals,
        Self::CancelRuns,
        Self::SteerRuns,
        Self::SubmitReviews,
        Self::ReadToolOutput,
        Self::DecideToolCalls,
        Self::WriteReviews,
        Self::ManagePullRequests,
        Self::MergePullRequests,
        Self::WriteIssues,
        Self::ChangeRepository,
        Self::SyncRepository,
        Self::RewriteRepository,
        Self::OverwriteRemote,
        Self::StartAgents,
    ];
    pub const UNANNOUNCED: [Self; 6] = [
        Self::DecideApprovals,
        Self::CancelRuns,
        Self::SteerRuns,
        Self::SubmitReviews,
        Self::ReadToolOutput,
        Self::DecideToolCalls,
    ];
}

pub const COMPANION_PROTOCOL: u32 = 1;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct CompanionRuns {
    pub runs: Vec<CompanionRun>,
    #[serde(skip)]
    pub unknown: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionDevice {
    pub id: String,
    pub fingerprint: String,
    pub name: String,
    pub paired_at_ms: i64,
    pub last_active_ms: Option<i64>,
    pub capabilities: BTreeSet<CompanionCapability>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionDeviceInfo {
    pub host: String,
    #[serde(default)]
    pub protocol: u32,
    #[serde(deserialize_with = "known_capabilities")]
    pub capabilities: BTreeSet<CompanionCapability>,
    pub relay: Option<String>,
    pub addresses: Vec<SocketAddr>,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum AddressKind {
    Vpn,
    PrivateNetwork,
    Other,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum AddressReach {
    Vpn,
    PrivateV4,
    UniqueLocalV6,
    Public,
}

impl AddressReach {
    fn kind(self) -> AddressKind {
        match self {
            Self::Vpn => AddressKind::Vpn,
            Self::PrivateV4 | Self::UniqueLocalV6 => AddressKind::PrivateNetwork,
            Self::Public => AddressKind::Other,
        }
    }
}

fn address_reach(address: IpAddr) -> Option<AddressReach> {
    if address.is_loopback() || address.is_unspecified() {
        return None;
    }
    match address {
        IpAddr::V4(address) => v4_reach(address),
        IpAddr::V6(address) => v6_reach(address),
    }
}

fn v4_reach(address: Ipv4Addr) -> Option<AddressReach> {
    let [first, second, ..] = address.octets();
    let (vpn_first, vpn_second, vpn_mask) = VPN_V4_PREFIX;
    if address.is_link_local() {
        None
    } else if first == vpn_first && second & vpn_mask == vpn_second {
        Some(AddressReach::Vpn)
    } else if address.is_private() {
        Some(AddressReach::PrivateV4)
    } else {
        Some(AddressReach::Public)
    }
}

fn v6_reach(address: Ipv6Addr) -> Option<AddressReach> {
    if address.is_unicast_link_local() {
        None
    } else if address.segments().starts_with(&VPN_V6_PREFIX) {
        Some(AddressReach::Vpn)
    } else if address.is_unique_local() {
        Some(AddressReach::UniqueLocalV6)
    } else {
        Some(AddressReach::Public)
    }
}

fn ranked_addresses(addresses: Vec<SocketAddr>) -> Vec<(AddressReach, SocketAddr)> {
    let mut seen = BTreeSet::new();
    let mut ranked = addresses
        .into_iter()
        .map(|address| SocketAddr::new(address.ip().to_canonical(), address.port()))
        .filter(|address| seen.insert(*address))
        .filter_map(|address| address_reach(address.ip()).map(|reach| (reach, address)))
        .collect::<Vec<_>>();
    ranked.sort_by_key(|(reach, _)| *reach);
    ranked
}

pub fn bounded_host_addresses(addresses: Vec<SocketAddr>) -> Vec<SocketAddr> {
    let ranked = ranked_addresses(addresses).into_iter().map(|(_, address)| address);
    ranked.take(MAX_DEVICE_ADDRESSES).collect()
}

pub fn pairing_addresses(addresses: Vec<SocketAddr>) -> Vec<SocketAddr> {
    let mut kinds = BTreeSet::new();
    let (mut picked, others): (Vec<_>, Vec<_>) = ranked_addresses(addresses)
        .into_iter()
        .enumerate()
        .partition(|(_, (reach, _))| kinds.insert(reach.kind()));
    picked.extend(others);
    picked.truncate(MAX_PAIRING_ADDRESSES);
    picked.sort_by_key(|(rank, _)| *rank);
    picked.into_iter().map(|(_, (_, address))| address).collect()
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Announced<T> {
    Known(T),
    Newer(IgnoredAny),
}

fn known_capabilities<'de, D>(
    deserializer: D,
) -> std::result::Result<BTreeSet<CompanionCapability>, D::Error>
where
    D: Deserializer<'de>,
{
    let announced = Vec::<Announced<CompanionCapability>>::deserialize(deserializer)?;
    Ok(announced
        .into_iter()
        .filter_map(|capability| match capability {
            Announced::Known(capability) => Some(capability),
            Announced::Newer(IgnoredAny) => None,
        })
        .collect())
}

#[derive(Deserialize)]
struct RunNames {
    state: Announced<RunState>,
    kind: Announced<RunKind>,
}

fn known_runs<'de, D>(deserializer: D) -> std::result::Result<CompanionRuns, D::Error>
where
    D: Deserializer<'de>,
{
    let mut listed = CompanionRuns::default();
    for value in Vec::<serde_json::Value>::deserialize(deserializer)? {
        let names = RunNames::deserialize(&value).map_err(D::Error::custom)?;
        if matches!((names.state, names.kind), (Announced::Known(_), Announced::Known(_))) {
            listed.runs.push(CompanionRun::deserialize(value).map_err(D::Error::custom)?);
        } else {
            listed.unknown = listed.unknown.saturating_add(1);
        }
    }
    Ok(listed)
}

pub fn valid_relay_scheme(relay: &str) -> bool {
    Url::parse(relay).is_ok_and(|url| {
        url.scheme() == PAIRING_RELAY_SCHEME
            && url.username().is_empty()
            && url.password().is_none()
            && url.path() == PAIRING_RELAY_PATH
            && url.query().is_none()
            && url.fragment().is_none()
    })
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum CompanionRequest {
    Pair {
        secret: String,
        name: String,
    },
    Repositories,
    Status {
        repository: String,
    },
    Worktrees {
        repository: String,
    },
    Runs {
        repository: String,
    },
    Reviews {
        repository: String,
    },
    ReviewSummary {
        repository: String,
        number: u64,
    },
    ReviewFile {
        repository: String,
        number: u64,
        head: String,
        file: String,
        from: u64,
    },
    PullRequest {
        repository: String,
        number: u64,
    },
    JobLog {
        repository: String,
        check: String,
    },
    ReviewerCandidates {
        repository: String,
        query: String,
    },
    PullRequestBranches {
        repository: String,
    },
    Inbox {
        from: u32,
        refresh: bool,
    },
    Dashboard {
        refresh: bool,
    },
    Issues(CompanionIssueQuery),
    Issue {
        repository: String,
        tracker: Option<String>,
        key: String,
    },
    History {
        repository: String,
        reference: Option<String>,
        after: Option<CompanionHistoryCursor>,
    },
    Changes {
        repository: String,
        commit: String,
        stash: bool,
    },
    ChangeFile {
        repository: String,
        commit: String,
        stash: bool,
        file: String,
        from: u64,
    },
    FileHistory {
        repository: String,
        revision: Option<String>,
        file: String,
    },
    Refs {
        repository: String,
    },
    Stashes {
        repository: String,
    },
    Workspace {
        repository: String,
    },
    Approvals,
    PendingToolCalls,
    Device {
        #[serde(default, deserialize_with = "known_capabilities")]
        knows: BTreeSet<CompanionCapability>,
        #[serde(default)]
        protocol: u32,
    },
    WatchRun {
        run_id: AgentRunId,
    },
    Actions,
    Act {
        sequence: u64,
        action: CompanionAction,
    },
    RewritePreview {
        repository: String,
        rewrite: CompanionRewrite,
        #[serde(default)]
        shows_unchecked_protection: bool,
    },
    AgentOptions {
        repository: String,
        executions_only: bool,
    },
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum CompanionAction {
    Decide { execution: String, revision: u64, approve: bool },
    CancelRun { run_id: AgentRunId, revision: u64 },
    TriggerAgentStep { run_id: AgentRunId, revision: u64, text: String },
    DecideToolCall { call_id: String, argument_sha256: String, approve: bool },
    Review(CompanionReviewWrite),
    PullRequest(CompanionPullRequestWrite),
    Issue(CompanionIssueWrite),
    Repository(CompanionRepositoryWrite),
    Agent(CompanionAgentWrite),
    NewPullRequest(CompanionNewPullRequest),
}

impl CompanionAction {
    pub fn capability(&self) -> CompanionCapability {
        match self {
            Self::Decide { .. } => CompanionCapability::DecideApprovals,
            Self::CancelRun { .. } => CompanionCapability::CancelRuns,
            Self::TriggerAgentStep { .. } => CompanionCapability::SteerRuns,
            Self::DecideToolCall { .. } => CompanionCapability::DecideToolCalls,
            Self::Review(CompanionReviewWrite {
                write: CompanionWrite::Submit { verdict, .. },
                ..
            }) if verdict.approves().is_some() => CompanionCapability::SubmitReviews,
            Self::Review(_) => CompanionCapability::WriteReviews,
            Self::PullRequest(CompanionPullRequestWrite {
                change: CompanionChange::Merge { .. },
                ..
            }) => CompanionCapability::MergePullRequests,
            Self::PullRequest(_) | Self::NewPullRequest(_) => {
                CompanionCapability::ManagePullRequests
            }
            Self::Issue(_) => CompanionCapability::WriteIssues,
            Self::Repository(CompanionRepositoryWrite {
                work:
                    CompanionRepositoryWork::Fetch
                    | CompanionRepositoryWork::Pull
                    | CompanionRepositoryWork::Push { .. },
                ..
            }) => CompanionCapability::SyncRepository,
            Self::Repository(CompanionRepositoryWrite {
                work: CompanionRepositoryWork::Rewrite { rewrite, .. },
                ..
            }) => rewrite.capability(),
            Self::Repository(_) => CompanionCapability::ChangeRepository,
            Self::Agent(_) => CompanionCapability::StartAgents,
        }
    }

    pub fn approves(&self) -> Option<bool> {
        match self {
            Self::Decide { approve, .. } | Self::DecideToolCall { approve, .. } => Some(*approve),
            Self::Review(CompanionReviewWrite {
                write: CompanionWrite::Submit { verdict, .. },
                ..
            }) => verdict.approves(),
            Self::CancelRun { .. }
            | Self::TriggerAgentStep { .. }
            | Self::Review(_)
            | Self::PullRequest(_)
            | Self::Issue(_)
            | Self::Repository(_)
            | Self::Agent(_)
            | Self::NewPullRequest(_) => None,
        }
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionAgentWrite {
    pub repository: String,
    pub work: CompanionAgentWork,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum CompanionAgentWork {
    StartRun { task: CompanionAgentTask, account: Option<String> },
    StartFlow { task: CompanionAgentTask, flow: String, version: u32 },
    PauseRun { run_id: AgentRunId, revision: u64 },
    ResumeRun { run_id: AgentRunId, revision: u64 },
    StopFlow { execution: String, revision: u64 },
    ResumeFlow { execution: String, revision: u64 },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionAgentTask {
    pub title: String,
    pub instructions: String,
    pub branch: String,
    pub branch_head: String,
    pub stamp: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CompanionAgentPlace {
    NotAllowed,
    NotChosen,
    Computer,
    MicroVm,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionAgentOptions {
    pub place: CompanionAgentPlace,
    pub ready: bool,
    pub accounts: Vec<CompanionAgentAccount>,
    pub automatic_paid_by_key: bool,
    pub branches: Vec<CompanionAgentBranch>,
    #[serde(default)]
    pub branch_count: usize,
    pub flows: Vec<CompanionAgentFlow>,
    #[serde(default)]
    pub flow_count: usize,
    pub executions: Vec<CompanionFlowExecution>,
    #[serde(default)]
    pub execution_count: usize,
    pub stamp: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionAgentAccount {
    pub key: String,
    pub name: String,
    pub paid_by_key: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionAgentBranch {
    pub name: String,
    pub head: String,
    pub current: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionAgentFlow {
    pub id: String,
    pub name: String,
    pub version: u32,
    pub on_computer: bool,
    pub paid_by_key: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionFlowExecution {
    pub execution: String,
    pub revision: u64,
    pub interrupted: bool,
    pub flow: String,
    pub title: String,
}

pub const COMPANION_AGENT_START_TARGET: &str = "start agent:";

pub const COMPANION_RUN_ORIGIN: &str = "Phone ";

pub fn without_phone_origin(provider: Option<String>) -> Option<String> {
    provider.filter(|held| !held.starts_with(COMPANION_RUN_ORIGIN))
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionRepositoryWrite {
    pub repository: String,
    pub head: Option<String>,
    pub branch: Option<String>,
    pub work: CompanionRepositoryWork,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum CompanionRepositoryWork {
    Stage { file: Option<String>, seen: String },
    Unstage { file: Option<String>, seen: String },
    Commit { message: String, seen: String },
    Stash { message: Option<String>, untracked: bool, seen: String },
    ApplyStash { stash: String },
    PopStash { stash: String },
    SwitchBranch { target: String, choice: Option<CompanionSwitchChoice> },
    Fetch,
    Pull,
    Push { publish: bool, seen: String },
    Rewrite { rewrite: CompanionRewrite, stamp: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum CompanionRewrite {
    DeleteBranch { reference: String },
    DeleteTag { name: String },
    DeleteStash { stash: String },
    DeleteWorktree { worktree: String },
    Discard { file: Option<String> },
    Rebase { onto: String },
    Restack,
    LeasePush,
}

impl CompanionRewrite {
    pub fn capability(&self) -> CompanionCapability {
        match self {
            Self::LeasePush => CompanionCapability::OverwriteRemote,
            Self::DeleteBranch { .. }
            | Self::DeleteTag { .. }
            | Self::DeleteStash { .. }
            | Self::DeleteWorktree { .. }
            | Self::Discard { .. }
            | Self::Rebase { .. }
            | Self::Restack => CompanionCapability::RewriteRepository,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionRewritePreview {
    pub stamp: String,
    pub head: Option<String>,
    pub branch: Option<String>,
    pub name: String,
    pub target: Option<String>,
    pub merged: Option<bool>,
    pub default_branch: bool,
    #[serde(default)]
    pub protection_unknown: bool,
    pub count: u64,
    pub more: bool,
    pub files: Vec<String>,
    pub commits: Vec<CompanionRewriteCommit>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionRewriteCommit {
    pub subject: String,
    pub author: Option<String>,
}

pub const COMPANION_FILE_STAGING_TARGET: &str = "single file:";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CompanionSwitchChoice {
    TakeAlong,
    Stash,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionWorkspace {
    pub head: Option<String>,
    pub branch: Option<String>,
    pub upstream: Option<String>,
    pub push_target: Option<CompanionPushTarget>,
    pub ahead: Option<u32>,
    pub behind: Option<u32>,
    pub files: Vec<CompanionWorkFile>,
    pub count: u64,
    pub files_seen: String,
    pub staged_seen: String,
    pub blocker: Option<CompanionWorkBlocker>,
    pub may_change: bool,
    pub may_sync: bool,
    #[serde(default)]
    pub may_rewrite: bool,
    #[serde(default)]
    pub may_overwrite: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionPushTarget {
    pub remote: String,
    pub branch: String,
    pub seen: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CompanionWorkNote {
    PushedWithoutUpstream,
    SwitchedStashKept,
    HookReported,
    SwitchedStashEntryKept,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionWorkFile {
    pub key: String,
    pub path: String,
    pub staged: bool,
    pub unstaged: bool,
    pub untracked: bool,
    pub conflicted: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CompanionWorkBlocker {
    OperationInProgress,
    DetachedHead,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionPullRequestWrite {
    pub repository: String,
    pub number: u64,
    pub head: String,
    pub change: CompanionChange,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum CompanionChange {
    RerunFailed,
    SetDraft { draft: bool },
    AddReviewer { login: String },
    RemoveReviewer { login: String },
    AddLabel { label: String },
    RemoveLabel { label: String },
    Merge { method: ProviderMergeMethod, target_branch: String },
    SetText { title: String, body: String, stamp: String },
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionNewPullRequest {
    pub repository: String,
    pub source: String,
    pub target: String,
    pub title: String,
    pub body: String,
    pub draft: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum CompanionPullText {
    Whole { title: String, body: String, stamp: String },
    OnComputer,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionPullBranches {
    pub names: Vec<String>,
    pub default_target: Option<String>,
    pub may_create: bool,
    pub cut: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionPullRequest {
    pub head: String,
    pub state: PrQueryState,
    pub draft: bool,
    pub source_branch: String,
    pub target_branch: String,
    pub auto_merge: bool,
    pub may_manage: bool,
    pub may_merge: bool,
    pub can_rerun: bool,
    pub checks_green: bool,
    pub check_count: usize,
    pub checks: Vec<CompanionCheck>,
    pub reviewers: Vec<String>,
    #[serde(default)]
    pub reviewer_count: usize,
    pub labels: Vec<String>,
    #[serde(default)]
    pub label_count: usize,
    pub merge_methods: Vec<ProviderMergeMethod>,
    pub merge_blocker: Option<CompanionMergeBlocker>,
    #[serde(default)]
    pub text: Option<CompanionPullText>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionCheck {
    pub name: String,
    pub state: CheckOutcome,
    pub seconds: Option<u64>,
    pub log: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CompanionMergeBlocker {
    NotOpen,
    Draft,
    HeadChanged,
    FilesNotLoaded,
    ChecksNotGreen,
    Provider,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionJobLog {
    pub lines: Vec<String>,
    pub missing_before: bool,
    pub missing_after: bool,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionReviewWrite {
    pub repository: String,
    pub number: u64,
    pub head: String,
    pub write: CompanionWrite,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum CompanionWrite {
    Reply {
        thread: String,
        body: String,
    },
    Resolve {
        thread: String,
        resolved: bool,
    },
    Edit {
        comment: String,
        body: String,
    },
    Delete {
        comment: String,
    },
    Comment {
        anchor: CompanionAnchor,
        body: String,
    },
    AddDraft {
        anchor: CompanionAnchor,
        body: String,
    },
    EditDraft {
        comment: String,
        body: String,
        revision: String,
    },
    RemoveDraft {
        comment: String,
        revision: String,
    },
    Submit {
        verdict: CompanionVerdict,
        body: String,
        revision: Option<String>,
        #[serde(default)]
        merge_shown: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionAnchor {
    pub path: String,
    pub old_side: bool,
    pub line: u32,
    pub start: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CompanionVerdict {
    Comment,
    Approve,
    RequestChanges,
}

impl CompanionVerdict {
    pub fn approves(self) -> Option<bool> {
        match self {
            Self::Comment => None,
            Self::Approve => Some(true),
            Self::RequestChanges => Some(false),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionWriting {
    pub comment_now: bool,
    pub draft: Option<CompanionDraft>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionDraft {
    pub revision: String,
    pub head: String,
    pub locked: bool,
    pub comment_count: usize,
    pub comments: Vec<CompanionDraftComment>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionDraftComment {
    pub id: String,
    pub anchor: CompanionAnchor,
    pub body: String,
    pub editable: bool,
    pub outdated: bool,
    pub cut: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionActionRecord {
    pub device: String,
    pub fingerprint: String,
    pub name: String,
    pub sequence: u64,
    pub capability: CompanionCapability,
    pub approve: Option<bool>,
    pub target: String,
    pub at_ms: i64,
    pub outcome: CompanionOutcome,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CompanionOutcome {
    Started,
    Done,
    Failed { code: String },
    Noted { note: CompanionWorkNote },
    RunStarted { run_id: AgentRunId },
    FlowStarted { execution: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum CompanionReply {
    Waiting,
    Paired {
        host: String,
        #[serde(deserialize_with = "known_capabilities")]
        capabilities: BTreeSet<CompanionCapability>,
    },
    Repositories {
        repositories: Vec<CompanionRepository>,
    },
    Status {
        status: CompanionStatus,
    },
    Worktrees {
        worktrees: Vec<CompanionWorktree>,
        #[serde(default)]
        count: usize,
    },
    Runs {
        #[serde(deserialize_with = "known_runs")]
        runs: CompanionRuns,
    },
    Reviews {
        reviews: Vec<CompanionReview>,
        #[serde(default)]
        count: usize,
    },
    ReviewSummary {
        summary: CompanionReviewSummary,
    },
    ReviewFile {
        file: CompanionFileDiff,
    },
    PullRequest {
        pull_request: CompanionPullRequest,
    },
    JobLog {
        log: CompanionJobLog,
    },
    ReviewerCandidates {
        candidates: Vec<ProviderReviewerCandidate>,
    },
    PullRequestBranches {
        branches: CompanionPullBranches,
    },
    Inbox {
        inbox: CompanionInbox,
    },
    Dashboard {
        dashboard: CompanionDashboard,
    },
    Issues {
        issues: CompanionIssueList,
    },
    Issue {
        issue: CompanionIssue,
    },
    History {
        history: CompanionHistory,
    },
    Changes {
        changes: CompanionChanges,
    },
    Refs {
        refs: CompanionRefs,
    },
    Stashes {
        stashes: CompanionStashes,
    },
    Workspace {
        workspace: CompanionWorkspace,
    },
    Approvals {
        approvals: Vec<CompanionApproval>,
        #[serde(default)]
        count: usize,
    },
    PendingToolCalls {
        calls: Vec<CompanionToolCall>,
    },
    Device {
        device: CompanionDeviceInfo,
    },
    Actions {
        actions: Vec<CompanionActionRecord>,
        #[serde(default)]
        count: usize,
    },
    Run {
        run: CompanionRun,
    },
    Step {
        step: CompanionRunStep,
    },
    LiveOutput {
        text: String,
    },
    Output {
        text: String,
    },
    Accepted,
    Refused {
        code: String,
    },
    RewritePreview {
        preview: CompanionRewritePreview,
    },
    AgentOptions {
        options: CompanionAgentOptions,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionHistoryCursor {
    pub tip: String,
    pub snapshot: String,
    pub position: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionCommit {
    pub id: String,
    pub subject: String,
    pub author: String,
    pub at_seconds: Option<i64>,
    pub names: Vec<String>,
    #[serde(default)]
    pub name_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionHistory {
    pub branch: Option<String>,
    pub commits: Vec<CompanionCommit>,
    pub next: Option<CompanionHistoryCursor>,
    #[serde(default)]
    pub cut: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionChanges {
    pub commit: CompanionCommit,
    pub message: String,
    pub files: Vec<CompanionReviewFile>,
    pub file_count: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionBranch {
    pub reference: String,
    pub name: String,
    pub remote: bool,
    pub current: bool,
    pub ahead: Option<u32>,
    pub behind: Option<u32>,
    pub upstream: Option<String>,
    pub worktree: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionRefs {
    pub branches: Vec<CompanionBranch>,
    pub branch_count: usize,
    pub tags: Vec<String>,
    pub tag_count: usize,
    #[serde(default)]
    pub tags_more: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionStashes {
    pub stashes: Vec<CompanionCommit>,
    pub count: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CompanionInboxReason {
    ReviewRequested,
    Authored,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionInboxItem {
    pub repository: Option<String>,
    pub repository_name: String,
    pub number: u64,
    pub title: String,
    pub author: Option<String>,
    pub reason: CompanionInboxReason,
    pub draft: bool,
    pub failing_checks: Option<u64>,
    pub updated_at_seconds: Option<i64>,
    pub stored: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionInbox {
    pub items: Vec<CompanionInboxItem>,
    pub total: usize,
    pub next: Option<u32>,
    pub never_loaded: bool,
    pub problem: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CompanionRepositoryState {
    Loading,
    Ready,
    Stale,
    Unavailable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionDashboardRow {
    pub repository: String,
    pub name: String,
    pub state: CompanionRepositoryState,
    pub branch: Option<String>,
    pub changed: usize,
    pub conflicted: usize,
    pub ahead: Option<u32>,
    pub behind: Option<u32>,
    pub failing_checks: usize,
    pub waiting_reviews: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionDashboard {
    pub repositories: Vec<CompanionDashboardRow>,
    pub more: bool,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionIssueQuery {
    pub repository: String,
    pub closed: bool,
    pub mine: bool,
    pub search: String,
    pub from: u32,
    pub refresh: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionIssueRow {
    pub tracker: Option<String>,
    pub key: String,
    pub title: String,
    pub open: bool,
    pub state: Option<String>,
    pub assignees: Vec<String>,
    pub updated_at_seconds: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionIssueList {
    pub issues: Vec<CompanionIssueRow>,
    pub total: usize,
    pub next: Option<u32>,
    pub more_at_source: bool,
    pub never_loaded: bool,
    pub offers_closed: bool,
    pub problem: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionIssueComment {
    pub author: Option<String>,
    pub body: String,
    pub at_seconds: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionIssueMove {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionIssue {
    pub row: CompanionIssueRow,
    pub author: Option<String>,
    pub description: Option<String>,
    pub comments: Vec<CompanionIssueComment>,
    pub missing_comments: bool,
    pub can_comment: bool,
    pub moves: Vec<CompanionIssueMove>,
    #[serde(default)]
    pub move_count: usize,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionIssueWrite {
    pub repository: String,
    pub tracker: Option<String>,
    pub key: String,
    pub change: CompanionIssueChange,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum CompanionIssueChange {
    Comment { body: String },
    Move { id: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionRepository {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionStatus {
    pub branch: Option<String>,
    pub head: Option<String>,
    pub ahead: Option<u32>,
    pub behind: Option<u32>,
    pub changed: usize,
    pub conflicted: usize,
    pub staged: usize,
    pub unstaged: usize,
    pub files: Vec<CompanionFile>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionFile {
    pub path: String,
    pub conflicted: bool,
    pub staged: bool,
    pub unstaged: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionWorktree {
    #[serde(default)]
    pub key: String,
    pub name: String,
    pub branch: Option<String>,
    pub locked: bool,
    pub current: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionRun {
    pub id: AgentRunId,
    pub title: Option<String>,
    pub kind: RunKind,
    pub state: RunState,
    pub revision: u64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionRunStep {
    pub sequence: u64,
    pub kind: RunStepKind,
    pub state: RunStepState,
    pub started_at_ms: i64,
    pub finished_at_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionApproval {
    pub execution: String,
    pub revision: u64,
    pub state: FlowExecutionState,
    pub repository: String,
    pub flow: String,
    pub title: String,
    pub target_branch: String,
    pub updated_at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionToolCall {
    pub call_id: String,
    pub repository: String,
    pub run_id: AgentRunId,
    pub run_title: Option<String>,
    pub fence: u64,
    pub sequence: u64,
    pub tool: GitVaneTool,
    pub argument_sha256: String,
    pub arguments: String,
    pub hidden_characters: usize,
    pub asked_at_ms: i64,
    pub deadline_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionReview {
    pub number: u64,
    pub title: String,
    pub author: Option<String>,
    pub state: PrQueryState,
    pub decision: Option<PrReviewDecision>,
    pub updated_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionReviewSummary {
    pub review: CompanionReview,
    pub head: String,
    pub file_count: usize,
    pub files: Vec<CompanionReviewFile>,
    pub comment_count: usize,
    pub comments: Vec<CompanionReviewComment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default)]
    pub files_loading: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub writing: Option<CompanionWriting>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionFileDiff {
    pub path: String,
    pub previous_path: Option<String>,
    pub kind: DiffFileStatus,
    pub additions: Option<u64>,
    pub deletions: Option<u64>,
    pub content: CompanionDiffContent,
    pub lines: Vec<CompanionDiffLine>,
    pub next: Option<u64>,
    pub comments: Vec<CompanionFileComment>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CompanionDiffContent {
    Text,
    Binary,
    Unchanged,
    Omitted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionDiffLine {
    pub kind: CompanionDiffLineKind,
    pub old: Option<u32>,
    pub new: Option<u32>,
    pub text: String,
    pub cut: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CompanionDiffLineKind {
    Hunk,
    Context,
    Addition,
    Deletion,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionFileComment {
    pub comment: CompanionReviewComment,
    pub old_side: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionReviewFile {
    #[serde(default)]
    pub key: String,
    pub path: String,
    pub kind: DiffFileStatus,
    pub additions: Option<u64>,
    pub deletions: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CompanionReviewComment {
    pub author: String,
    pub body: String,
    pub path: Option<String>,
    pub line: Option<u64>,
    pub thread: Option<String>,
    pub resolved: Option<bool>,
    pub created_at: String,
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub can_reply: bool,
    #[serde(default)]
    pub can_resolve: bool,
    #[serde(default)]
    pub can_edit: bool,
    #[serde(default)]
    pub can_delete: bool,
}

#[derive(Clone, PartialEq, Eq)]
pub struct PairingLink {
    pub node: String,
    pub secret: String,
    pub host: String,
    pub relay: Option<String>,
    pub addresses: Vec<SocketAddr>,
}

impl fmt::Debug for PairingLink {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("PairingLink").field("node", &self.node).finish_non_exhaustive()
    }
}

impl PairingLink {
    pub fn url(&self) -> Result<String> {
        let addresses = self.addresses.iter().map(ToString::to_string).collect::<Vec<_>>();
        let fields = [
            ("v", PAIRING_VERSION),
            ("node", self.node.as_str()),
            ("secret", self.secret.as_str()),
            ("name", self.host.as_str()),
        ];
        let routes = self.relay.iter().map(|relay| ("relay", relay.as_str()));
        let direct = addresses.iter().map(|address| ("addr", address.as_str()));
        Url::parse_with_params(PAIRING_URL, fields.into_iter().chain(routes).chain(direct))
            .map(Into::into)
            .map_err(|_| Error::Companion { reason: CompanionRejection::CodeUnavailable })
    }

    pub fn parse(text: &str) -> Result<Self> {
        let invalid = || Error::Companion { reason: CompanionRejection::LinkInvalid };
        let query = text
            .trim()
            .strip_prefix(PAIRING_URL)
            .and_then(|rest| rest.strip_prefix(PAIRING_QUERY))
            .filter(|_| text.len() <= MAX_PAIRING_LINK_BYTES)
            .filter(|query| !query.contains(PAIRING_FRAGMENT))
            .ok_or_else(invalid)?;
        let fields = form_urlencoded::parse(query.as_bytes()).collect::<Vec<_>>();
        let mut versions = fields.iter().filter(|(key, _)| key == "v");
        match (versions.next(), versions.next()) {
            (Some((_, version)), None) if version == PAIRING_VERSION => {}
            (Some(_), None) => {
                return Err(Error::Companion { reason: CompanionRejection::LinkUnsupported });
            }
            _ => return Err(invalid()),
        }
        let [mut node, mut secret, mut host, mut relay] = [const { None::<String> }; 4];
        let mut addresses = Vec::new();
        for (key, value) in fields {
            let single = match key.as_ref() {
                "v" => continue,
                "addr" => {
                    addresses.push(value.parse::<SocketAddr>().map_err(|_| invalid())?);
                    continue;
                }
                "node" => &mut node,
                "secret" => &mut secret,
                "name" => &mut host,
                "relay" => &mut relay,
                _ => return Err(invalid()),
            };
            if single.replace(value.into_owned()).is_some() {
                return Err(invalid());
            }
        }
        let relayed = relay.as_deref().is_none_or(valid_relay_scheme);
        if !relayed
            || addresses.len() > MAX_PAIRING_ADDRESSES
            || (relay.is_none() && addresses.is_empty())
        {
            return Err(invalid());
        }
        Ok(Self {
            node: node.filter(|node| valid_sha256_hex(node)).ok_or_else(invalid)?,
            secret: secret.filter(|secret| valid_sha256_hex(secret)).ok_or_else(invalid)?,
            host: host
                .map(|host| bounded_line(&host, MAX_COMPANION_TEXT_CHARACTERS))
                .filter(|host| !host.is_empty())
                .ok_or_else(invalid)?,
            relay,
            addresses,
        })
    }
}
