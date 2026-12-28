use std::cmp::Ordering;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, FixedOffset};
use gitvane_core::provider_adapter::ProviderCommentWrite;
use gitvane_core::provider_commands::ReferenceUrls;
use gitvane_core::review_comparison::missing_from_provider;
use gpui::SharedString;
use providers::avatar::AvatarOrigin;
use shared_errors::{Error, Result};
use shared_types::check_outcome::{CheckOutcome, FORK_PIPELINE_NOT_COUNTED};
use shared_types::pr_query::PrQueryState;
use shared_types::provider::{
    ProviderAccount, ProviderActorKind, ProviderAuthorAssociation, ProviderChangeRequest,
    ProviderChangedFile, ProviderCheck, ProviderCommentKind, ProviderCommentPage,
    ProviderCommentPermissions, ProviderDeleteCommentRequest, ProviderDismissReviewRequest,
    ProviderEditCommentRequest, ProviderIssueCommentRequest, ProviderKind, ProviderMinimizeChange,
    ProviderMinimizeRequest, ProviderMinimizedReason, ProviderNewThreadRequest, ProviderPatchGap,
    ProviderPendingReview, ProviderReactRequest, ProviderReactionGroup, ProviderReplyRequest,
    ProviderRepository, ProviderRequestState, ProviderResolveThreadRequest, ProviderReviewAction,
    ProviderReviewComment, ProviderReviewDetail, ProviderReviewDiagnostic,
    ProviderReviewDiagnosticKind, ProviderReviewState, ProviderReviewStatus, ProviderReviewSubmit,
    ProviderReviewThread, ProviderSubmitPendingRequest,
};
use shared_types::review_marks::ReviewMarkSet;
use shared_types::{
    DiffFile, DiffFileStatus, DiffLine, DiffSide, NormalizedPullRequest, ReviewAnalysisScope,
    SuggestionApplyRequest, TrackerIssuePreview, WorkspaceReview,
};
use unicode_segmentation::UnicodeSegmentation;
use workspace_runtime::file_hotspots::FileHotspot;
use workspace_runtime::review_inventory::LocalReviewFile;

use crate::atoms::{AvatarSource, BadgeTone};
use crate::copy;
use crate::element_ids::REPO_PR_ROW_PREFIX;
use crate::messages::escape_control;
use crate::model::change_request_links::link_references;
use crate::model::comment_body::{BodySegment, anchor_segments, body_segments};
use crate::model::diff_sources::ReviewRevisions;
use crate::model::file_tree::{DetailRow, FileTree, TreePath};
use crate::model::issue_ranges::{merged_issue_keys, referenced_issue_keys};
use crate::model::person_picture::{email_picture, login_picture};
use crate::model::pr_list_query::RowFacts;
use crate::model::pull_requests::{
    CiCounts, RowCi, author_picture, checks_ci, row_ci, row_detail, unsuccessful_checks,
};
use crate::model::rebase::short_oid;
use crate::model::recency_cache::RecencyCache;
use crate::model::release::natural;
use crate::model::review_actions::{ReviewForm, ReviewVerdict, refused, verdict_block};
use crate::model::review_drafts::line_in;
use crate::model::reviewer_suggestions::ReviewerPool;
use crate::model::{
    Anchoring, CardThread, CommentRef, DiffEffect, DiffModel, FileEntry, FileStats, HunkLine,
    LineCounts, LoadGate, MarkChange, PillView, PullRequestHead, PullRequestRowDetail,
    PullRequestRowView, ReviewMarks, ReviewMarksSnapshot, ReviewSummary, StatusCode, ThreadAnchor,
    ThreadComposeKind, ThreadSlot, ThreadWrite, TooltipCard, ViewerSignals, WriteKey,
    anchored_original, card_thread_block, parse_hunk, place, state_pill, wrapping_step,
};
use crate::model::{
    Before, Emphasis, SyntaxLanguage, diff_text, recolor_sourced, sourced_emphases, syntax_language,
};
use crate::theme;

fn thread_write_unavailable() -> Error {
    Error::Validation { reason: copy::THREAD_WRITE_UNAVAILABLE.to_owned() }
}

const CHECK_BAR_MIN_PERCENT: f32 = 4.0;
const NAMED_CHECKS_MAX: usize = 5;
const REVIEW_ISSUE_MENU_LIMIT: usize = 50;
const UNPROCESSABLE_STATUS: u16 = 422;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ReviewSideTab {
    #[default]
    Overview,
    Commits,
    Threads,
    Checks,
    Pending,
    Analysis,
}

