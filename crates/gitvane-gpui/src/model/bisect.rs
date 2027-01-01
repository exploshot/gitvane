use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use providers::contract::capability::CapabilityOutcome;
use providers::contract::commit_pull_requests::{CommitPullRequest, CommitPullRequests};
use shared_errors::{BisectRejection, Error};
use shared_types::RepositoryAgentChoice;
use shared_types::bisect::{
    BisectOrigin, BisectPhase, BisectPreview, BisectRequest, BisectState, BisectVerdict,
};
use texts::Label;

use workspace_runtime::mutations::HeadState;

use super::LoadGate;
use crate::copy;
use crate::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BisectMarkKind {
    Possible,
    Current,
    Good,
    Bad,
    Skipped,
}

impl BisectMarkKind {
    pub fn hint(self) -> ::texts::Text {
        match self {
            Self::Possible => copy::BISECT_MARK_POSSIBLE,
            Self::Current => copy::BISECT_MARK_CURRENT,
            Self::Good => copy::BISECT_MARK_GOOD,
            Self::Bad => copy::BISECT_MARK_BAD,
            Self::Skipped => copy::COMMON_SKIPPED,
        }
    }
}

#[derive(Default, Clone)]
pub struct BisectMarks {
    possible: Arc<HashSet<String>>,
    other: HashMap<String, BisectMarkKind>,
}

impl BisectMarks {
    pub fn is_empty(&self) -> bool {
        self.possible.is_empty() && self.other.is_empty()
    }

    pub fn get(&self, sha: &str) -> Option<BisectMarkKind> {
        if let Some(kind) = self.other.get(sha) {
            return Some(*kind);
        }
        self.possible.contains(sha).then_some(BisectMarkKind::Possible)
    }
}

pub fn bisect_marks(state: &BisectState, possible: Arc<HashSet<String>>) -> BisectMarks {
    let mut other = HashMap::new();
    for candidate in &state.candidates {
        other.insert(candidate.clone(), BisectMarkKind::Possible);
    }
    for mark in &state.marks {
        let kind = match mark.verdict {
            BisectVerdict::Good => BisectMarkKind::Good,
            BisectVerdict::Bad => BisectMarkKind::Bad,
            BisectVerdict::Skip => BisectMarkKind::Skipped,
            BisectVerdict::Next | BisectVerdict::TakeBack => continue,
        };
        other.insert(mark.commit_oid.clone(), kind);
    }
    if let Some(current) = &state.current {
        other.insert(current.clone(), BisectMarkKind::Current);
    }
    BisectMarks { possible, other }
}

fn possible_range_fingerprint(state: &BisectState) -> String {
    format!(
        "{}|{:?}|{:?}|{}|{:?}",
        state.bad.join(","),
        state.good,
        state.skipped,
        state.first_parent,
        state.paths
    )
}

fn possible_query(state: &BisectState) -> Option<PossibleBisectQuery> {
    Some(PossibleBisectQuery {
        bad: state.bad.first()?.clone(),
        good: state.good.clone(),
        skipped: state.skipped.clone(),
        first_parent: state.first_parent,
        paths: state.paths.clone()?,
    })
}

#[derive(Default)]
pub struct BisectPossibleRange {
    fingerprint: Option<String>,
    possible: Arc<HashSet<String>>,
    loads: LoadGate,
}

impl BisectPossibleRange {
    pub fn possible(&self) -> Arc<HashSet<String>> {
        Arc::clone(&self.possible)
    }

    pub fn refresh(&mut self, state: Option<&BisectState>) -> Option<(u64, PossibleBisectQuery)> {
        let testing = state.filter(|state| matches!(state.phase, BisectPhase::Testing));
        let query = testing.and_then(possible_query);
        let (Some(state), Some(query)) = (testing, query) else {
            self.clear();
            return None;
        };
        let fingerprint = possible_range_fingerprint(state);
        if self.fingerprint.as_deref() == Some(fingerprint.as_str()) {
            return None;
        }
        self.fingerprint = Some(fingerprint);
        Some((self.loads.begin(), query))
    }

    fn clear(&mut self) {
        if self.fingerprint.take().is_some() {
            self.loads.begin();
            self.possible = Arc::new(HashSet::new());
        }
    }

