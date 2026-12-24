use std::collections::HashMap;

use providers::contract::capability::CapabilityOutcome;
use providers::contract::commit_pull_requests::{CommitPullRequest, CommitPullRequests};
use shared_types::bisect::{
    BisectOrigin, BisectPhase, BisectPreview, BisectRequest, BisectState, BisectVerdict,
};

use super::LoadGate;
use crate::copy;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BisectMarkKind {
    Possible,
    Current,
    Good,
    Bad,
    Skipped,
}

impl BisectMarkKind {
    pub fn hint(self) -> &'static str {
        match self {
            Self::Possible => copy::BISECT_MARK_POSSIBLE,
            Self::Current => copy::BISECT_MARK_CURRENT,
            Self::Good => copy::BISECT_MARK_GOOD,
            Self::Bad => copy::BISECT_MARK_BAD,
            Self::Skipped => copy::BISECT_MARK_SKIPPED,
        }
    }
}

pub type BisectMarks = HashMap<String, BisectMarkKind>;

pub fn bisect_marks(state: &BisectState) -> BisectMarks {
    let mut marks = BisectMarks::new();
    for candidate in &state.candidates {
        marks.insert(candidate.clone(), BisectMarkKind::Possible);
    }
    for mark in &state.marks {
        let kind = match mark.verdict {
            BisectVerdict::Good => BisectMarkKind::Good,
            BisectVerdict::Bad => BisectMarkKind::Bad,
            BisectVerdict::Skip => BisectMarkKind::Skipped,
            BisectVerdict::Next => continue,
        };
        marks.insert(mark.commit_oid.clone(), kind);
    }
    if let Some(current) = &state.current {
        marks.insert(current.clone(), BisectMarkKind::Current);
    }
    marks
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

pub fn bisect_verdict_label(verdict: BisectVerdict) -> &'static str {
    match verdict {
        BisectVerdict::Good => copy::BISECT_GOOD,
        BisectVerdict::Bad => copy::BISECT_BAD,
        BisectVerdict::Skip => copy::BISECT_SKIP,
        BisectVerdict::Next => copy::BISECT_BAR_TESTING,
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
    Reveal,
    OpenWorktree,
    ViewResult,
    Stop,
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
    BisectBarAction::OpenWorktree,
    BisectBarAction::Stop,
];
const OFF_COMMIT_ACTIONS: &[BisectBarAction] =
    &[BisectBarAction::Next, BisectBarAction::OpenWorktree, BisectBarAction::Stop];
const OPEN_ONLY_ACTIONS: &[BisectBarAction] =
    &[BisectBarAction::OpenWorktree, BisectBarAction::Stop];
const STOP_ONLY_ACTIONS: &[BisectBarAction] = &[BisectBarAction::Stop];
const RESULT_ACTIONS: &[BisectBarAction] = &[BisectBarAction::ViewResult, BisectBarAction::Stop];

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
            (copy::BISECT_BAR_FIXED_SINCE.to_owned(), STOP_ONLY_ACTIONS)
        }
        BisectPhase::NeedsGood => (copy::BISECT_BAR_NEEDS_GOOD.to_owned(), TESTING_ACTIONS),
        BisectPhase::NeedsBad => (copy::BISECT_BAR_NEEDS_BAD.to_owned(), TESTING_ACTIONS),
        BisectPhase::OffCommit => (copy::BISECT_BAR_OFF_COMMIT.to_owned(), OFF_COMMIT_ACTIONS),
        BisectPhase::Leftover => (copy::BISECT_BAR_LEFTOVER.to_owned(), OPEN_ONLY_ACTIONS),
        BisectPhase::WithoutCheckout => {
            (copy::BISECT_BAR_WITHOUT_CHECKOUT.to_owned(), STOP_ONLY_ACTIONS)
        }
        BisectPhase::Unreadable { .. } => {
            (copy::BISECT_BAR_UNREADABLE.to_owned(), STOP_ONLY_ACTIONS)
        }
        BisectPhase::Testing => (copy::BISECT_BAR_TESTING.to_owned(), TESTING_ACTIONS),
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
    pub fn line(&self) -> Option<&'static str> {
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
    pub revert_confirm: Option<String>,
    pub pull_requests: Option<CommitPullRequestsOutcome>,
    pull_requests_for: Option<String>,
    pull_request_loads: LoadGate,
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