impl ReviewSideTab {
    pub const ORDERED: [Self; 6] =
        [Self::Overview, Self::Commits, Self::Analysis, Self::Threads, Self::Checks, Self::Pending];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ReviewThreadState {
    Unresolved,
    Resolved,
    Outdated,
    Conversation,
}

impl ReviewThreadState {
    pub const ORDERED: [Self; 4] =
        [Self::Unresolved, Self::Resolved, Self::Outdated, Self::Conversation];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ReviewThreadsStatus {
    #[default]
    Loading,
    Loaded,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewThreadComment {
    pub node_id: Option<String>,
    pub kind: Option<ProviderCommentKind>,
    pub author: SharedString,
    pub picture: Option<AvatarSource>,
    pub bot: bool,
    pub association: Option<ProviderAuthorAssociation>,
    pub created_at: SharedString,
    pub edited: bool,
    pub body: SharedString,
    pub segments: Vec<BodySegment>,
    pub reactions: Vec<ProviderReactionGroup>,
    pub minimized: Option<ProviderMinimizedReason>,
    pub permissions: Option<ProviderCommentPermissions>,
    pub review_state: Option<ProviderReviewState>,
    pub viewer_can_dismiss: bool,
}

impl ReviewThreadComment {
    fn permitted(&self, grant: impl Fn(&ProviderCommentPermissions) -> bool) -> bool {
        self.node_id.is_some() && self.permissions.as_ref().is_some_and(grant)
    }

    pub fn can_react(&self) -> bool {
        self.kind.is_some() && self.permitted(|permissions| permissions.react)
    }

    pub fn can_edit(&self) -> bool {
        self.kind == Some(ProviderCommentKind::ReviewThreadComment)
            && self.permitted(|permissions| permissions.update)
    }

    pub fn can_delete(&self) -> bool {
        self.kind == Some(ProviderCommentKind::ReviewThreadComment)
            && self.permitted(|permissions| permissions.delete)
    }

    pub fn can_dismiss(&self) -> bool {
        self.kind == Some(ProviderCommentKind::ReviewSummary)
            && self.node_id.is_some()
            && self.viewer_can_dismiss
            && matches!(
                self.review_state,
                Some(ProviderReviewState::Approved | ProviderReviewState::ChangesRequested)
            )
    }

    pub fn can_minimize(&self) -> bool {
        self.kind.is_some()
            && self.minimized.is_none()
            && self.permitted(|permissions| permissions.minimize)
    }

    pub fn can_bridge(&self) -> bool {
        self.node_id.is_some() && self.minimized.is_none()
    }

    pub fn is_minimized(&self) -> bool {
        self.minimized.is_some()
    }

    pub fn shows_reactions(&self) -> bool {
        !self.reactions.is_empty() || self.can_react()
    }

    pub fn shows_actions(&self) -> bool {
        self.can_edit()
            || self.can_delete()
            || self.can_dismiss()
            || self.can_minimize()
            || self.can_bridge()
            || self.is_minimized()
    }

    pub fn control_rows(&self) -> usize {
        usize::from(self.shows_reactions()) + usize::from(self.shows_actions())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewThread {
    pub id: Option<String>,
    pub root_comment_id: Option<String>,
    pub can_reply: Option<bool>,
    pub can_resolve: Option<bool>,
    pub state: ReviewThreadState,
    pub location: SharedString,
    pub path: Option<String>,
    pub line: Option<u64>,
    pub outdated: bool,
    pub anchor: Option<ThreadAnchor>,
    pub hunk: Option<Vec<HunkLine>>,
    pub hunk_emphases: Vec<Emphasis>,
    pub raw_original: Option<Vec<String>>,
    pub comments: Vec<ReviewThreadComment>,
}

pub struct SuggestionRange<'a> {
    pub first: u32,
    pub last: u32,
    pub original: &'a [String],
    pub suggested: &'a [String],
}

impl ReviewThread {
    pub fn same_thread(&self, other: &Self) -> bool {
        self.id == other.id
            && (self.id.is_some()
                || (self.root_comment_id.is_some()
                    && self.root_comment_id == other.root_comment_id))
    }

    pub fn started_by_bot(&self) -> bool {
        self.comments.first().is_some_and(|comment| comment.bot)
    }

    pub fn last_preview(&self) -> Option<String> {
        let comment = self.comments.iter().rev().find(|comment| !comment.is_minimized())?;
        let mut text = String::new();
        for word in comment.body.split_whitespace() {
            if !text.is_empty() {
                text.push(' ');
            }
            text.push_str(word);
            if text.graphemes(true).nth(theme::REVIEW_THREAD_PREVIEW_GRAPHEMES).is_some() {
                break;
            }
        }
        let text = escape_control(&text);
        let mut graphemes = text.graphemes(true);
        let head: String =
            graphemes.by_ref().take(theme::REVIEW_THREAD_PREVIEW_GRAPHEMES).collect();
        Some(match graphemes.next() {
            Some(_) => copy::truncated_preview(&head),
            None => head,
        })
    }

    pub fn suggestion_range<'a>(
        &'a self,
        comment: &'a ReviewThreadComment,
    ) -> Option<SuggestionRange<'a>> {
        let ThreadSlot::Line { side: DiffSide::New, first, line } = self.anchor.as_ref()?.slot
        else {
            return None;
        };
        let mut suggestions = comment.segments.iter().filter_map(|segment| match segment {
            BodySegment::Suggestion { original, suggested, .. } => Some((original, suggested)),
            BodySegment::Markdown(_) | BodySegment::Diagram { .. } => None,
        });
        let (original, suggested) = suggestions.next().filter(|_| suggestions.next().is_none())?;
        let anchored = usize::try_from(line.checked_sub(first)?.checked_add(1)?).ok()?;
        let raw = self.raw_original.as_deref()?;
        (original.len() == anchored && raw.len() == anchored).then_some(SuggestionRange {
            first,
            last: line,
            original: raw,
            suggested: suggested.as_slice(),
        })
    }

    pub fn replyable(&self) -> bool {
        self.can_reply == Some(true) && self.id.is_some() && self.root_comment_id.is_some()
    }

    pub fn resolvable(&self) -> bool {
        self.can_resolve == Some(true) && self.id.is_some()
    }

    pub fn control_rows(&self) -> usize {
        usize::from(self.replyable() || self.resolvable())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ReviewCheckState {
    Failed,
    Cancelled,
    Running,
    Passed,
    Skipped,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewCheck {
    pub job_id: Option<String>,
    pub name: SharedString,
    pub state: ReviewCheckState,
    pub workflow: Option<SharedString>,
    pub url: Option<String>,
    pub outdated: bool,
    pub duration: CheckDuration,
    pub bar: Option<CheckBar>,
    pub run_id: Option<String>,
    pub run_number: Option<u64>,
    pub attempt: Option<u32>,
    pub failure_excerpt: Option<SharedString>,
}

impl ReviewCheck {
    pub fn log_job(&self) -> Option<&str> {
        self.job_id.as_deref().filter(|_| self.state != ReviewCheckState::Skipped)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckRun {
    pub label: Option<String>,
    pub started: Option<i64>,
    pub attempt: Option<u32>,
    pub total: Option<SharedString>,
    pub rows: Range<usize>,
}

struct CheckRows {
    rows: Vec<ReviewCheck>,
    runs: Vec<CheckRun>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckBar {
    pub percent: u8,
    pub hint: SharedString,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CheckDuration {
    NotFinished,
    Elapsed { label: SharedString, span: Duration },
    Unavailable,
}

impl CheckDuration {
    pub fn label(&self) -> Option<SharedString> {
        match self {
            Self::NotFinished => None,
            Self::Elapsed { label, .. } => Some(label.clone()),
            Self::Unavailable => Some(SharedString::from(copy::REVIEW_CHECK_DURATION_UNAVAILABLE)),
        }
    }

    fn span(&self) -> Option<Duration> {
        match self {
            Self::Elapsed { span, .. } => Some(*span),
            Self::NotFinished | Self::Unavailable => None,
        }
    }
}

#[derive(Debug, Clone)]
struct IssueOption {
    key: SharedString,
    summary: SharedString,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssueMenuEntry {
    pub key: SharedString,
    pub label: SharedString,
    pub linked: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewTarget {
    pub connection_id: String,
    pub remote_id: String,
    pub full_path: String,
    pub web_url: Option<String>,
    pub reference_urls: Option<Arc<ReferenceUrls>>,
    pub avatar_origin: AvatarOrigin,
    pub can_write: Option<bool>,
    pub provider_kind: Option<ProviderKind>,
    pub number: u64,
    pub title: String,
    pub state: Option<PillView>,
    pub summary: Option<Arc<ReviewSummary>>,
    pub stack_designation: Option<String>,
    pub source: Option<Arc<PullRequestRowView>>,
    pub list: Option<Arc<ReviewList>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewList(Vec<ReviewTarget>);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ReviewKey {
    connection_id: String,
    remote_id: String,
    number: u64,
}

impl ReviewKey {
    pub fn remote_id(&self) -> &str {
        &self.remote_id
    }

    pub fn number(&self) -> u64 {
        self.number
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewAvailability {
    Loading,
    Ready,
    Unavailable,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum ReviewLookup {
    #[default]
    Absent,
    Unavailable,
    Open(Box<ReviewTarget>),
}

impl ReviewTarget {
    pub fn from_row(row: &PullRequestRowView) -> Self {
        Self {
            connection_id: row.connection_id.clone(),
            remote_id: row.repository_remote_id.clone(),
            full_path: row.repository.clone(),
            web_url: row.repository_web_url.clone(),
            reference_urls: row.reference_urls.clone(),
            avatar_origin: row.avatar_origin.clone(),
            can_write: row.repository_can_write,
            provider_kind: row.provider_kind,
            number: row.number,
            title: row.title.clone(),
            state: row.detail.state.as_ref().map(state_pill),
            summary: row.detail.summary.clone(),
            stack_designation: row.detail.stack_designation.clone(),
            source: Some(Arc::new(row.clone())),
            list: None,
        }
    }

    pub fn in_list<'a>(mut self, rows: impl IntoIterator<Item = &'a PullRequestRowView>) -> Self {
        let mut seen = HashSet::new();
        let targets: Vec<Self> = rows
            .into_iter()
            .map(Self::from_row)
            .filter(|target| seen.insert(target.key()))
            .collect();
        self.list = (targets.len() > 1).then(|| Arc::new(ReviewList(targets)));
        self
    }

    pub fn listed_rows(&self) -> impl Iterator<Item = &PullRequestRowView> {
        self.list.iter().flat_map(|list| list.0.iter()).filter_map(|entry| entry.source.as_deref())
    }

    pub fn reviewer_pool(&self, row: &PullRequestRowView) -> ReviewerPool {
        ReviewerPool::of(self.listed_rows().chain([row]), row)
    }

    fn list_index(&self) -> Option<usize> {
        let key = self.key();
        self.list.as_ref()?.0.iter().position(|entry| entry.key() == key)
    }

    pub fn list_position(&self) -> Option<(usize, usize)> {
        Some((self.list_index()? + 1, self.list.as_ref()?.0.len()))
    }

    pub fn list_neighbour(&self, step: isize) -> Option<Self> {
        let index = self.list_index()?.checked_add_signed(step)?;
        let mut next = self.list.as_ref()?.0.get(index)?.clone();
        next.list.clone_from(&self.list);
        Some(next)
    }

    pub fn repository(&self) -> Result<ProviderRepository> {
        let web_url = self.web_url.clone().ok_or_else(|| Error::Validation {
            reason: copy::REVIEW_REPOSITORY_UNRESOLVED.to_owned(),
        })?;
        Ok(ProviderRepository {
            connection_id: self.connection_id.clone(),
            remote_id: self.remote_id.clone(),
            full_path: self.full_path.clone(),
            web_url,
            can_write: self.can_write == Some(true),
        })
    }

    pub fn key(&self) -> ReviewKey {
        ReviewKey {
            connection_id: self.connection_id.clone(),
            remote_id: self.remote_id.clone(),
            number: self.number,
        }
    }

    pub fn footer_label(&self) -> String {
        copy::review_footer_label(&self.full_path, self.number)
    }

    pub fn workspace_review(&self) -> WorkspaceReview {
        WorkspaceReview {
            connection_id: self.connection_id.clone(),
            remote_id: self.remote_id.clone(),
            full_path: self.full_path.clone(),
            number: self.number,
        }
    }

    pub fn tab_title(&self) -> String {
        copy::review_heading(self.number, &self.title)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GroupFile<'a> {
    Loaded(usize, &'a FileEntry),
    Unloaded(&'a str),
}

#[derive(Debug)]
struct LocalComparison {
    from: usize,
    base_oid: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReviewRow {
    File {
        index: usize,
        depth: usize,
        label: SharedString,
        entry: FileEntry,
        reviewed: bool,
        hotspot: Option<u32>,
        unresolved: Option<usize>,
        local: bool,
    },
    Directory {
        path: String,
        label: SharedString,
        depth: usize,
        files: usize,
        reviewed: usize,
        collapsed: bool,
    },
}

pub struct ProviderReviewModel {
    target: ReviewTarget,
    gate: LoadGate,
    failed: bool,
    files_unavailable: bool,
    checks_coverage: ChecksCoverage,
    row: Option<PullRequestRowView>,
    request: Option<ProviderChangeRequest>,
    parsed_issue_keys: Vec<SharedString>,
    issue_prefixes: Rc<[String]>,
    stored_issue_keys: Vec<SharedString>,
    issue_options: Vec<IssueOption>,
    issue_options_loaded: bool,
    offered: Option<Vec<ProviderReviewAction>>,
    form: ReviewForm,
    files: Vec<ProviderChangedFile>,
    files_cursor: Option<String>,
    files_capped: bool,
    local: Option<LocalComparison>,
    marks: ReviewMarks,
    hotspots: HashMap<String, u32>,
    selected: Option<usize>,
    collapsed: HashSet<String>,
    scope: Option<HashSet<String>>,
    entries: Vec<FileEntry>,
    tree: FileTree,
    parsed: RecencyCache<String, Arc<DiffFile>>,
    rows: Vec<ReviewRow>,
    diff: DiffModel,
    side_tab: ReviewSideTab,
    threads: Vec<Arc<ReviewThread>>,
    pending_review: Option<ProviderPendingReview>,
    unresolved: HashMap<String, usize>,
    thread_cursor: Option<(String, Option<u64>, Option<String>)>,
    threads_status: ReviewThreadsStatus,
    checks: Vec<ReviewCheck>,
    check_runs: Vec<CheckRun>,
    rerunning_jobs: HashMap<String, Option<ReviewCheckState>>,
    confirming_rerun: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusEffect {
    Applied,
    Superseded,
    HeadMoved,
}

impl ProviderReviewModel {
    pub fn new(target: ReviewTarget) -> Self {
        let mut diff = DiffModel::default();
        diff.set_anchoring(Anchoring::Commenting);
        let form = ReviewForm::for_provider(target.provider_kind);
        Self {
            target,
            gate: LoadGate::default(),
            failed: false,
            files_unavailable: false,
            checks_coverage: ChecksCoverage::Unloaded,
            row: None,
            request: None,
            parsed_issue_keys: Vec::new(),
            issue_prefixes: Rc::default(),
            stored_issue_keys: Vec::new(),
            issue_options: Vec::new(),
            issue_options_loaded: false,
            offered: None,
            form,
            files: Vec::new(),
            files_cursor: None,
            files_capped: false,
            local: None,
            marks: ReviewMarks::default(),
            hotspots: HashMap::new(),
            selected: None,
            collapsed: HashSet::new(),
            scope: None,
            entries: Vec::new(),
            tree: FileTree::default(),
            parsed: RecencyCache::new(theme::REVIEW_PARSED_FILES_CAPACITY),
            rows: Vec::new(),
            diff,
            side_tab: ReviewSideTab::default(),
            threads: Vec::new(),
            pending_review: None,
            unresolved: HashMap::new(),
            thread_cursor: None,
            threads_status: ReviewThreadsStatus::default(),
            checks: Vec::new(),
            check_runs: Vec::new(),
            rerunning_jobs: HashMap::new(),
            confirming_rerun: None,
        }
    }

    pub fn side_tab(&self) -> ReviewSideTab {
        self.side_tab
    }

    pub fn set_side_tab(&mut self, tab: ReviewSideTab) {
        self.side_tab = tab;
    }

    fn thread_at(&self, index: usize) -> Result<&Arc<ReviewThread>> {
        self.threads.get(index).ok_or_else(thread_write_unavailable)
    }

    pub fn write_key(&self, write: &ThreadWrite) -> Result<Option<WriteKey>> {
        let thread_key = |index: usize| {
            self.thread_at(index)?
                .id
                .clone()
                .map(|id| Some(WriteKey::Thread(id)))
                .ok_or_else(thread_write_unavailable)
        };
        match write {
            ThreadWrite::Reply { thread_id, .. } => Ok(Some(WriteKey::Thread(thread_id.clone()))),
            ThreadWrite::Resolve { thread } => thread_key(*thread),
            ThreadWrite::Delete(at) | ThreadWrite::React(at, _) | ThreadWrite::Minimize(at, _) => {
                thread_key(at.thread)
            }
            ThreadWrite::SubmitPending(_)
            | ThreadWrite::DeletePending
            | ThreadWrite::EditPending { .. } => Ok(Some(WriteKey::Pending)),
            _ => Ok(None),
        }
    }

    fn thread_by_id(&self, id: &str) -> Result<&Arc<ReviewThread>> {
        self.threads
            .iter()
            .find(|thread| thread.id.as_deref() == Some(id))
            .ok_or_else(thread_write_unavailable)
    }

    fn comment_by_id(&self, id: &str) -> Result<&ReviewThreadComment> {
        self.threads
            .iter()
            .flat_map(|thread| thread.comments.iter())
            .find(|comment| comment.node_id.as_deref() == Some(id))
            .ok_or_else(thread_write_unavailable)
    }

    fn comment_at(
        &self,
        at: CommentRef,
    ) -> Result<(String, ProviderCommentKind, &ReviewThreadComment)> {
        let comment = self
            .thread_at(at.thread)?
            .comments
            .get(at.comment)
            .ok_or_else(thread_write_unavailable)?;
        let id = comment.node_id.clone().ok_or_else(thread_write_unavailable)?;
        let kind = comment.kind.ok_or_else(thread_write_unavailable)?;
        Ok((id, kind, comment))
    }

    pub fn suggestion_request(
        &self,
        at: CommentRef,
        head: Option<String>,
    ) -> Result<SuggestionApplyRequest> {
        let thread = self.thread_at(at.thread)?;
        let comment = thread.comments.get(at.comment).ok_or_else(thread_write_unavailable)?;
        let range = thread.suggestion_range(comment).ok_or_else(thread_write_unavailable)?;
        let path = thread.anchor.as_ref().ok_or_else(thread_write_unavailable)?.path.clone();
        Ok(SuggestionApplyRequest {
            path,
            line_start: range.first,
            line_end: range.last,
            expected_head: head.ok_or_else(thread_write_unavailable)?,
            expected_lines: range.original.to_vec(),
            replacement: range.suggested.to_vec(),
        })
    }

    pub fn agent_bridge_fields(
        &self,
        at: CommentRef,
    ) -> Result<(String, String, String, String, bool)> {
        let comment = self
            .thread_at(at.thread)?
            .comments
            .get(at.comment)
            .ok_or_else(thread_write_unavailable)?;
        let comment_id = comment.node_id.clone().ok_or_else(thread_write_unavailable)?;
        let review_ref = self
            .target
            .reference_urls
            .as_ref()
            .ok_or_else(|| Error::Validation {
                reason: copy::REVIEW_REPOSITORY_UNRESOLVED.to_owned(),
            })?
            .change_request(self.target.number)?;
        Ok((
            review_ref,
            comment_id,
            comment.body.to_string(),
            comment.author.to_string(),
            comment.edited,
        ))
    }

    pub fn reply_target(&self, thread: usize) -> Result<ThreadComposeKind> {
        let thread = self.thread_at(thread)?;
        Ok(ThreadComposeKind::Reply {
            thread_id: thread.id.clone().ok_or_else(thread_write_unavailable)?,
            root_comment_id: thread.root_comment_id.clone().ok_or_else(thread_write_unavailable)?,
        })
    }

    pub fn edit_target(&self, at: CommentRef) -> Result<(ThreadComposeKind, String)> {
        let (comment_id, kind, comment) = self.comment_at(at)?;
        Ok((ThreadComposeKind::Edit { comment_id, kind }, comment.body.to_string()))
    }

    pub fn dismiss_target(&self, at: CommentRef) -> Result<ThreadComposeKind> {
        let (review_id, _, comment) = self.comment_at(at)?;
        if !comment.can_dismiss() {
            return Err(thread_write_unavailable());
        }
        Ok(ThreadComposeKind::DismissReview { review_id })
    }

    pub fn pending_edit_target(&self) -> Result<(ThreadComposeKind, String)> {
        let pending = self.pending_review.as_ref().ok_or_else(thread_write_unavailable)?;
        Ok((ThreadComposeKind::EditPending, pending.body.clone()))
    }

    fn pending_id(&self) -> Result<String> {
        self.pending_review
            .as_ref()
            .map(|pending| pending.review_id.clone())
            .ok_or_else(thread_write_unavailable)
    }

    pub fn comment_write(
        &self,
        write: &ThreadWrite,
        repository: ProviderRepository,
        head: Option<String>,
    ) -> Result<ProviderCommentWrite> {
        let number = self.target().number;
        match write {
            ThreadWrite::Reply { thread_id, root_comment_id, body } => {
                self.thread_by_id(thread_id)?;
                Ok(ProviderCommentWrite::Reply(ProviderReplyRequest {
                    repository,
                    number,
                    thread_id: thread_id.clone(),
                    root_comment_id: root_comment_id.clone(),
                    body: body.clone(),
                    expected_head: head.ok_or_else(thread_write_unavailable)?,
                }))
            }
            ThreadWrite::Resolve { thread } => {
                let thread = self.thread_at(*thread)?;
                Ok(ProviderCommentWrite::Resolve(ProviderResolveThreadRequest {
                    repository,
                    number,
                    thread_id: thread.id.clone().ok_or_else(thread_write_unavailable)?,
                    resolved: thread.state != ReviewThreadState::Resolved,
                }))
            }
            ThreadWrite::Edit { comment_id, kind, body } => {
                self.comment_by_id(comment_id)?;
                Ok(ProviderCommentWrite::Edit(ProviderEditCommentRequest {
                    repository,
                    number,
                    kind: *kind,
                    comment_id: comment_id.clone(),
                    body: body.clone(),
                }))
            }
            ThreadWrite::Delete(at) => {
                let (comment_id, kind, _) = self.comment_at(*at)?;
                Ok(ProviderCommentWrite::Delete(ProviderDeleteCommentRequest {
                    repository,
                    number,
                    kind,
                    comment_id,
                }))
            }
            ThreadWrite::React(at, content) => {
                let (comment_id, kind, comment) = self.comment_at(*at)?;
                let reacted = comment
                    .reactions
                    .iter()
                    .any(|group| group.content == *content && group.viewer_reacted);
                Ok(ProviderCommentWrite::React(ProviderReactRequest {
                    repository,
                    number,
                    kind,
                    comment_id,
                    content: *content,
                    add: !reacted,
                }))
            }
            ThreadWrite::NewThread { path, anchor, body } => {
                Ok(ProviderCommentWrite::NewThread(ProviderNewThreadRequest {
                    repository,
                    number,
                    expected_head: head.ok_or_else(thread_write_unavailable)?,
                    path: path.clone(),
                    anchor: *anchor,
                    body: body.clone(),
                }))
            }
            ThreadWrite::Conversation { body } => {
                Ok(ProviderCommentWrite::IssueComment(ProviderIssueCommentRequest {
                    repository,
                    number,
                    body: body.clone(),
                }))
            }
            ThreadWrite::SubmitPending(action) => {
                let pending = self.pending_review.as_ref().ok_or_else(thread_write_unavailable)?;
                if self.pending_review_stale()
                    || head.as_deref() != Some(pending.commit_oid.as_str())
                {
                    return Err(Error::ReviewHeadChanged {
                        reason: copy::REVIEW_PENDING_HEAD_MOVED.to_owned(),
                    });
                }
                Ok(ProviderCommentWrite::SubmitPending(ProviderSubmitPendingRequest {
                    repository,
                    number,
                    review_id: pending.review_id.clone(),
                    expected_head: head.ok_or_else(thread_write_unavailable)?,
                    action: *action,
                    body: Some(pending.body.clone()).filter(|body| !body.trim().is_empty()),
                }))
            }
            ThreadWrite::DeletePending => {
                Ok(ProviderCommentWrite::Delete(ProviderDeleteCommentRequest {
                    repository,
                    number,
                    kind: ProviderCommentKind::ReviewSummary,
                    comment_id: self.pending_id()?,
                }))
            }
            ThreadWrite::EditPending { body } => {
                Ok(ProviderCommentWrite::Edit(ProviderEditCommentRequest {
                    repository,
                    number,
                    kind: ProviderCommentKind::ReviewSummary,
                    comment_id: self.pending_id()?,
                    body: body.clone(),
                }))
            }
            ThreadWrite::DismissReview { review_id, message } => {
                Ok(ProviderCommentWrite::DismissReview(ProviderDismissReviewRequest {
                    repository,
                    number,
                    review_id: review_id.clone(),
                    message: message.clone(),
                }))
            }
            ThreadWrite::Minimize(at, classifier) => {
                let (comment_id, kind, _) = self.comment_at(*at)?;
                Ok(ProviderCommentWrite::Minimize(ProviderMinimizeRequest {
                    repository,
                    number,
                    kind,
                    comment_id,
                    change: ProviderMinimizeChange::Minimize { classifier: *classifier },
                }))
            }
        }
    }

    pub fn pending_review(&self) -> Option<&ProviderPendingReview> {
        self.pending_review.as_ref()
    }

    pub fn threads(&self) -> &[Arc<ReviewThread>] {
        &self.threads
    }

    pub fn threads_status(&self) -> ReviewThreadsStatus {
        self.threads_status
    }

    pub fn threads_on(&self, path: &str, range: (u32, u32)) -> Vec<CardThread> {
        self.threads
            .iter()
            .enumerate()
            .filter(|(_, thread)| thread.path.as_deref() == Some(path))
            .filter(|(_, thread)| !thread.outdated)
            .filter_map(|(id, thread)| {
                let line = i64::try_from(thread.line?).ok().filter(|line| line_in(range, *line))?;
                let block = card_thread_block(id, thread, self.diff.thread_ui());
                Some(CardThread { line, block })
            })
            .collect()
    }

    pub fn checks(&self) -> &[ReviewCheck] {
        &self.checks
    }

    pub fn checks_empty(&self) -> &'static str {
        match self.checks_coverage {
            ChecksCoverage::ForkOnly => copy::PR_ACTION_CHECKS_FORK,
            _ => copy::REVIEW_CHECKS_EMPTY,
        }
    }

    pub fn check_runs(&self) -> &[CheckRun] {
        &self.check_runs
    }

    pub fn rerun_in_flight(&self, job_id: &str) -> bool {
        self.rerunning_jobs.contains_key(job_id)
    }

    pub fn rerun_confirming(&self) -> Option<&str> {
        self.confirming_rerun.as_deref()
    }

    pub fn ask_rerun(&mut self, job_id: String) {
        if !self.rerunning_jobs.contains_key(&job_id) {
            self.confirming_rerun = Some(job_id);
        }
    }

    pub fn cancel_rerun_confirm(&mut self) -> bool {
        self.confirming_rerun.take().is_some()
    }

    pub fn start_rerun(&mut self, job_id: &str) {
        self.confirming_rerun = None;
        let state = self.check_by_job(job_id).map(|check| check.state);
        self.rerunning_jobs.insert(job_id.to_owned(), state);
        self.checks
            .iter_mut()
            .filter(|check| check.job_id.as_deref() == Some(job_id))
            .for_each(|check| check.state = ReviewCheckState::Running);
    }

    pub fn end_rerun(&mut self, job_id: &str, delivered: bool) {
        let Some(before) = self.rerunning_jobs.remove(job_id) else {
            return;
        };
        if let (false, Some(state)) = (delivered, before) {
            self.checks
                .iter_mut()
                .filter(|check| check.job_id.as_deref() == Some(job_id))
                .filter(|check| check.state == ReviewCheckState::Running)
                .for_each(|check| check.state = state);
        }
        self.row = self.build_pull_request_row();
    }

    pub fn pending_review_stale(&self) -> bool {
        self.pending_review.as_ref().is_some_and(|pending| {
            self.request.as_ref().is_none_or(|request| request.head_oid != pending.commit_oid)
        })
    }

    pub fn check_running(&self, job_id: &str) -> bool {
        self.checks.iter().any(|check| {
            check.job_id.as_deref() == Some(job_id) && check.state == ReviewCheckState::Running
        })
    }

    pub fn check_by_job(&self, job_id: &str) -> Option<&ReviewCheck> {
        self.checks.iter().find(|check| check.job_id.as_deref() == Some(job_id))
    }

    pub fn adjacent_unresolved(&self, forward: bool) -> Option<usize> {
        let ui = self.diff.thread_ui();
        let unresolved: Vec<(usize, &Arc<ReviewThread>)> = self
            .threads
            .iter()
            .enumerate()
            .take_while(|(_, thread)| thread.state == ReviewThreadState::Unresolved)
            .filter(|(_, thread)| ui.shows(thread))
            .collect();
        let order = |thread: &Arc<ReviewThread>| {
            self.thread_cursor.as_ref().map(|(path, line, id)| {
                compare_paths(thread.path.as_deref(), Some(path))
                    .then_with(|| thread.line.cmp(line))
                    .then_with(|| thread.id.cmp(id))
            })
        };
        let current = if forward {
            unresolved.iter().rposition(|(_, thread)| order(thread).is_some_and(Ordering::is_le))
        } else {
            unresolved.iter().position(|(_, thread)| order(thread).is_some_and(Ordering::is_ge))
        };
        let step = wrapping_step(current, unresolved.len(), forward)?;
        unresolved.get(step).map(|(index, _)| *index)
    }

    pub fn reveal_thread(&mut self, index: usize) -> Result<Option<usize>> {
        self.diff.set_revealed(None);
        let Some(thread) = self.threads.get(index) else {
            return Ok(None);
        };
        let Some(path) = thread.path.clone() else {
            return Ok(None);
        };
        self.thread_cursor = Some((path.clone(), thread.line, thread.id.clone()));
        let anchor = thread.anchor.clone();
        let file = self
            .file_index(&path)
            .ok_or_else(|| Error::Validation { reason: copy::review_thread_file_missing(&path) })?;
        if self.selected != Some(file) {
            self.select(file)?;
        }
        self.diff.expand_thread(index);
        self.diff.set_revealed(anchor);
        Ok(self.diff.thread_row(index))
    }

    pub fn set_issue_prefixes(&mut self, prefixes: Rc<[String]>) {
        if self.issue_prefixes == prefixes {
            return;
        }
        self.issue_prefixes = prefixes;
        if let Some(request) = &self.request {
            self.parsed_issue_keys = referenced_issue_keys(
                &self.target.full_path,
                &self.issue_prefixes,
                [self.target.title.as_str(), request.body.as_str()],
            );
        }
    }

    pub fn apply_stored_issues(&mut self, keys: Vec<String>) {
        self.stored_issue_keys = keys.into_iter().map(SharedString::from).collect();
    }

    pub fn apply_issue_options(&mut self, issues: Vec<TrackerIssuePreview>) {
        self.issue_options = issues
            .into_iter()
            .map(|issue| IssueOption {
                key: SharedString::from(issue.issue_id),
                summary: SharedString::from(escape_control(&issue.summary)),
            })
            .collect();
        self.issue_options_loaded = true;
    }

    pub fn issue_options_loaded(&self) -> bool {
        self.issue_options_loaded
    }

    pub fn issue_keys(&self) -> Vec<SharedString> {
        merged_issue_keys(self.stored_issue_keys.clone(), &self.parsed_issue_keys)
    }

    pub fn issue_menu_entries(&self) -> Vec<IssueMenuEntry> {
        let summary_of = |key: &SharedString| {
            self.issue_options
                .iter()
                .find(|option| option.key == *key)
                .map(|option| &option.summary)
        };
        let label = |key: &SharedString| match summary_of(key) {
            Some(summary) => SharedString::from(format!("{key} {summary}")),
            None => key.clone(),
        };
        let linked = self.stored_issue_keys.iter().map(|key| IssueMenuEntry {
            key: key.clone(),
            label: label(key),
            linked: true,
        });
        let offered = self
            .issue_options
            .iter()
            .filter(|option| !self.stored_issue_keys.contains(&option.key))
            .map(|option| IssueMenuEntry {
                key: option.key.clone(),
                label: label(&option.key),
                linked: false,
            });
        linked.chain(offered).take(REVIEW_ISSUE_MENU_LIMIT).collect()
    }

    pub fn target(&self) -> &ReviewTarget {
        &self.target
    }

    pub fn refresh_cached_target(&mut self, target: ReviewTarget) {
        if target.source.is_some() {
            self.target = target;
            self.row = self.build_pull_request_row();
        }
    }

    pub fn request(&self) -> Option<&ProviderChangeRequest> {
        self.request.as_ref()
    }

    pub fn form(&self) -> &ReviewForm {
        &self.form
    }

    pub fn form_mut(&mut self) -> &mut ReviewForm {
        &mut self.form
    }

    pub fn verdict_block(&self, verdict: ReviewVerdict) -> Option<&'static str> {
        match &self.request {
            None => Some(copy::REVIEW_VERDICT_LOADING),
            Some(request) => verdict_block(
                verdict,
                request.state == ProviderRequestState::Open,
                self.offered.as_deref(),
            ),
        }
    }

    pub fn begin_submit(&mut self, repository: ProviderRepository) -> Result<ProviderReviewSubmit> {
        let verdict = self.form.verdict().ok_or_else(|| refused(copy::REVIEW_VERDICT_REQUIRED))?;
        if let Some(reason) = self.verdict_block(verdict) {
            return Err(refused(reason));
        }
        let expected_head = self
            .request
            .as_ref()
            .ok_or_else(|| refused(copy::REVIEW_VERDICT_LOADING))?
            .head_oid
            .clone();
        let body = self.form.begin_submit()?;
        Ok(ProviderReviewSubmit {
            repository,
            number: self.target.number,
            expected_head,
            action: verdict.action(),
            body,
        })
    }

    pub fn marks_available(&self) -> bool {
        self.marks.available()
    }

    pub fn selected_reviewed(&self) -> Option<bool> {
        let file = self.selected_file()?;
        self.marks.available().then(|| self.marks.is_reviewed(&file.path))
    }

    pub fn marks(&self) -> &ReviewMarks {
        &self.marks
    }

    pub fn selected_mark_request(&self) -> Result<(ReviewAnalysisScope, Vec<MarkChange>)> {
        let unavailable = || refused(copy::REVIEW_MARK_UNAVAILABLE);
        let file = self.selected_file().ok_or_else(unavailable)?;
        let scope = self.marks.scope().ok_or_else(unavailable)?.clone();
        Ok((scope, self.marks.file_changes(&file.path)))
    }

    pub fn apply_marks_snapshot(&mut self, snapshot: ReviewMarksSnapshot) -> Result<()> {
        self.marks.apply_snapshot(snapshot);
        self.rebuild_rows()
    }

    pub fn apply_hotspots(&mut self, hotspots: Vec<FileHotspot>) -> Result<()> {
        self.hotspots = hotspots.into_iter().map(|file| (file.path, file.commit_count)).collect();
        self.rebuild_rows()
    }

    pub fn apply_mark_set(&mut self, marks: &ReviewMarkSet) -> Result<()> {
        self.marks.apply_set(marks);
        self.rebuild_rows()
    }

    pub fn head_oid(&self) -> Option<&str> {
        self.request.as_ref().map(|request| request.head_oid.as_str())
    }

    pub fn pending_files_cursor(&self) -> Option<String> {
        self.files_cursor.clone()
    }

    pub fn append_files(
        &mut self,
        generation: u64,
        prepared: PreparedFiles,
    ) -> Result<Option<(HashSet<String>, Vec<Error>)>> {
        if !self.gate.admits(generation) {
            return Ok(None);
        }
        self.entries.extend(prepared.entries);
        self.tree.extend(&prepared.paths, self.files.len());
        self.files.extend(prepared.files);
        self.files_cursor = None;
        let readable = self.cache_readability(prepared.readability);
        self.rebuild_rows()?;
        Ok(Some(readable))
    }

    pub fn settle_readability(
        &mut self,
        generation: u64,
        readability: Readability,
    ) -> Option<(HashSet<String>, Vec<Error>)> {
        self.gate.admits(generation).then(|| self.cache_readability(readability))
    }

    fn cache_readability(&mut self, readability: Readability) -> (HashSet<String>, Vec<Error>) {
        for (path, file) in readability.parsed {
            self.parsed.fill(path, file);
        }
        (readability.drawable, readability.errors)
    }

    pub fn files_from(&self, from: usize) -> Vec<ProviderChangedFile> {
        self.files.iter().skip(from).cloned().collect()
    }

    pub fn mark_files_capped(&mut self) {
        self.files_capped = true;
    }

    pub fn files_capped(&self) -> bool {
        self.files_capped
    }

    pub fn take_local_inventory(&mut self) -> Option<(String, String)> {
        let request = self.request.as_ref()?;
        let range = (request.base_oid.clone()?, request.head_oid.clone());
        std::mem::take(&mut self.files_capped).then_some(range)
    }

    pub fn append_local_files(
        &mut self,
        generation: u64,
        base_oid: String,
        local: Vec<LocalReviewFile>,
    ) -> Result<bool> {
        if !self.gate.admits(generation) {
            return Ok(false);
        }
        let files = missing_from_provider(&self.files, local)?;
        self.local = Some(LocalComparison { from: self.files.len(), base_oid });
        self.entries.extend(build_entries(&files)?);
        self.tree.extend(&tree_paths(&files)?, self.files.len());
        self.files.extend(files);
        self.rebuild_rows()?;
        Ok(true)
    }

    pub fn local_comment_refusal(&self, error: &Error, paths: &[&str]) -> Option<String> {
        let cause = match error {
            Error::Dispatch { source, .. } => source.as_ref(),
            other => other,
        };
        let refused = matches!(
            cause,
            Error::ProviderRefused { status_code: UNPROCESSABLE_STATUS, .. }
                | Error::ProviderResponse { status_code: UNPROCESSABLE_STATUS, .. }
        );
        let from = self.local.as_ref().filter(|_| refused)?.from;
        let outside: BTreeSet<&str> = self
            .files
            .iter()
            .skip(from)
            .map(|file| file.path.as_str())
            .filter(|path| paths.contains(path))
            .collect();
        (!outside.is_empty())
            .then(|| copy::review_local_comments_refused(&outside.into_iter().collect::<Vec<_>>()))
    }

    pub fn diff(&self) -> &DiffModel {
        &self.diff
    }

    pub fn set_viewer(&mut self, accounts: &[ProviderAccount]) {
        let login = accounts
            .iter()
            .find(|account| account.connection_id == self.target.connection_id)
            .map(|account| account.login.clone());
        self.diff.set_viewer(login);
    }

    pub fn diff_mut(&mut self) -> &mut DiffModel {
        &mut self.diff
    }

    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    pub fn hunk_lines(&self, path: &str, range: Option<(u32, u32)>) -> Option<Vec<DiffLine>> {
        let file = self.files.iter().find(|file| file.path == path)?;
        diff_file(file).ok().map(|converted| overlapping_lines(&converted, range))
    }

    pub fn selected_file(&self) -> Option<&ProviderChangedFile> {
        self.files.get(self.selected?)
    }

    pub fn files(&self) -> &[ProviderChangedFile] {
        &self.files
    }

    pub fn file_count(&self) -> usize {
        self.files.len()
    }

    pub fn file_paths(&self) -> Vec<String> {
        self.files.iter().map(|file| file.path.clone()).collect()
    }

    pub fn changed_file_total(&self) -> Option<u64> {
        self.request.as_ref()?.changed_files
    }

    pub fn files_progress(&self) -> Result<(u32, Option<u32>)> {
        let count = |value: u64| {
            u32::try_from(value).map_err(|_| Error::Validation {
                reason: copy::REVIEW_FILE_COUNT_INVALID.to_owned(),
            })
        };
        Ok((count(self.files.len() as u64)?, self.changed_file_total().map(count).transpose()?))
    }

    pub fn begin(&mut self) -> u64 {
        self.failed = false;
        self.assign_threads(Vec::new(), ReviewThreadsStatus::Loading);
        self.gate.begin()
    }

    pub fn fail(&mut self, generation: u64) -> bool {
        let admitted = self.gate.admits(generation);
        self.failed = self.failed || admitted;
        if admitted {
            self.threads_status = ReviewThreadsStatus::Failed;
        }
        admitted
    }

    pub fn apply_comments(
        &mut self,
        generation: u64,
        outcome: Result<ProviderCommentPage>,
    ) -> Result<Vec<ThreadRefusal>> {
        let page = match outcome {
            Ok(page) => page,
            Err(error) if self.fail_comments(generation) => return Err(error),
            Err(_) => return Ok(Vec::new()),
        };
        let Some((threads, refusals)) = self.threads_of(generation, &page.items) else {
            return Ok(Vec::new());
        };
        self.pending_review = page.pending_review;
        self.set_threads(threads, ReviewThreadsStatus::Loaded)?;
        Ok(refusals)
    }

    pub fn apply_comment_page(
        &mut self,
        generation: u64,
        comments: &[ProviderReviewComment],
    ) -> Result<()> {
        if self.threads_status == ReviewThreadsStatus::Loaded {
            return Ok(());
        }
        let Some((arrived, _)) = self.threads_of(generation, comments) else {
            return Ok(());
        };
        let mut threads = self.threads.clone();
        for thread in arrived {
            match threads.iter_mut().find(|known| known.same_thread(&thread)) {
                Some(known) => *known = thread,
                None => threads.push(thread),
            }
        }
        threads.sort_by(|left, right| thread_order(left, right));
        self.set_threads(threads, self.threads_status)
    }

    pub fn apply_stored_comments(
        &mut self,
        generation: u64,
        comments: &[ProviderReviewComment],
    ) -> Result<()> {
        let status = self.threads_status;
        if status == ReviewThreadsStatus::Loaded || !self.threads.is_empty() {
            return Ok(());
        }
        match self.threads_of(generation, comments) {
            Some((threads, _)) => self.set_threads(threads, status),
            None => Ok(()),
        }
    }

    fn threads_of(
        &self,
        generation: u64,
        comments: &[ProviderReviewComment],
    ) -> Option<(Vec<Arc<ReviewThread>>, Vec<ThreadRefusal>)> {
        let request = self.request.as_ref().filter(|_| self.gate.admits(generation))?;
        Some(thread_rows(
            comments,
            &request.head_oid,
            self.target.can_write != Some(false),
            &self.target.avatar_origin,
            self.target.reference_urls.as_deref(),
            &self.diff,
        ))
    }

    fn set_threads(
        &mut self,
        threads: Vec<Arc<ReviewThread>>,
        status: ReviewThreadsStatus,
    ) -> Result<()> {
        self.unresolved = unresolved_by_path(&threads);
        self.assign_threads(threads, status);
        self.rebuild_rows()
    }

    fn assign_threads(&mut self, threads: Vec<Arc<ReviewThread>>, status: ReviewThreadsStatus) {
        self.diff.set_threads(threads.clone());
        self.threads = threads;
        self.threads_status = status;
    }

    pub fn recolor_threads(&mut self) -> bool {
        let mut changed = false;
        let recolored: Vec<Arc<ReviewThread>> = self
            .threads
            .iter()
            .map(|thread| match recolor_thread(thread, &self.diff) {
                Some(updated) => {
                    changed = true;
                    Arc::new(updated)
                }
                None => Arc::clone(thread),
            })
            .collect();
        if changed {
            self.diff.recolor_threads(recolored.clone());
            self.threads = recolored;
        }
        changed
    }

    pub fn fail_comments(&mut self, generation: u64) -> bool {
        let admitted = self.gate.admits(generation);
        if admitted {
            self.threads_status = ReviewThreadsStatus::Failed;
            self.pending_review = None;
        }
        admitted
    }

    pub fn availability(&self) -> ReviewAvailability {
        match (&self.request, self.failed) {
            (Some(_), _) => ReviewAvailability::Ready,
            (None, true) => ReviewAvailability::Unavailable,
            (None, false) => ReviewAvailability::Loading,
        }
    }

    pub fn generation(&self) -> u64 {
        self.gate.current()
    }

    pub fn admits(&self, generation: u64) -> bool {
        self.gate.admits(generation)
    }

    pub fn files_empty(&self) -> bool {
        self.files.is_empty() && !self.files_unavailable
    }

    pub fn refresh_checks(&mut self, status: &ProviderReviewStatus) {
        self.checks_coverage = checks_coverage(status);
        self.apply_check_items(
            status.checks.items.iter().chain(&status.statuses.items),
            &status.head_oid,
        );
    }

    pub fn refresh_snapshot_checks(&mut self, checks: &[ProviderCheck]) {
        let Some(head_oid) = self.request.as_ref().map(|request| request.head_oid.clone()) else {
            return;
        };
        self.apply_check_items(checks.iter(), &head_oid);
    }

    fn apply_check_items<'a>(
        &mut self,
        checks: impl Iterator<Item = &'a ProviderCheck>,
        head_oid: &str,
    ) {
        let CheckRows { rows, runs } = check_rows(checks, head_oid);
        self.checks = rows;
        self.check_runs = runs;
        self.row = self.build_pull_request_row();
        let surviving = self
            .confirming_rerun
            .as_deref()
            .is_some_and(|job_id| self.check_by_job(job_id).is_some());
        if !surviving {
            self.confirming_rerun = None;
        }
    }

    pub fn apply_status(&mut self, generation: u64, status: ProviderReviewStatus) -> StatusEffect {
        if !self.gate.admits(generation) {
            return StatusEffect::Superseded;
        }
        let current =
            self.request.as_ref().is_some_and(|request| request.head_oid == status.head_oid);
        if !current {
            return StatusEffect::HeadMoved;
        }
        self.refresh_checks(&status);
        self.offered = Some(status.actions);
        StatusEffect::Applied
    }

    pub fn apply(&mut self, generation: u64, detail: ProviderReviewDetail) -> Result<bool> {
        if !self.gate.admits(generation) {
            return Ok(false);
        }
        let collapsed = HashSet::new();
        let entries = build_entries(&detail.files.items)?;
        let mut tree = FileTree::default();
        tree.extend(&tree_paths(&detail.files.items)?, 0);
        let rows = review_rows(
            &detail.files.items,
            &tree,
            &entries,
            &collapsed,
            &ReviewMarks::default(),
            &HashMap::new(),
            &self.unresolved,
        )?;
        self.checks = Vec::new();
        self.check_runs = Vec::new();
        self.checks_coverage = ChecksCoverage::Unloaded;
        self.confirming_rerun = None;
        self.files_unavailable = detail
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.kind == ProviderReviewDiagnosticKind::Files);
        self.files_cursor = detail.files.next_cursor.clone();
        self.files_capped = false;
        self.local = None;
        self.files = detail.files.items;
        self.offered = None;
        self.parsed_issue_keys = referenced_issue_keys(
            &self.target.full_path,
            &self.issue_prefixes,
            [self.target.title.as_str(), detail.request.body.as_str()],
        );
        self.diff.set_review(ReviewRevisions {
            base: detail.request.base_oid.clone(),
            head: detail.request.head_oid.clone(),
        });
        self.request = Some(detail.request);
        self.row = self.build_pull_request_row();
        self.collapsed = collapsed;
        self.scope = None;
        self.marks.clear();
        self.hotspots.clear();
        self.entries = entries;
        self.tree = tree;
        self.parsed.clear();
        self.rows = rows;
        self.selected = None;
        self.diff.reset();
        Ok(true)
    }

    pub fn select(&mut self, index: usize) -> Result<Option<DiffEffect>> {
        let Some(file) = self.files.get(index) else {
            return Ok(None);
        };
        self.selected = Some(index);
        let converted = match self.parsed.get(&file.path) {
            Some(parsed) => parsed,
            None => match diff_file(file) {
                Ok(parsed) => {
                    let parsed = Arc::new(parsed);
                    self.parsed.admit(file.path.clone(), Arc::clone(&parsed));
                    parsed
                }
                Err(error) => {
                    self.diff.reset();
                    return Err(error);
                }
            },
        };
        let generation = self.diff.begin(&file.path);
        Ok(Some(self.diff.apply(generation, Ok(vec![converted]))))
    }

    pub fn shows_drawing_text(&self) -> bool {
        self.selected_file().is_some_and(|file| {
            file.patch.is_some() && git_engine::is_drawing_path(file.path.as_bytes())
        })
    }

    pub fn merge_base_of(&self, path: &str) -> Option<&str> {
        let local = self.local.as_ref()?;
        let listed = self.files.get(local.from..)?;
        listed.iter().any(|file| file.path == path).then_some(local.base_oid.as_str())
    }

    pub fn shown_base(&self) -> Option<&str> {
        match self.selected_file().and_then(|file| self.merge_base_of(&file.path)) {
            Some(merge_base) => Some(merge_base),
            None => self.request.as_ref()?.base_oid.as_deref(),
        }
    }

    pub fn local_diff_request(&self) -> Option<(String, String, String, Option<String>)> {
        let file = self.selected_file()?;
        let request = self.request.as_ref()?;
        let image = [Some(&file.path), file.previous_path.as_ref()]
            .into_iter()
            .flatten()
            .any(|path| git_engine::is_image_path(path.as_bytes()));
        let lfs_text = self
            .parsed
            .peek(&file.path)
            .is_some_and(|parsed| git_engine::is_lfs_text_pointer_change(&parsed));
        (self.merge_base_of(&file.path).is_some() || image || lfs_text).then_some(())?;
        Some((
            self.shown_base()?.to_owned(),
            request.head_oid.clone(),
            file.path.clone(),
            file.previous_path.clone(),
        ))
    }

    pub fn blame_target(&self) -> Option<Before> {
        let path = self.selected_file()?.path.clone();
        let revision = self.request.as_ref()?.head_oid.clone();
        Some(Before { revision, path })
    }

    pub fn picture_of(&self, email: &str) -> Option<AvatarSource> {
        email_picture(&self.target.avatar_origin, &HashMap::new(), email)
    }

    pub fn apply_local_diff(
        &mut self,
        generation: u64,
        outcome: Result<Option<DiffFile>>,
    ) -> Result<DiffEffect> {
        if self.diff.generation() != generation {
            return Ok(DiffEffect::Stale);
        }
        let mut file = outcome?.ok_or_else(|| Error::Validation {
            reason: copy::REVIEW_LOCAL_DIFF_MISSING.to_owned(),
        })?;
        if file.binary
            && !file.has_provider_line_numbers()
            && let Some(pointer) = self
                .selected_file()
                .and_then(|file| self.parsed.peek(&file.path))
                .filter(|file| git_engine::is_lfs_text_pointer_change(file))
        {
            file.hunks = pointer.hunks.clone();
        }
        Ok(self.diff.apply(generation, Ok(vec![file])))
    }

    pub fn next_unreviewed_file(&self) -> Option<usize> {
        let after = self.selected?;
        self.files.iter().enumerate().skip(after + 1).find_map(|(index, file)| {
            let open = self.in_scope(&file.path) && !self.marks.is_reviewed(&file.path);
            (self.marks.available() && open).then_some(index)
        })
    }

    pub fn file_step(&self, delta: isize) -> Option<usize> {
        std::iter::successors(self.selected?.checked_add_signed(delta), |index| {
            index.checked_add_signed(delta)
        })
        .take_while(|index| *index < self.files.len())
        .find(|index| self.files.get(*index).is_some_and(|file| self.in_scope(&file.path)))
    }

    fn in_scope(&self, path: &str) -> bool {
        self.scope.as_ref().is_none_or(|scope| scope.contains(path))
    }

    pub fn scoped(&self) -> bool {
        self.scope.is_some()
    }

    pub fn set_scope(&mut self, scope: Option<HashSet<String>>) -> Result<()> {
        self.scope = scope;
        self.rebuild_rows()
    }

    pub fn toggle_directory(&mut self, path: &str) -> Result<()> {
        if !self.collapsed.remove(path) {
            self.collapsed.insert(path.to_owned());
        }
        self.rebuild_rows()
    }

    pub fn visible_paths(&self, window: Range<usize>) -> Vec<String> {
        let visible = self.rows.get(window).into_iter().flatten();
        visible
            .filter_map(|row| match row {
                ReviewRow::File { index, .. } => {
                    self.files.get(*index).map(|file| file.path.clone())
                }
                ReviewRow::Directory { .. } => None,
            })
            .collect()
    }

    pub fn protect_files(&mut self, paths: Vec<String>) {
        self.parsed.protect(paths);
    }

    pub fn deselect(&mut self) {
        self.selected = None;
        self.diff.reset();
    }

    pub fn rows(&self) -> &[ReviewRow] {
        &self.rows
    }

    pub fn file_index(&self, path: &str) -> Option<usize> {
        self.files.iter().position(|file| file.path == path)
    }

    pub fn group_file<'a>(&'a self, path: &'a str) -> GroupFile<'a> {
        match self.file_index(path).and_then(|index| Some((index, self.entries.get(index)?))) {
            Some((index, entry)) => GroupFile::Loaded(index, entry),
            None => GroupFile::Unloaded(path),
        }
    }

    fn scoped_tree(&self) -> Result<Option<FileTree>> {
        let Some(scope) = &self.scope else {
            return Ok(None);
        };
        let mut tree = FileTree::default();
        for (index, path) in tree_paths(&self.files)?.iter().enumerate() {
            if scope.contains(path.as_str()) {
                tree.extend(std::slice::from_ref(path), index);
            }
        }
        Ok(Some(tree))
    }

    fn rebuild_rows(&mut self) -> Result<()> {
        let scoped = self.scoped_tree()?;
        self.rows = review_rows(
            &self.files,
            match &scoped {
                Some(tree) => tree,
                None => &self.tree,
            },
            &self.entries,
            &self.collapsed,
            &self.marks,
            &self.hotspots,
            &self.unresolved,
        )?;
        if let Some(from) = self.local.as_ref().map(|local| local.from) {
            for row in &mut self.rows {
                if let ReviewRow::File { index, local, .. } = row {
                    *local = *index >= from;
                }
            }
        }
        Ok(())
    }

    pub fn file_notice(&self, linked: bool) -> Option<SharedString> {
        let file = self.selected_file()?;
        if file.binary == Some(true) || (linked && self.local_diff_request().is_some()) {
            return None;
        }
        let metadata = metadata_change(file);
        match (file.patch.as_deref(), metadata) {
            (Some(""), Some(change)) => Some(change),
            (None, Some(change)) if file.additions.zip(file.deletions) == Some((0, 0)) => {
                Some(change)
            }
            (None, _) => Some(SharedString::from(missing_patch_reason(file))),
            _ => None,
        }
    }

    pub fn patch_block(&self) -> Option<&'static str> {
        match self.selected_file() {
            None => Some(copy::REVIEW_PATCH_NO_FILE),
            Some(file) if file.patch.is_none() => Some(missing_patch_reason(file)),
            Some(_) => None,
        }
    }

    pub fn pull_request_row(&self) -> Option<&PullRequestRowView> {
        self.row.as_ref()
    }

    fn build_pull_request_row(&self) -> Option<PullRequestRowView> {
        let request = self.request.as_ref()?;
        let head = Some(PullRequestHead {
            branch: request.source_branch.clone(),
            oid: request.head_oid.clone(),
            from_fork: request.from_fork,
        });
        let mut row = match self.target.source.as_deref() {
            Some(source) => {
                let mut row = source.clone();
                row.title = request.title.clone();
                row.head = head;
                row
            }
            None => self.unlisted_row(request),
        };
        let (mut passed, mut failed, mut cancelled, mut pending) = (0, 0, 0, 0);
        for check in self.checks.iter().filter(|check| !check.outdated) {
            match check.state {
                ReviewCheckState::Passed => passed += 1,
                ReviewCheckState::Failed => failed += 1,
                ReviewCheckState::Cancelled => cancelled += 1,
                ReviewCheckState::Running => pending += 1,
                ReviewCheckState::Skipped => {}
            }
        }
        row.detail.state = Some(query_state(request.state));
        row.detail.draft = request.draft;
        row.detail.description = (!request.body.trim().is_empty()).then(|| request.body.clone());
        row.detail.checks_block = self.checks_coverage.block();
        let cancelled = Some(cancelled);
        let unsuccessful = unsuccessful_checks(failed, cancelled);
        if row.detail.checks_block.is_none() {
            row.detail.unsuccessful_checks = Some(unsuccessful);
            let ci = checks_ci(CiCounts { passed, failed, cancelled, pending });
            row.set_ci(ci.map(|ci| RowCi { card: self.name_unsuccessful(ci.card), ..ci }));
            row.detail.checks = Some(copy::repo_pr_checks(passed, failed, cancelled, pending));
        } else {
            row.detail.unsuccessful_checks =
                row.detail.unsuccessful_checks.max((unsuccessful > 0).then_some(unsuccessful));
        }
        if self.checks_coverage == ChecksCoverage::ForkOnly {
            row.set_ci(Some(row_ci(FORK_PIPELINE_NOT_COUNTED.to_owned(), None)));
        }
        if row.detail.conflicts.is_some() || row.detail.mergeability.is_some() {
            row.detail.refresh_mergeability();
        }
        Some(row)
    }

    fn name_unsuccessful(&self, card: TooltipCard) -> TooltipCard {
        let current = self.checks.iter().filter(|check| !check.outdated);
        let unsuccessful: Vec<_> = [
            (ReviewCheckState::Failed, copy::REVIEW_CHECK_FAILED),
            (ReviewCheckState::Cancelled, copy::REVIEW_CHECK_CANCELLED),
        ]
        .into_iter()
        .flat_map(|(state, label)| {
            current
                .clone()
                .filter(move |check| check.state == state)
                .map(move |check| (label, check.name.to_string()))
        })
        .collect();
        let hidden = unsuccessful.len().saturating_sub(NAMED_CHECKS_MAX);
        let named = unsuccessful
            .into_iter()
            .take(NAMED_CHECKS_MAX)
            .fold(card, |card, (label, name)| card.row(label, name));
        if hidden > 0 { named.row(copy::PR_CHECKS_MORE, hidden.to_string()) } else { named }
    }

    fn unlisted_row(&self, request: &ProviderChangeRequest) -> PullRequestRowView {
        let target = &self.target;
        let summary = target.summary.as_deref();
        let loaded = NormalizedPullRequest {
            id: request.id.clone(),
            provider_repository_id: target.remote_id.clone(),
            remote_pull_request_id: request.id.clone(),
            number: i32::default(),
            title: request.title.clone(),
            state: query_state(request.state),
            head_oid: request.head_oid.clone(),
            fetched_at: i64::default(),
            base_oid: request.base_oid.clone(),
            author: Some(request.author.clone()),
            labels: None,
            review_decision: None,
            provider_updated_at: None,
            display: request.display.clone(),
        };
        let shown = row_detail(&loaded, &target.avatar_origin, i64::default());
        PullRequestRowView {
            provider_kind: target.provider_kind,
            key: format!("{REPO_PR_ROW_PREFIX}{}", request.number),
            connection_id: target.connection_id.clone(),
            repository_remote_id: target.remote_id.clone(),
            title: request.title.clone(),
            repository: target.full_path.clone(),
            number: request.number,
            reference: format!("{} #{}", target.full_path, request.number),
            pills: Vec::new(),
            author: Some(request.author.clone()),
            author_picture: author_picture(&loaded, &target.avatar_origin),
            avatar_origin: target.avatar_origin.clone(),
            account: None,
            account_unavailable: false,
            updated: None,
            web_url: Some(request.web_url.clone()),
            repository_web_url: target.web_url.clone(),
            reference_urls: target.reference_urls.clone(),
            repository_can_write: target.can_write,
            head: Some(PullRequestHead {
                branch: request.source_branch.clone(),
                oid: request.head_oid.clone(),
                from_fork: request.from_fork,
            }),
            detail: PullRequestRowDetail {
                created: summary.and_then(|summary| summary.created.clone()),
                created_absolute: summary.and_then(|summary| summary.created_absolute.clone()),
                conflicts: summary.and_then(|summary| summary.conflicts),
                labels: summary.and_then(|summary| summary.labels.clone()).or(shown.labels),
                reviewers: summary
                    .and_then(|summary| summary.reviewers.clone())
                    .or(shown.reviewers),
                change: summary.and_then(|summary| summary.change),
                stack_designation: target.stack_designation.clone(),
                summary: target.summary.clone(),
                ..PullRequestRowDetail::default()
            },
            viewer: ViewerSignals::default(),
            facts: RowFacts::default(),
        }
    }

    pub fn header(&self) -> Option<ReviewHeader> {
        let request = self.request.as_ref()?;
        Some(ReviewHeader {
            head_short: short_oid(&request.head_oid),
            state: state_label(request.state),
            draft: request.draft,
            from_fork: request.from_fork,
            web_url: request.web_url.clone(),
        })
    }
}

#[derive(Debug, Clone)]
pub struct ReviewHeader {
    pub head_short: String,
    pub state: &'static str,
    pub draft: bool,
    pub from_fork: bool,
    pub web_url: String,
}

pub(super) fn tree_paths(files: &[ProviderChangedFile]) -> Result<Vec<TreePath>> {
    files.iter().map(|file| TreePath::parse(&file.path)).collect()
}

pub struct Readability {
    drawable: HashSet<String>,
    errors: Vec<Error>,
    parsed: Vec<(String, Arc<DiffFile>)>,
}

pub struct PreparedFiles {
    files: Vec<ProviderChangedFile>,
    entries: Vec<FileEntry>,
    paths: Vec<TreePath>,
    readability: Readability,
}

pub fn files_failure_reportable(error: &Error, loaded_files: usize) -> bool {
    loaded_files == 0 || !matches!(error, Error::Transport { .. } | Error::RateLimited { .. })
}

pub fn read_files(files: &[ProviderChangedFile], visible: &[String]) -> Readability {
    let mut readability =
        Readability { drawable: HashSet::new(), errors: Vec::new(), parsed: Vec::new() };
    for file in files {
        match diff_file(file) {
            Ok(converted) if !converted.hunks.is_empty() => {
                readability.drawable.insert(file.path.clone());
                if visible.contains(&file.path)
                    || readability.parsed.len() < theme::REVIEW_PARSED_FILES_CAPACITY
                {
                    readability.parsed.push((file.path.clone(), Arc::new(converted)));
                }
            }
            Ok(_) => {}
            Err(error) => readability.errors.push(error),
        }
    }
    readability
}

pub fn prepare_files(
    mut known: HashSet<String>,
    files: Vec<ProviderChangedFile>,
) -> Result<PreparedFiles> {
    let files: Vec<ProviderChangedFile> =
        files.into_iter().filter(|file| known.insert(file.path.clone())).collect();
    Ok(PreparedFiles {
        entries: build_entries(&files)?,
        paths: tree_paths(&files)?,
        readability: read_files(&files, &[]),
        files,
    })
}

pub(super) fn build_entries(files: &[ProviderChangedFile]) -> Result<Vec<FileEntry>> {
    files
        .iter()
        .map(|file| {
            Ok(FileEntry {
                title: SharedString::from(file.path.clone()),
                path: SharedString::from(file.path.clone()),
                status: StatusCode::from(file.kind),
                stats: stats_of(file)?,
                stats_reason: stats_reason_of(file),
            })
        })
        .collect()
}

type ThreadRefusal = (&'static str, Error);

fn thread_comment(
    comment: &ProviderReviewComment,
    original: Option<&[String]>,
    language: Option<SyntaxLanguage>,
    viewer_can_dismiss: bool,
    origin: &AvatarOrigin,
    reference_urls: Option<&ReferenceUrls>,
) -> ReviewThreadComment {
    ReviewThreadComment {
        node_id: comment.node_id.clone(),
        kind: comment.kind,
        author: SharedString::from(comment.author.login.clone()),
        picture: login_picture(origin, &comment.author.login),
        bot: comment.author.kind == Some(ProviderActorKind::Bot),
        association: comment.author_association,
        created_at: SharedString::from(comment.created_at.clone()),
        edited: comment.last_edited_at.is_some(),
        body: SharedString::from(comment.body.clone()),
        segments: anchor_segments(
            body_segments(&link_references(&comment.body, reference_urls)),
            original,
            language,
        ),
        reactions: comment.reactions.clone(),
        minimized: comment.minimized.clone(),
        permissions: comment.permissions,
        review_state: comment.review_state,
        viewer_can_dismiss,
    }
}

fn thread_order(left: &ReviewThread, right: &ReviewThread) -> Ordering {
    left.state
        .cmp(&right.state)
        .then_with(|| compare_paths(left.path.as_deref(), right.path.as_deref()))
        .then_with(|| left.line.cmp(&right.line))
        .then_with(|| left.id.cmp(&right.id))
}

fn compare_paths(left: Option<&str>, right: Option<&str>) -> Ordering {
    match (left, right) {
        (Some(left), Some(right)) => natural(left, right),
        (None, None) => Ordering::Equal,
        (None, Some(_)) => Ordering::Less,
        (Some(_), None) => Ordering::Greater,
    }
}

fn refuse<T>(
    result: Result<Option<T>>,
    summary: &'static str,
    refusals: &mut Vec<ThreadRefusal>,
) -> Option<T> {
    match result {
        Ok(value) => value,
        Err(error) => {
            refusals.push((summary, error));
            None
        }
    }
}

fn recolor_thread(thread: &ReviewThread, diff: &DiffModel) -> Option<ReviewThread> {
    let path = thread.path.as_deref()?;
    let language = syntax_language(path)?;
    let hunk = thread.hunk.as_deref()?;
    let sided: Vec<DiffLine> = hunk.iter().map(HunkLine::to_diff).collect();
    let sources = [
        diff.cached_source(language, path, DiffSide::Old),
        diff.cached_source(language, path, DiffSide::New),
    ];
    let hunk_emphases = recolor_sourced(&sided, thread.hunk_emphases.clone(), sources)?;
    Some(ReviewThread { hunk_emphases, ..thread.clone() })
}

fn thread_rows(
    comments: &[ProviderReviewComment],
    head_oid: &str,
    viewer_can_dismiss: bool,
    origin: &AvatarOrigin,
    reference_urls: Option<&ReferenceUrls>,
    diff: &DiffModel,
) -> (Vec<Arc<ReviewThread>>, Vec<ThreadRefusal>) {
    let mut refusals = Vec::new();
    let mut threads: Vec<ReviewThread> = Vec::new();
    for group in ProviderReviewThread::group(comments) {
        let [head, ..] = group.comments.as_slice() else {
            continue;
        };
        let resolved = group.comments.iter().any(|comment| comment.resolved == Some(true));
        let outdated = head.outdated == Some(true)
            || head.head_oid.as_deref().is_some_and(|oid| oid != head_oid);
        let state = if head.path.is_none() {
            ReviewThreadState::Conversation
        } else if resolved {
            ReviewThreadState::Resolved
        } else if outdated {
            ReviewThreadState::Outdated
        } else {
            ReviewThreadState::Unresolved
        };
        let location = match &head.path {
            Some(path) => copy::review_thread_location(path, head.line),
            None => copy::REVIEW_THREAD_GENERAL.to_owned(),
        };
        let anchor =
            refuse(place(head, outdated), copy::REVIEW_THREAD_ANCHOR_REFUSED, &mut refusals)
                .or_else(|| {
                    head.path.clone().map(|path| ThreadAnchor { path, slot: ThreadSlot::Outdated })
                });
        let hunk = refuse(
            head.diff_hunk.as_deref().map(parse_hunk).transpose().map(Option::flatten),
            copy::REVIEW_THREAD_HUNK_REFUSED,
            &mut refusals,
        );
        let anchored = match (anchor.as_ref(), hunk.as_deref(), outdated) {
            (Some(anchor), Some(hunk), false) => refuse(
                anchored_original(anchor, hunk, head.original_line),
                copy::REVIEW_THREAD_ORIGINAL_REFUSED,
                &mut refusals,
            ),
            _ => None,
        };
        let original: Option<Vec<String>> =
            anchored.as_ref().map(|lines| lines.iter().map(|line| line.text.to_string()).collect());
        let raw_original: Option<Vec<String>> =
            anchored.map(|lines| lines.iter().map(|line| line.raw.to_string()).collect());
        let language = head.path.as_deref().and_then(syntax_language);
        let path = head.path.as_deref();
        let hunk_emphases = hunk.as_deref().map_or_else(Vec::new, |lines| {
            let sided: Vec<DiffLine> = lines.iter().map(HunkLine::to_diff).collect();
            sourced_emphases(
                language,
                &sided,
                |line| diff_text(&line.content),
                |language, side| {
                    let path = path?;
                    diff.cached_source(language, path, side)
                },
            )
        });
        threads.push(ReviewThread {
            id: head.thread_id.clone(),
            root_comment_id: head.node_id.clone(),
            can_reply: head.viewer_can_reply,
            can_resolve: head.viewer_can_resolve,
            state,
            location: SharedString::from(location),
            path: head.path.clone(),
            line: head.line,
            outdated,
            anchor,
            hunk,
            hunk_emphases,
            raw_original,
            comments: group
                .comments
                .iter()
                .map(|comment| {
                    thread_comment(
                        comment,
                        original.as_deref(),
                        language,
                        viewer_can_dismiss,
                        origin,
                        reference_urls,
                    )
                })
                .collect(),
        });
    }
    threads.sort_by(thread_order);
    (threads.into_iter().map(Arc::new).collect(), refusals)
}

fn unresolved_by_path(threads: &[Arc<ReviewThread>]) -> HashMap<String, usize> {
    let mut counts = HashMap::new();
    for path in threads
        .iter()
        .filter(|thread| thread.state == ReviewThreadState::Unresolved)
        .filter_map(|thread| thread.path.as_deref())
    {
        *counts.entry(path.to_owned()).or_insert(0) += 1;
    }
    counts
}

fn check_state_of(check: &ProviderCheck) -> ReviewCheckState {
    match CheckOutcome::of_check(check) {
        CheckOutcome::Failed => ReviewCheckState::Failed,
        CheckOutcome::Cancelled => ReviewCheckState::Cancelled,
        CheckOutcome::Passed => ReviewCheckState::Passed,
        CheckOutcome::Neutral => ReviewCheckState::Skipped,
        CheckOutcome::Running | CheckOutcome::Pending | CheckOutcome::Unknown => {
            ReviewCheckState::Running
        }
    }
}

fn check_duration(check: &ProviderCheck) -> CheckDuration {
    let (started, completed) = match (check.started_at.as_deref(), check.completed_at.as_deref()) {
        (Some(started), Some(completed)) => (started, completed),
        (_, None) => return CheckDuration::NotFinished,
        (None, Some(_)) => return CheckDuration::Unavailable,
    };
    let elapsed = instant(Some(started))
        .zip(instant(Some(completed)))
        .and_then(|(started, completed)| completed.signed_duration_since(started).to_std().ok());
    match elapsed {
        Some(span) => {
            CheckDuration::Elapsed { label: SharedString::from(copy::elapsed_label(span)), span }
        }
        None => CheckDuration::Unavailable,
    }
}

fn check_rows<'a>(checks: impl Iterator<Item = &'a ProviderCheck>, head_oid: &str) -> CheckRows {
    let mut pairs: Vec<(ReviewCheck, &ProviderCheck)> = checks
        .map(|check| {
            let row = ReviewCheck {
                job_id: check.job_id.clone(),
                name: SharedString::from(escape_control(&check.name)),
                state: check_state_of(check),
                workflow: check.workflow.clone().map(SharedString::from),
                url: check.web_url.clone(),
                outdated: check.superseded
                    || (!check.head_oid.is_empty() && check.head_oid != head_oid),
                duration: check_duration(check),
                bar: None,
                run_id: check.run_id.as_deref().map(escape_control),
                run_number: check.run_number,
                attempt: check.attempt,
                failure_excerpt: check
                    .failure_excerpt
                    .as_deref()
                    .filter(|excerpt| !excerpt.trim().is_empty())
                    .map(|excerpt| SharedString::from(escape_control(excerpt))),
            };
            (row, check)
        })
        .collect();
    pairs.sort_by(|(left, _), (right, _)| {
        left.run_id
            .is_none()
            .cmp(&right.run_id.is_none())
            .then_with(|| right.run_number.cmp(&left.run_number))
            .then_with(|| left.run_id.cmp(&right.run_id))
            .then_with(|| left.state.cmp(&right.state))
            .then_with(|| natural(&left.name, &right.name))
    });
    let longest = pairs.iter().filter_map(|(row, _)| row.duration.span()).max();
    for (row, _) in &mut pairs {
        row.bar = longest
            .zip(row.duration.span())
            .and_then(|(longest, span)| check_bar(row.duration.label()?, span, longest));
    }
    let mut runs = Vec::new();
    let mut start = 0;
    for chunk in pairs.chunk_by(|(left, _), (right, _)| left.run_id == right.run_id) {
        let end = start + chunk.len();
        runs.push(check_run(chunk, start..end));
        start = end;
    }
    CheckRows { rows: pairs.into_iter().map(|(row, _)| row).collect(), runs }
}

fn instant(value: Option<&str>) -> Option<DateTime<FixedOffset>> {
    DateTime::parse_from_rfc3339(value?).ok()
}

fn check_run(chunk: &[(ReviewCheck, &ProviderCheck)], rows: Range<usize>) -> CheckRun {
    let first = chunk.first().map(|(row, _)| row);
    let label = first.and_then(|row| match (row.run_number, &row.run_id) {
        (Some(number), Some(_)) => Some(number.to_string()),
        (None, Some(run_id)) => Some(run_id.clone()),
        (_, None) => None,
    });
    let earliest = chunk.iter().filter_map(|(_, check)| instant(check.started_at.as_deref())).min();
    let total = chunk
        .iter()
        .map(|(_, check)| instant(check.completed_at.as_deref()))
        .collect::<Option<Vec<_>>>()
        .and_then(|ends| ends.into_iter().max())
        .zip(earliest)
        .and_then(|(end, start)| end.signed_duration_since(start).to_std().ok())
        .map(|span| SharedString::from(copy::elapsed_label(span)));
    CheckRun {
        label,
        started: earliest.map(|started| started.timestamp()),
        attempt: chunk.iter().filter_map(|(row, _)| row.attempt).max(),
        total,
        rows,
    }
}

fn check_bar(label: SharedString, span: Duration, longest: Duration) -> Option<CheckBar> {
    (!longest.is_zero()).then(|| {
        let percent = (span.div_duration_f32(longest) * theme::PROGRESS_FULL_PERCENT)
            .clamp(CHECK_BAR_MIN_PERCENT, theme::PROGRESS_FULL_PERCENT);
        CheckBar {
            percent: percent as u8,
            hint: SharedString::from(copy::review_check_bar_hint(
                &label,
                &copy::elapsed_label(longest),
            )),
        }
    })
}

pub(super) fn review_rows(
    files: &[ProviderChangedFile],
    tree: &FileTree,
    entries: &[FileEntry],
    collapsed: &HashSet<String>,
    marks: &ReviewMarks,
    hotspots: &HashMap<String, u32>,
    unresolved: &HashMap<String, usize>,
) -> Result<Vec<ReviewRow>> {
    let is_reviewed =
        |index: usize| files.get(index).is_some_and(|file| marks.is_reviewed(&file.path));
    tree.rows(collapsed, is_reviewed)
        .into_iter()
        .map(|row| match row {
            DetailRow::File { index, depth, label } => {
                let entry = entries.get(index).cloned().ok_or_else(|| Error::Validation {
                    reason: copy::REVIEW_FILE_INDEX_INVALID.to_owned(),
                })?;
                let file = files.get(index);
                let reviewed = is_reviewed(index);
                let hotspot = file.and_then(|file| hotspots.get(&file.path)).copied();
                let unresolved = file.and_then(|file| unresolved.get(&file.path)).copied();
                Ok(ReviewRow::File {
                    index,
                    depth,
                    label,
                    entry,
                    reviewed,
                    hotspot,
                    unresolved,
                    local: false,
                })
            }
            DetailRow::Directory { path, label, depth, files, reviewed, collapsed } => {
                Ok(ReviewRow::Directory { path, label, depth, files, reviewed, collapsed })
            }
        })
        .collect()
}

pub(super) fn query_state(state: ProviderRequestState) -> PrQueryState {
    match state {
        ProviderRequestState::Open => PrQueryState::Open,
        ProviderRequestState::Closed => PrQueryState::Closed,
        ProviderRequestState::Merged => PrQueryState::Merged,
        ProviderRequestState::Locked => PrQueryState::Locked,
    }
}

pub(super) fn state_label(state: ProviderRequestState) -> &'static str {
    match state {
        ProviderRequestState::Open => copy::REVIEW_STATE_OPEN,
        ProviderRequestState::Closed => copy::REVIEW_STATE_CLOSED,
        ProviderRequestState::Merged => copy::REVIEW_STATE_MERGED,
        ProviderRequestState::Locked => copy::REVIEW_STATE_LOCKED,
    }
}

pub(super) fn state_tone(state: ProviderRequestState) -> BadgeTone {
    match state {
        ProviderRequestState::Open => BadgeTone::Success,
        ProviderRequestState::Closed => BadgeTone::Danger,
        ProviderRequestState::Merged => BadgeTone::Accent,
        ProviderRequestState::Locked => BadgeTone::Neutral,
    }
}

fn metadata_change(file: &ProviderChangedFile) -> Option<SharedString> {
    let renamed =
        file.previous_path.as_ref().filter(|previous| **previous != file.path).map(|previous| {
            format!("{previous}{}{}", copy::REVIEW_PATH_CHANGE_SEPARATOR, file.path)
        });
    let mode = file.mode_change.as_ref().map(|change| {
        format!(
            "{}{}{}{}",
            copy::REVIEW_MODE_LABEL,
            change.old,
            copy::REVIEW_PATH_CHANGE_SEPARATOR,
            change.new
        )
    });
    let parts: Vec<String> = renamed.into_iter().chain(mode).collect();
    (!parts.is_empty()).then(|| SharedString::from(parts.join(copy::REVIEW_NOTICE_SEPARATOR)))
}

fn missing_patch_reason(file: &ProviderChangedFile) -> &'static str {
    match file.patch_gap {
        _ if file.binary == Some(true) => copy::REVIEW_PATCH_BINARY,
        Some(ProviderPatchGap::TooLarge) => copy::REVIEW_PATCH_TOO_LARGE,
        Some(ProviderPatchGap::Collapsed) => copy::REVIEW_PATCH_COLLAPSED,
        Some(ProviderPatchGap::ReadLimit) => copy::REVIEW_PATCH_OVER_LIMIT,
        None if file.additions.zip(file.deletions) == Some((0, 0)) => copy::REVIEW_PATCH_NO_TEXT,
        None => copy::REVIEW_PATCH_UNAVAILABLE,
    }
}

fn stats_of(file: &ProviderChangedFile) -> Result<FileStats> {
    if file.binary == Some(true) {
        return Ok(FileStats::Binary);
    }
    match file.additions.zip(file.deletions) {
        Some((additions, deletions)) => {
            let count = |value: u64| {
                u32::try_from(value).map_err(|_| Error::Validation {
                    reason: copy::REVIEW_COUNT_INVALID.to_owned(),
                })
            };
            Ok(FileStats::Ready(LineCounts {
                additions: count(additions)?,
                deletions: count(deletions)?,
            }))
        }
        None => Ok(FileStats::Unavailable),
    }
}

fn stats_reason_of(file: &ProviderChangedFile) -> Option<SharedString> {
    (file.binary != Some(true) && file.additions.zip(file.deletions).is_none())
        .then_some(SharedString::from(copy::STATS_UNAVAILABLE_PROVIDER))
}

fn overlapping_lines(file: &DiffFile, range: Option<(u32, u32)>) -> Vec<DiffLine> {
    let overlaps = |hunk: &shared_types::DiffHunk| {
        range.is_none_or(|(start, end)| {
            hunk.new_start <= end && start < hunk.new_start.saturating_add(hunk.new_lines.max(1))
        })
    };
    let any_overlap = file.hunks.iter().any(overlaps);
    file.hunks
        .iter()
        .filter(|hunk| !any_overlap || overlaps(hunk))
        .flat_map(|hunk| hunk.lines.iter().cloned())
        .collect()
}

fn diff_file(file: &ProviderChangedFile) -> Result<DiffFile> {
    let status = file.kind;
    let binary = file.binary == Some(true);
    let hunks = if binary {
        Vec::new()
    } else {
        gitvane_core::provider_patch::parse_provider_patch(file.patch.as_deref())?
    };
    let old_path = match status {
        DiffFileStatus::Added => None,
        _ => file.previous_path.clone().or_else(|| Some(file.path.clone())),
    };
    let new_path = match status {
        DiffFileStatus::Deleted => None,
        _ => Some(file.path.clone()),
    };
    Ok(DiffFile {
        context: None,
        context_unavailable_reason: None,
        old_path,
        new_path,
        status,
        binary,
        old_blob: None,
        new_blob: None,
        encoding: None,
        hunks,
        content_unchanged: false,
    })
}

pub fn patch_download_name(path: &str) -> String {
    let last = path.rsplit_once(['/', '\\']).map_or(path, |(_, tail)| tail);
    let base: String = last.chars().filter(|character| !character.is_control()).collect();
    let base = base.trim();
    match base {
        "" | "." | ".." => copy::REVIEW_PATCH_FALLBACK_NAME.to_owned(),
        base => format!("{base}{}", copy::REVIEW_PATCH_SUFFIX),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ChecksCoverage {
    Unloaded,
    Partial,
    ForkOnly,
    Complete,
}

impl ChecksCoverage {
    fn block(self) -> Option<&'static str> {
        match self {
            Self::Unloaded | Self::Partial => Some(copy::PR_ACTION_CHECKS_UNKNOWN),
            Self::ForkOnly => Some(copy::PR_ACTION_CHECKS_FORK),
            Self::Complete => None,
        }
    }
}

fn checks_coverage(status: &ProviderReviewStatus) -> ChecksCoverage {
    let complete = status.checks.next_cursor.is_none()
        && status.statuses.next_cursor.is_none()
        && !status.diagnostics.iter().any(is_checks_diagnostic);
    let fork_only = status.checks.only_in_fork() && status.statuses.items.is_empty();
    match (complete, fork_only) {
        (false, _) => ChecksCoverage::Partial,
        (true, true) => ChecksCoverage::ForkOnly,
        (true, false) => ChecksCoverage::Complete,
    }
}

fn is_checks_diagnostic(diagnostic: &ProviderReviewDiagnostic) -> bool {
    matches!(
        diagnostic.kind,
        ProviderReviewDiagnosticKind::Checks | ProviderReviewDiagnosticKind::Statuses
    )
}

pub fn split_status_diagnostics(status: &ProviderReviewStatus) -> (Vec<String>, Vec<String>) {
    let (checks, other): (Vec<_>, Vec<_>) =
        status.diagnostics.iter().partition(|diagnostic| is_checks_diagnostic(diagnostic));
    let messages = |diagnostics: Vec<&ProviderReviewDiagnostic>| {
        diagnostics.into_iter().map(|diagnostic| diagnostic.message.clone()).collect()
    };
    (messages(checks), messages(other))
}
