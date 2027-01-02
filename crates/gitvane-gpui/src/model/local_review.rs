use crate::symbols;
use shared_errors::{Error, Result};
use shared_types::{
    AgentRunId, LocalCheckRun, LocalCheckStatus, LocalCheckVerdict, LocalPullRequestRecord,
    LocalPullRequestState, LocalReviewAnchorOutcome, LocalReviewAuthor, LocalReviewThread,
    UNREADABLE_PLACE,
};
use std::collections::BTreeSet;
use texts::Caption;
use workspace_runtime::local_agent_review::ReviewCancel;
use workspace_runtime::local_review_bridge::{
    CommentKey, UnverifiedComment, local_review_message, unverified_comments,
};

use super::detail::FileEntry;
use super::provider_review::ReviewAvailability;
use super::rebase::short_oid;
use super::repository::LoadGate;
use super::review_runs::{ReviewRuns, ReviewRunsIntent};
use crate::copy;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingSend {
    pub message: Option<String>,
    pub recipient: String,
    pub run: AgentRunId,
    pub unverified: Vec<UnverifiedComment>,
    pub chosen: BTreeSet<CommentKey>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalReviewSnapshot {
    pub record: LocalPullRequestRecord,
    pub threads: Vec<LocalReviewThread>,
    pub check: Option<LocalCheckRun>,
    pub agent: Option<AgentReviewDigest>,
    pub history: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentSuggestionRow {
    pub id: String,
    pub file_path: String,
    pub line: u32,
    pub old_side: bool,
    pub body: String,
    pub replacement: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentReviewDigest {
    pub api_audit: String,
    pub dependency_audit: String,
    pub suggestions: Vec<AgentSuggestionRow>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergeChoice {
    Merge,
    Squash,
}

super::enum_metadata! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum LocalReviewField {
        Head => (copy::COMMON_HEAD_BRANCH.as_str(), copy::LOCAL_REVIEW_HEAD_PLACEHOLDER.as_str()),
        Target => (copy::COMMON_TARGET_BRANCH.as_str(), copy::LOCAL_REVIEW_TARGET_PLACEHOLDER.as_str()),
        Reply => (copy::LOCAL_REVIEW_REPLY_LABEL.as_str(), copy::LOCAL_REVIEW_REPLY_PLACEHOLDER.as_str()),
    }
    label: &'static str = 0;
    placeholder: &'static str = 1;
}

super::enum_metadata! {
    #[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
    pub enum LocalReviewTab {
        #[default]
        Comments => (copy::COMMON_COMMENTS.as_str(),),
        Agent => (copy::COMMON_AGENT.as_str(),),
        Checks => (copy::COMMON_CHECKS.as_str(),),
    }
    label: &'static str = 0;
}

impl LocalReviewTab {
    pub const ORDERED: [Self; 3] = [Self::Comments, Self::Agent, Self::Checks];
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocalReviewAction {
    SelectTab(LocalReviewTab),
    Close,
    Edit(LocalReviewField, String),
    Menu(Option<LocalReviewField>),
    AdvanceHead,
    RunChecks,
    Ask(MergeChoice),
    ConfirmMerge,
    CancelMerge,
    SelectThread(String),
    ToggleResolved(String),
    SendReply,
    SelectFile(usize),
    ReviseWithAgent,
    CancelAgentRun,
    SettleSuggestion(String, bool),
    AskSend,
    ConfirmSend,
    CancelSend,
    ToggleUnverified(usize),
    Runs(ReviewRunsIntent),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadCommentView {
    pub author: String,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadView {
    pub id: String,
    pub location: String,
    pub resolved: bool,
    pub selected: bool,
    pub comments: Vec<ThreadCommentView>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalReviewMeta {
    pub base: String,
    pub head: String,
    pub state: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckSeverity {
    Passed,
    Caution,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckRowView {
    pub name: String,
    pub status: String,
    pub severity: CheckSeverity,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalReviewView<'a> {
    pub header: String,
    pub meta: LocalReviewMeta,
    pub tab: LocalReviewTab,
    pub check_line: String,
    pub checks: Vec<CheckRowView>,
    pub threads: Vec<ThreadView>,
    pub files: Option<Vec<FileEntry>>,
    pub selected_file: Option<usize>,
    pub head: &'a str,
    pub target: &'a str,
    pub reply: &'a str,
    pub menu: Option<LocalReviewField>,
    pub pending: Option<MergeChoice>,
    pub agent: Option<&'a AgentReviewDigest>,
    pub history: &'a [String],
    pub busy: bool,
    pub agent_running: bool,
    pub runs: &'a ReviewRuns,
    pub sendable: bool,
}

#[derive(Debug, Default)]
pub struct LocalReviewModel {
    runs: ReviewRuns,
    gate: LoadGate,
    id: Option<String>,
    snapshot: Option<LocalReviewSnapshot>,
    head: String,
    target: String,
    reply: String,
    menu: Option<LocalReviewField>,
    selected: Option<String>,
    file: Option<usize>,
    tab: LocalReviewTab,
    failed: bool,
    pending: Option<MergeChoice>,
    sending: Option<PendingSend>,
    busy: bool,
    agent_run: Option<ReviewCancel>,
}

fn required(text: &str, reason: impl Into<Caption>) -> Result<String> {
    let reason: Caption = reason.into();
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err(Error::Validation { reason: reason.to_owned() });
    }
    Ok(trimmed.to_owned())
}

fn check_line(check: Option<&LocalCheckRun>) -> String {
    match check.map(|run| &run.verdict) {
        None => copy::LOCAL_REVIEW_CHECK_NONE.to_owned(),
        Some(LocalCheckVerdict::NotRun) => copy::LOCAL_REVIEW_CHECK_NOT_RUN.to_owned(),
        Some(LocalCheckVerdict::Green) => copy::LOCAL_REVIEW_CHECK_GREEN.to_owned(),
        Some(LocalCheckVerdict::Red { failed }) => {
            copy::local_review_red_checks(failed.join(symbols::LIST_SEPARATOR))
        }
    }
}

fn check_row(name: &str, status: &LocalCheckStatus) -> CheckRowView {
    let (label, severity) = match status {
        LocalCheckStatus::Passed => (copy::COMMON_PASSED.to_owned(), CheckSeverity::Passed),
        LocalCheckStatus::Failed { exit_code } => {
            (copy::local_review_check_failed_exit(exit_code), CheckSeverity::Failed)
        }
        LocalCheckStatus::TeardownFailed { .. } => {
            (copy::LOCAL_REVIEW_CHECK_TEARDOWN_FAILED.to_owned(), CheckSeverity::Failed)
        }
        LocalCheckStatus::TimedOut => {
            (copy::LOCAL_REVIEW_CHECK_TIMED_OUT.to_owned(), CheckSeverity::Caution)
        }
        LocalCheckStatus::Unavailable { .. } => {
            (copy::COMMON_UNAVAILABLE.to_owned(), CheckSeverity::Caution)
        }
        LocalCheckStatus::LaunchFailed { .. } => {
            (copy::LOCAL_REVIEW_CHECK_LAUNCH_FAILED.to_owned(), CheckSeverity::Failed)
        }
    };
    CheckRowView { name: name.to_owned(), status: label, severity }
}

fn state_label(state: LocalPullRequestState) -> ::texts::Text {
    match state {
        LocalPullRequestState::Open => copy::COMMON_OPEN,
        LocalPullRequestState::Closed => copy::COMMON_CLOSED,
    }
}

fn author_label(author: &LocalReviewAuthor) -> String {
    match author {
        LocalReviewAuthor::Human => copy::COMMON_YOU.to_owned(),
        LocalReviewAuthor::Unverified => copy::COMMON_UNKNOWN_AUTHOR.to_owned(),
        LocalReviewAuthor::Agent { name } => name.clone(),
    }
}

fn thread_location(thread: &LocalReviewThread) -> String {
    match &thread.anchor_outcome {
        LocalReviewAnchorOutcome::Orphaned { reason } if reason == UNREADABLE_PLACE => {
            reason.clone()
        }
        LocalReviewAnchorOutcome::Orphaned { .. } => format!(
            "{}{}{}",
            thread.anchor.file_path,
            symbols::LOCAL_REVIEW_OUTDATED_SEPARATOR,
            copy::COMMON_OUTDATED
        ),
        _ => format!(
            "{}{}{}",
            thread.anchor.file_path,
            symbols::LOCAL_REVIEW_LINE_SEPARATOR,
            thread.anchor.line_start
        ),
    }
}

fn thread_view(thread: &LocalReviewThread, selected: bool) -> ThreadView {
    ThreadView {
        id: thread.id.clone(),
        location: thread_location(thread),
        resolved: thread.resolved,
        selected,
        comments: thread
            .comments
            .iter()
            .map(|comment| ThreadCommentView {
                author: author_label(&comment.author),
                body: comment.body.clone(),
            })
            .collect(),
    }
}

impl LocalReviewModel {
    pub fn open(&mut self, id: String) -> u64 {
        let generation = self.gate.begin();
        *self = Self {
            gate: std::mem::take(&mut self.gate),
            id: Some(id),
            busy: self.busy,
            agent_run: self.agent_run.take(),
            ..Self::default()
        };
        generation
    }

    pub fn close(&mut self) {
        self.gate.begin();
        *self = Self {
            gate: std::mem::take(&mut self.gate),
            busy: self.busy,
            agent_run: self.agent_run.take(),
            ..Self::default()
        };
    }

    pub fn id(&self) -> Option<&str> {
        self.id.as_deref()
    }

    pub fn is_open(&self) -> bool {
        self.id.is_some()
    }

    pub fn runs_mut(&mut self) -> &mut ReviewRuns {
        &mut self.runs
    }

    pub fn begin_reload(&mut self) -> Option<(u64, String)> {
        let id = self.id.clone()?;
        self.failed = false;
        Some((self.gate.begin(), id))
    }

    pub fn apply(&mut self, generation: u64, snapshot: LocalReviewSnapshot) -> bool {
        if !self.gate.admits(generation) {
            return false;
        }
        self.selected = self
            .selected
            .take()
            .filter(|id| snapshot.threads.iter().any(|thread| thread.id == *id));
        self.snapshot = Some(snapshot);
        true
    }

    pub fn fail(&mut self, generation: u64) -> bool {
        let admitted = self.gate.admits(generation);
        self.failed = self.failed || admitted;
        admitted
    }

    pub fn availability(&self) -> ReviewAvailability {
        match (&self.snapshot, self.failed) {
            (Some(_), _) => ReviewAvailability::Ready,
            (None, true) => ReviewAvailability::Unavailable,
            (None, false) => ReviewAvailability::Loading,
        }
    }

    pub fn begin_busy(&mut self) -> bool {
        let available = self.snapshot.is_some() && !self.busy;
        if available {
            self.busy = true;
        }
        available
    }

    pub fn is_busy(&self) -> bool {
        self.busy
    }

    pub fn finish_busy(&mut self) {
        self.busy = false;
    }

    pub fn begin_agent_run(&mut self) -> Option<ReviewCancel> {
        if self.snapshot.is_none() || self.agent_run.is_some() {
            return None;
        }
        let cancel = ReviewCancel::default();
        self.agent_run = Some(cancel.clone());
        Some(cancel)
    }

    pub fn finish_agent_run(&mut self) {
        self.agent_run = None;
    }

    pub fn cancel_agent_run(&self) {
        if let Some(cancel) = &self.agent_run {
            cancel.cancel();
        }
    }

    pub fn text(&self, field: LocalReviewField) -> &str {
        match field {
            LocalReviewField::Head => &self.head,
            LocalReviewField::Target => &self.target,
            LocalReviewField::Reply => &self.reply,
        }
    }

    pub fn set_menu(&mut self, menu: Option<LocalReviewField>) {
        self.menu = menu;
    }

    pub fn set_text(&mut self, field: LocalReviewField, text: String) {
        self.menu = None;
        match field {
            LocalReviewField::Head => self.head = text,
            LocalReviewField::Target => self.target = text,
            LocalReviewField::Reply => self.reply = text,
        }
    }

    pub fn select_thread(&mut self, id: String) {
        self.selected = Some(id);
    }

    pub fn select_file(&mut self, index: Option<usize>) {
        self.file = index;
    }

    pub fn select_tab(&mut self, tab: LocalReviewTab) {
        self.tab = tab;
    }

    pub fn selected_file(&self) -> Option<usize> {
        self.file
    }

    pub fn ask(&mut self, choice: MergeChoice) {
        self.pending = Some(choice);
    }

    pub fn cancel_ask(&mut self) {
        self.pending = None;
    }

    pub fn take_ask(&mut self) -> Option<MergeChoice> {
        self.pending.take()
    }

    pub fn pending_suggestions(&self) -> &[AgentSuggestionRow] {
        match self.snapshot.as_ref().and_then(|snapshot| snapshot.agent.as_ref()) {
            Some(digest) => &digest.suggestions,
            None => &[],
        }
    }

    fn threads(&self) -> &[LocalReviewThread] {
        match &self.snapshot {
            Some(snapshot) => &snapshot.threads,
            None => &[],
        }
    }

    fn message(&self, chosen: &BTreeSet<CommentKey>) -> Option<String> {
        local_review_message(self.id.as_deref()?, self.threads(), chosen)
    }

    fn sendable(&self) -> bool {
        !self.runs.entries().is_empty()
            && (self.message(&BTreeSet::new()).is_some()
                || !unverified_comments(self.threads()).is_empty())
    }

    pub fn ask_send(&mut self, id: &str, run: AgentRunId) {
        if self.id.as_deref() != Some(id) {
            return;
        }
        let listed = self.runs.entries().iter().find(|entry| entry.run_id == run);
        let recipient = match listed {
            Some(entry) => entry.label.to_string(),
            None => run.to_hex(),
        };
        let chosen = BTreeSet::new();
        let message = self.message(&chosen);
        let unverified = unverified_comments(self.threads());
        self.sending = (message.is_some() || !unverified.is_empty()).then_some(PendingSend {
            message,
            recipient,
            run,
            unverified,
            chosen,
        });
    }

    pub fn toggle_unverified(&mut self, index: usize) {
        let Some(mut sending) = self.sending.take() else {
            return;
        };
        if let Some(comment) = sending.unverified.get(index)
            && !sending.chosen.remove(&comment.key)
        {
            sending.chosen.insert(comment.key.clone());
        }
        sending.message = self.message(&sending.chosen);
        self.sending = Some(sending);
    }

    pub fn sending(&self) -> Option<&PendingSend> {
        self.sending.as_ref()
    }

    pub fn cancel_send(&mut self) {
        self.sending = None;
    }

    pub fn take_send(&mut self) -> Option<(String, String, AgentRunId)> {
        let message = self.sending.as_ref()?.message.clone()?;
        let sending = self.sending.take()?;
        Some((self.id.clone()?, message, sending.run))
    }

    pub fn record(&self) -> Option<&LocalPullRequestRecord> {
        self.snapshot.as_ref().map(|snapshot| &snapshot.record)
    }

    pub fn advance_draft(&self) -> Result<(LocalPullRequestRecord, String)> {
        let head = required(&self.head, copy::LOCAL_REVIEW_HEAD_REQUIRED)?;
        Ok((self.record_or_missing()?, head))
    }

    pub fn merge_draft(&self) -> Result<(LocalPullRequestRecord, String)> {
        let target = required(&self.target, copy::LOCAL_REVIEW_TARGET_REQUIRED)?;
        Ok((self.record_or_missing()?, target))
    }

    pub fn reply_draft(&self) -> Result<(LocalPullRequestRecord, String, String)> {
        let thread = self.thread_or_required(self.selected.as_deref())?;
        let body = required(&self.reply, copy::LOCAL_REVIEW_REPLY_REQUIRED)?;
        Ok((self.record_or_missing()?, thread.id.clone(), body))
    }

    pub fn resolve_draft(&self, id: &str) -> Result<(LocalPullRequestRecord, String, bool)> {
        let thread = self.thread_or_required(Some(id))?;
        Ok((self.record_or_missing()?, thread.id.clone(), !thread.resolved))
    }

    pub fn settle_draft(
        &self,
        id: &str,
        accept: bool,
    ) -> Result<(LocalPullRequestRecord, String, bool)> {
        let suggestion = self
            .snapshot
            .as_ref()
            .and_then(|snapshot| {
                snapshot.agent.as_ref()?.suggestions.iter().find(|suggestion| suggestion.id == id)
            })
            .ok_or_else(|| Error::Validation {
                reason: copy::LOCAL_REVIEW_AGENT_SUGGESTION_UNAVAILABLE.to_owned(),
            })?;
        Ok((self.record_or_missing()?, suggestion.id.clone(), accept))
    }

    pub fn checks_draft(&self) -> Result<LocalPullRequestRecord> {
        self.record_or_missing()
    }

    fn record_or_missing(&self) -> Result<LocalPullRequestRecord> {
        self.record()
            .cloned()
            .ok_or_else(|| Error::Validation { reason: copy::LOCAL_REVIEW_MISSING.to_owned() })
    }

    fn thread_or_required(&self, id: Option<&str>) -> Result<&LocalReviewThread> {
        id.and_then(|id| self.snapshot.as_ref()?.threads.iter().find(|thread| thread.id == id))
            .ok_or_else(|| Error::Validation {
                reason: copy::LOCAL_REVIEW_THREAD_REQUIRED.to_owned(),
            })
    }

    pub fn view(&self, files: Option<Vec<FileEntry>>) -> Option<LocalReviewView<'_>> {
        let snapshot = self.snapshot.as_ref()?;
        Some(LocalReviewView {
            runs: &self.runs,
            sendable: self.sendable(),
            header: snapshot.record.title.clone(),
            meta: LocalReviewMeta {
                base: short_oid(snapshot.record.base_oid.as_str()),
                head: short_oid(snapshot.record.head_oid.as_str()),
                state: state_label(snapshot.record.state).as_str(),
            },
            tab: self.tab,
            check_line: check_line(snapshot.check.as_ref()),
            checks: snapshot
                .check
                .iter()
                .flat_map(|run| run.checks.iter())
                .map(|result| check_row(&result.name, &result.status))
                .collect(),
            threads: snapshot
                .threads
                .iter()
                .map(|thread| {
                    thread_view(thread, self.selected.as_deref() == Some(thread.id.as_str()))
                })
                .collect(),
            files,
            selected_file: self.file,
            head: &self.head,
            target: &self.target,
            reply: &self.reply,
            menu: self.menu,
            pending: self.pending,
            agent: snapshot.agent.as_ref(),
            history: &snapshot.history,
            busy: self.busy,
            agent_running: self.agent_run.is_some(),
        })
    }
}