    pub fn resolve(
        &mut self,
        generation: u64,
        outcome: Result<Vec<String>, Error>,
    ) -> Option<Error> {
        if !self.loads.admits(generation) {
            return None;
        }
        match outcome {
            Ok(commits) => {
                self.possible = Arc::new(commits.into_iter().collect());
                None
            }
            Err(Error::Bisect { reason: BisectRejection::TooManyPossibleCommits }) => {
                self.possible = Arc::new(HashSet::new());
                None
            }
            Err(error) => {
                self.clear();
                Some(error)
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct PossibleBisectQuery {
    pub bad: String,
    pub good: Vec<String>,
    pub skipped: Vec<String>,
    pub first_parent: bool,
    pub paths: Vec<String>,
}

pub fn primary_bisect<'a>(
    states: &'a [BisectState],
    open_path: &str,
) -> Option<(&'a BisectState, usize)> {
    let found = states
        .iter()
        .position(|state| state.worktree_path == open_path)
        .or_else(|| states.iter().position(|state| state.origin == BisectOrigin::Own));
    let index = match found {
        Some(index) => index,
        None if states.is_empty() => return None,
        None => 0,
    };
    Some((&states[index], states.len() - 1))
}

pub fn bisect_verdict_label(verdict: BisectVerdict) -> ::texts::Text {
    match verdict {
        BisectVerdict::Good => copy::BISECT_GOOD,
        BisectVerdict::Bad => copy::BISECT_BAD,
        BisectVerdict::Skip => copy::COMMON_SKIP,
        BisectVerdict::Next => copy::BISECT_BAR_TESTING,
        BisectVerdict::TakeBack => copy::BISECT_TAKE_BACK,
    }
}

pub fn own_bisect_worktree_paths(states: &[BisectState]) -> std::collections::HashSet<&str> {
    states
        .iter()
        .filter(|state| state.origin == BisectOrigin::Own)
        .map(|state| state.worktree_path.as_str())
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BisectBarAction {
    Good,
    Bad,
    Skip,
    Next,
    TakeBack,
    Reveal,
    OpenWorktree,
    ViewResult,
    Stop,
    Automatic,
}

#[derive(Debug, Clone)]
pub enum BisectPreviewAction {
    Good(String),
    Bad(String),
    Swap,
    ToggleFirstParent,
    Paths(String),
    Start,
    Cancel,
}

#[derive(Debug, Clone)]
pub enum BisectResultAction {
    Revert(String),
    ConfirmRevert,
    CancelRevert,
    Open(String),
    CopyReport,
    RetryPullRequests,
    Stop,
    Close,
    ChooseCandidate(String),
}

#[derive(Debug, Clone, Copy)]
pub struct BisectCommitRef<'a> {
    pub oid: &'a str,
    pub subject: &'a str,
    pub author: &'a str,
    pub date: &'a str,
}

pub struct BisectBarView<'a> {
    pub worktree_path: &'a str,
    pub origin: BisectOrigin,
    pub line: String,
    pub current: Option<BisectCommitRef<'a>>,
    pub steps_left: Option<String>,
    pub more: Option<String>,
    pub busy: bool,
    pub offers: &'static [BisectBarAction],
}

const TESTING_ACTIONS: &[BisectBarAction] = &[
    BisectBarAction::Good,
    BisectBarAction::Bad,
    BisectBarAction::Skip,
    BisectBarAction::TakeBack,
    BisectBarAction::OpenWorktree,
    BisectBarAction::Stop,
];
const OWN_TESTING_ACTIONS: &[BisectBarAction] = &[
    BisectBarAction::Good,
    BisectBarAction::Bad,
    BisectBarAction::Skip,
    BisectBarAction::TakeBack,
    BisectBarAction::OpenWorktree,
    BisectBarAction::Automatic,
    BisectBarAction::Stop,
];
const OFF_COMMIT_ACTIONS: &[BisectBarAction] =
    &[BisectBarAction::Next, BisectBarAction::OpenWorktree, BisectBarAction::Stop];
const OPEN_ONLY_ACTIONS: &[BisectBarAction] =
    &[BisectBarAction::OpenWorktree, BisectBarAction::Stop];
const STOP_ONLY_ACTIONS: &[BisectBarAction] = &[BisectBarAction::Stop];
const FIXED_SINCE_ACTIONS: &[BisectBarAction] = &[BisectBarAction::TakeBack, BisectBarAction::Stop];
const RESULT_ACTIONS: &[BisectBarAction] =
    &[BisectBarAction::ViewResult, BisectBarAction::TakeBack, BisectBarAction::Stop];

pub fn bisect_bar<'a>(
    state: &'a BisectState,
    current: Option<BisectCommitRef<'a>>,
    more: usize,
    busy: bool,
) -> BisectBarView<'a> {
    let more = (more > 0).then(|| copy::bisect_bar_more_running(more));
    let (line, offers): (String, &'static [BisectBarAction]) = match &state.phase {
        BisectPhase::Found { .. } => (copy::BISECT_RESULT_TITLE.to_owned(), RESULT_ACTIONS),
        BisectPhase::Ambiguous => (copy::BISECT_RESULT_AMBIGUOUS_TITLE.to_owned(), RESULT_ACTIONS),
        BisectPhase::FixedSince { .. } => {
            (copy::BISECT_BAR_FIXED_SINCE.to_owned(), FIXED_SINCE_ACTIONS)
        }
        BisectPhase::NeedsGood => {
            (copy::COMMON_MARK_THE_CURRENT_COMMIT_GOOD_OR.to_owned(), TESTING_ACTIONS)
        }
        BisectPhase::NeedsBad => {
            (copy::COMMON_MARK_THE_CURRENT_COMMIT_GOOD_OR.to_owned(), TESTING_ACTIONS)
        }
        BisectPhase::OffCommit => (copy::BISECT_BAR_OFF_COMMIT.to_owned(), OFF_COMMIT_ACTIONS),
        BisectPhase::Leftover => (copy::BISECT_BAR_LEFTOVER.to_owned(), OPEN_ONLY_ACTIONS),
        BisectPhase::WithoutCheckout => {
            (copy::BISECT_BAR_WITHOUT_CHECKOUT.to_owned(), STOP_ONLY_ACTIONS)
        }
        BisectPhase::Unreadable { .. } => {
            (copy::BISECT_BAR_UNREADABLE.to_owned(), STOP_ONLY_ACTIONS)
        }
        BisectPhase::Testing => (
            copy::BISECT_BAR_TESTING.to_owned(),
            match state.origin {
                BisectOrigin::Own => OWN_TESTING_ACTIONS,
                BisectOrigin::Other | BisectOrigin::Unknown => TESTING_ACTIONS,
            },
        ),
    };
    BisectBarView {
        worktree_path: &state.worktree_path,
        origin: state.origin,
        line,
        current,
        steps_left: match state.phase {
            BisectPhase::Testing => state.steps_left.map(copy::bisect_bar_steps_left),
            _ => None,
        },
        more,
        busy,
        offers,
    }
}

#[derive(Debug, Clone)]
pub enum BisectResultView<'a> {
    Found { commit: String },
    Ambiguous { candidates: &'a [String] },
    FixedSince { merge_base: String },
}

pub fn bisect_result(state: &BisectState) -> Option<BisectResultView<'_>> {
    match &state.phase {
        BisectPhase::Found { commit } => Some(BisectResultView::Found { commit: commit.clone() }),
        BisectPhase::Ambiguous => {
            Some(BisectResultView::Ambiguous { candidates: &state.candidates })
        }
        BisectPhase::FixedSince { merge_base } => {
            Some(BisectResultView::FixedSince { merge_base: merge_base.clone() })
        }
        _ => None,
    }
}

fn result_key(state: &BisectState) -> Option<String> {
    match &state.phase {
        BisectPhase::Found { commit } => Some(format!("found:{commit}")),
        BisectPhase::Ambiguous => Some(format!("ambiguous:{}", state.candidates.join(","))),
        BisectPhase::FixedSince { merge_base } => Some(format!("fixed:{merge_base}")),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BisectStopStage {
    Confirm,
    Dirty { modified: usize, untracked: usize },
}

#[derive(Debug, Clone)]
pub enum CommitPullRequestsOutcome {
    Found(Vec<CommitPullRequest>),
    NotFound,
    NotConnected,
    Unsupported,
    Failed,
}

impl CommitPullRequestsOutcome {
    pub fn line(&self) -> Option<::texts::Text> {
        match self {
            Self::Found(_) => None,
            Self::NotFound => Some(copy::BISECT_RESULT_PULL_REQUEST_NOT_FOUND),
            Self::NotConnected => Some(copy::BISECT_RESULT_PULL_REQUEST_NOT_CONNECTED),
            Self::Unsupported => Some(copy::BISECT_RESULT_PULL_REQUEST_UNSUPPORTED),
            Self::Failed => Some(copy::BISECT_RESULT_PULL_REQUEST_FAILED),
        }
    }
}

impl From<CapabilityOutcome<CommitPullRequests>> for CommitPullRequestsOutcome {
    fn from(outcome: CapabilityOutcome<CommitPullRequests>) -> Self {
        match outcome {
            CapabilityOutcome::Available(requests) if requests.requests.is_empty() => {
                Self::NotFound
            }
            CapabilityOutcome::Available(requests) => Self::Found(requests.requests),
            CapabilityOutcome::Unavailable { .. } => Self::Unsupported,
        }
    }
}

#[derive(Default)]
pub struct BisectPreviewForm {
    pub open: bool,
    pub good: String,
    pub bad: String,
    pub first_parent: bool,
    pub paths: String,
    pub preview: Option<Result<BisectPreview, String>>,
    pub starting: bool,
}

impl BisectPreviewForm {
    pub fn open_with(&mut self, good: String, bad: String) {
        *self = Self { open: true, good, bad, ..Self::default() };
    }

    pub fn close(&mut self) {
        *self = Self::default();
    }

    pub fn paths(&self) -> Vec<String> {
        self.paths
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(str::to_owned)
            .collect()
    }

    pub fn request(&self) -> Option<BisectRequest> {
        let good = self.good.trim();
        let bad = self.bad.trim();
        if good.is_empty() || bad.is_empty() {
            return None;
        }
        Some(BisectRequest {
            good: good.to_owned(),
            bad: bad.to_owned(),
            first_parent: self.first_parent,
            paths: self.paths(),
        })
    }
}

#[derive(Default)]
pub struct BisectModel {
    pub preview: BisectPreviewForm,
    preview_loads: LoadGate,
    pub running: bool,
    pub forced_stop: bool,
    pub result_open: bool,
    result_seen: Option<String>,
    pub selected_candidate: Option<String>,
    pub stop_target: Option<String>,
    pub stop_stage: Option<BisectStopStage>,
    pub revert_confirm: Option<(String, HeadState)>,
    loaded_worktree: Option<String>,
    pub pull_requests: Option<CommitPullRequestsOutcome>,
    pull_requests_for: Option<String>,
    pull_request_loads: LoadGate,
    pub possible_range: BisectPossibleRange,
    pub run: BisectRunModel,
}

impl BisectModel {
    pub fn note_state(&mut self, state: Option<&BisectState>) -> bool {
        let key = state.and_then(result_key);
        let opens = key.is_some() && key != self.result_seen;
        if opens {
            self.result_open = true;
            self.selected_candidate = None;
            self.revert_confirm = None;
        }
        if key.is_none() {
            self.result_open = false;
        }
        self.result_seen = key;
        opens
    }

    pub fn first_load_of(&mut self, worktree_path: &str) -> bool {
        let first = self.loaded_worktree.as_deref() != Some(worktree_path);
        self.loaded_worktree = Some(worktree_path.to_owned());
        first
    }

    pub fn open_result(&mut self) {
        self.result_open = true;
    }

    pub fn close_result(&mut self) {
        self.result_open = false;
        self.revert_confirm = None;
    }

    pub fn choose_candidate(&mut self, sha: String) {
        self.selected_candidate = Some(sha);
    }

    pub fn revert_target<'a>(&'a self, result: &'a BisectResultView<'a>) -> Option<&'a str> {
        match result {
            BisectResultView::Found { commit } => Some(commit.as_str()),
            BisectResultView::Ambiguous { .. } => self.selected_candidate.as_deref(),
            BisectResultView::FixedSince { .. } => None,
        }
    }

    pub fn begin_preview(&mut self) -> u64 {
        self.preview.preview = None;
        self.preview_loads.begin()
    }

    pub fn resolve_preview(&mut self, generation: u64, preview: Result<BisectPreview, String>) {
        if self.preview_loads.admits(generation) {
            self.preview.preview = Some(preview);
        }
    }

    pub fn begin_stop(&mut self, worktree_path: String) {
        self.stop_target = Some(worktree_path);
        self.stop_stage = Some(BisectStopStage::Confirm);
    }

    pub fn cancel_stop(&mut self) {
        self.stop_target = None;
        self.stop_stage = None;
    }

    pub fn begin_pull_request_lookup(&mut self, commit_oid: &str) -> Option<u64> {
        if self.pull_requests_for.as_deref() == Some(commit_oid) {
            return None;
        }
        self.pull_requests_for = Some(commit_oid.to_owned());
        self.pull_requests = None;
        Some(self.pull_request_loads.begin())
    }

    pub fn retry_pull_request_lookup(&mut self) -> u64 {
        self.pull_requests = None;
        self.pull_request_loads.begin()
    }

    pub fn resolve_pull_requests(
        &mut self,
        generation: u64,
        commit_oid: &str,
        outcome: CommitPullRequestsOutcome,
    ) {
        if self.pull_request_loads.admits(generation)
            && self.pull_requests_for.as_deref() == Some(commit_oid)
        {
            self.pull_requests = Some(outcome);
        }
    }
}

pub use shared_types::agent_runtime::IsolationClass as BisectRunLocation;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BisectRunStage {
    Resolving,
    Blocked(&'static str),
    AskAccess,
    Ready(BisectRunLocation),
    Paused { commit_oid: String },
    Running,
    Stopping,
    Stopped { reason: Label },
}

#[derive(Debug, Clone)]
pub enum BisectRunAction {
    PickAccess(RepositoryAgentChoice),
    ConfirmAccess,
    SetCommand(String),
    SetTimeoutSecs(String),
    Start,
    Stop,
    ConfirmPause,
    Back,
    Dismiss,
}

#[derive(Debug, Clone, Default)]
pub struct BisectRunProgressView {
    pub current_commit: Option<String>,
    pub steps_left: Option<u32>,
    pub tested: u32,
    pub output_tail: String,
}

#[derive(Default)]
pub struct BisectRunModel {
    worktree_path: String,
    stage: Option<BisectRunStage>,
    pub command: String,
    pub timeout_secs_text: String,
    picked_access: Option<RepositoryAgentChoice>,
    location: Option<BisectRunLocation>,
    returned_state: Option<BisectState>,
    pub output_scroll: gpui::ScrollHandle,
    access_loads: LoadGate,
    pub progress: BisectRunProgressView,
    cancel: Option<tokio::sync::watch::Sender<bool>>,
}

impl BisectRunModel {
    pub fn is_open(&self) -> bool {
        self.stage.is_some()
    }

    pub fn stage(&self) -> Option<&BisectRunStage> {
        self.stage.as_ref()
    }

    pub fn worktree_path(&self) -> &str {
        &self.worktree_path
    }

    pub fn picked_access(&self) -> Option<RepositoryAgentChoice> {
        self.picked_access
    }

    pub fn open(&mut self, worktree_path: String) -> u64 {
        self.close();
        self.worktree_path = worktree_path;
        self.timeout_secs_text = theme::BISECT_RUN_DEFAULT_TIMEOUT_SECS.to_string();
        self.begin_resolve()
    }

    pub fn begin_resolve(&mut self) -> u64 {
        self.stage = Some(BisectRunStage::Resolving);
        self.access_loads.begin()
    }

    pub fn begin_access_save(&mut self) -> Option<(RepositoryAgentChoice, u64)> {
        if !matches!(self.stage, Some(BisectRunStage::AskAccess)) {
            return None;
        }
        let choice = self.picked_access?;
        Some((choice, self.begin_resolve()))
    }

    pub fn begin_continue(&mut self) -> Option<(String, u64)> {
        let Some(BisectRunStage::Paused { commit_oid }) = self.stage.clone() else {
            return None;
        };
        Some((commit_oid, self.begin_resolve()))
    }

    pub fn awaits(&self, generation: u64) -> bool {
        matches!(self.stage, Some(BisectRunStage::Resolving))
            && self.access_loads.admits(generation)
    }

    pub fn ask_access_again(&mut self) {
        self.stage = Some(BisectRunStage::AskAccess);
    }

    pub fn is_active(&self) -> bool {
        matches!(self.stage, Some(BisectRunStage::Running | BisectRunStage::Stopping))
    }

    pub fn close(&mut self) {
        let access_loads = std::mem::take(&mut self.access_loads);
        *self = Self { access_loads, ..Self::default() };
    }

    pub fn resolve_access(
        &mut self,
        generation: u64,
        resolved: Result<Option<RepositoryAgentChoice>, &'static str>,
    ) -> bool {
        if !self.awaits(generation) {
            return false;
        }
        self.stage = Some(match resolved {
            Ok(Some(RepositoryAgentChoice::OnThisComputer)) => {
                BisectRunStage::Ready(BisectRunLocation::Host)
            }
            Ok(Some(RepositoryAgentChoice::InMicroVm)) => {
                BisectRunStage::Ready(BisectRunLocation::MicroVm)
            }
            Ok(Some(RepositoryAgentChoice::NotAllowed)) => {
                BisectRunStage::Blocked(copy::AGENT_SETUP_NOT_ALLOWED_LINE.as_str())
            }
            Ok(None) => BisectRunStage::AskAccess,
            Err(reason) => BisectRunStage::Blocked(reason),
        });
        if let Some(BisectRunStage::Ready(location)) = self.stage {
            self.location = Some(location);
        }
        true
    }

    pub fn location(&self) -> Option<BisectRunLocation> {
        self.location
    }

    pub fn state_for_run<'a>(&'a self, states: &'a [BisectState]) -> Option<&'a BisectState> {
        let state = states.iter().find(|state| {
            state.origin == BisectOrigin::Own && state.worktree_path == self.worktree_path
        })?;
        match &self.returned_state {
            Some(returned) => Some(returned),
            None => Some(state),
        }
    }

    pub fn pick_access(&mut self, choice: RepositoryAgentChoice) {
        self.picked_access = Some(choice);
    }

    pub fn set_command(&mut self, command: String) {
        self.command = command;
    }

    pub fn set_timeout_secs_text(&mut self, text: String) {
        self.timeout_secs_text = text;
    }

    pub fn timeout_secs(&self) -> Option<u64> {
        let seconds = self.timeout_secs_text.trim().parse::<u64>().ok()?;
        (1..=shared_types::MAX_LOCAL_CHECK_TIMEOUT_SECS).contains(&seconds).then_some(seconds)
    }

    pub fn command(&self) -> Option<&str> {
        let trimmed = self.command.trim();
        (!trimmed.is_empty()).then_some(trimmed)
    }

    pub fn can_start(&self) -> bool {
        self.command().is_some() && self.timeout_secs().is_some()
    }

    pub fn begin_running(&mut self, cancel: tokio::sync::watch::Sender<bool>) {
        self.stage = Some(BisectRunStage::Running);
        self.cancel = Some(cancel);
    }

    pub fn request_stop(&mut self) {
        if let Some(cancel) = &self.cancel {
            cancel.send_replace(true);
            self.stage = Some(BisectRunStage::Stopping);
        }
    }

    pub fn apply_progress(&mut self, current_commit: Option<String>, steps_left: Option<u32>) {
        if current_commit.is_some() {
            self.progress.current_commit = current_commit;
        }
        self.progress.steps_left = steps_left;
    }

    pub fn record_step_finished(&mut self, output_excerpt: &str) {
        self.progress.tested += 1;
        if !output_excerpt.is_empty() {
            self.progress.output_tail = output_excerpt.to_owned();
            self.output_scroll.scroll_to_bottom();
        }
    }

    pub fn pause(&mut self, state: BisectState, commit_oid: String) {
        self.returned_state = Some(state);
        self.cancel = None;
        self.stage = Some(BisectRunStage::Paused { commit_oid });
    }

    pub fn stopped(&mut self, state: BisectState, reason: Label, output: String) {
        self.returned_state = Some(state);
        self.cancel = None;
        self.progress.output_tail = output;
        self.output_scroll.scroll_to_bottom();
        self.stage = Some(BisectRunStage::Stopped { reason });
    }

    pub fn back_to_form(&mut self) {
        if matches!(self.stage, Some(BisectRunStage::Stopped { .. })) {
            self.stage = self.location.map(BisectRunStage::Ready);
        }
    }
}
