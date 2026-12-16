use std::borrow::Borrow;
use std::cmp::Reverse;
use std::collections::BTreeSet;
use std::ops::Range;

use shared_types::pr_query::{PrQueryState, repository_matches_pattern};
use shared_types::pull_request_ipc::{
    NormalizedPullRequest, PrReviewDecision, PullRequestMergeability,
    PullRequestReviewerDisplayKind, PullRequestReviewerDisplayState,
};
use shared_types::text_safety::is_bidi_control;

use super::detail::initials;
use super::pull_requests::{PullRequestRowView, ci_tone};
use super::stack::{CiState, ci_state};
use crate::atoms::{AvatarSource, BadgeTone};
use crate::copy;
use crate::messages::escape_control;

pub const MAX_QUERY_TERMS: usize = 32;
pub const MAX_TOKEN_CHARS: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FacetRefusal {
    NotEditable,
    TermLimit,
    OpenQuote,
}
pub const SUGGESTION_MAX_DISTANCE: usize = 3;
pub const MAX_VALUE_SUGGESTIONS: usize = 8;

pub(super) const VIEWER_ALIAS: &str = "@me";
const HANDLE_PREFIX: char = '@';
pub(super) const NEGATION_PREFIX: char = '-';
pub(super) const KEY_SEPARATOR: char = ':';
pub(super) const VALUE_SEPARATOR: char = ',';
pub(super) const QUOTE: char = '"';
const REFERENCE_PREFIX: char = '#';
pub(super) const TEXT_SEPARATOR: &str = " ";

pub(super) const KEY_IS: &str = "is";
pub(super) const KEY_AUTHOR: &str = "author";
pub(super) const KEY_ASSIGNEE: &str = "assignee";
pub(super) const KEY_REVIEW_REQUESTED: &str = "review-requested";
const KEY_TEAM_REVIEW_REQUESTED: &str = "team-review-requested";
const KEY_REVIEWED_BY: &str = "reviewed-by";
pub(super) const KEY_LABEL: &str = "label";
pub(super) const KEY_CI: &str = "ci";
const KEY_REVIEW: &str = "review";
const KEY_BASE: &str = "base";
const KEY_HEAD: &str = "head";
const KEY_STACK: &str = "stack";
pub(super) const KEY_REPO: &str = "repo";
pub(super) const KEY_REPO_ID: &str = "repo-id";
pub(super) const KEY_HEAD_OID: &str = "head-oid";
pub(super) const KEY_STACKED_ON: &str = "stacked-on";
const KEY_SORT: &str = "sort";

pub(super) const IS_OPEN: &str = "open";
pub(super) const IS_CLOSED: &str = "closed";
pub(super) const IS_MERGED: &str = "merged";
pub(super) const IS_LOCKED: &str = "locked";
pub(super) const IS_CONFLICT: &str = "conflict";
pub(super) const IS_STACKED: &str = "stacked";
const STATE_VALUES: [&str; 3] = [IS_OPEN, IS_CLOSED, IS_MERGED];
const IS_DRAFT: &str = "draft";

const CI_SUCCESS: &str = "success";
const CI_FAILURE: &str = "failure";
const CI_PENDING: &str = "pending";

const REVIEW_APPROVED: &str = "approved";
const REVIEW_CHANGES: &str = "changes";
const REVIEW_REQUIRED: &str = "required";
const REVIEW_NONE: &str = "none";

const SORT_NEWEST: &str = "newest";
const SORT_OLDEST: &str = "oldest";
const SORT_UPDATED: &str = "updated";
const SORT_COMMENTS: &str = "comments";
const SORT_SIZE: &str = "size";

trait Vocabulary: Sized + Copy + PartialEq + 'static {
    const ALL: &'static [Self];

    fn value(self) -> &'static str;

    fn parse(value: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|candidate| candidate.value() == value)
    }

    fn names() -> Vec<&'static str> {
        Self::ALL.iter().map(|candidate| candidate.value()).collect()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IsValue {
    Open,
    Closed,
    Merged,
    Locked,
    Draft,
    Conflict,
    Stacked,
}

impl Vocabulary for IsValue {
    const ALL: &'static [Self] = &[
        Self::Open,
        Self::Closed,
        Self::Merged,
        Self::Locked,
        Self::Draft,
        Self::Conflict,
        Self::Stacked,
    ];

    fn value(self) -> &'static str {
        match self {
            Self::Open => IS_OPEN,
            Self::Closed => IS_CLOSED,
            Self::Merged => IS_MERGED,
            Self::Locked => IS_LOCKED,
            Self::Draft => IS_DRAFT,
            Self::Conflict => IS_CONFLICT,
            Self::Stacked => IS_STACKED,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CiBucket {
    Success,
    Failure,
    Pending,
}

impl Vocabulary for CiBucket {
    const ALL: &'static [Self] = &[Self::Failure, Self::Success, Self::Pending];

    fn value(self) -> &'static str {
        match self {
            Self::Success => CI_SUCCESS,
            Self::Failure => CI_FAILURE,
            Self::Pending => CI_PENDING,
        }
    }
}

impl CiBucket {
    pub fn label(self) -> &'static str {
        match self {
            Self::Success => copy::PR_FACET_CI_SUCCESS,
            Self::Failure => copy::PR_FACET_CI_FAILURE,
            Self::Pending => copy::PR_FACET_CI_PENDING,
        }
    }

    fn of(state: CiState) -> Option<Self> {
        match state {
            CiState::Success => Some(Self::Success),
            CiState::Failure => Some(Self::Failure),
            CiState::Running | CiState::Pending => Some(Self::Pending),
            CiState::Neutral | CiState::Unknown => None,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ReviewBucket {
    Approved,
    Changes,
    Required,
    #[default]
    Unreviewed,
}

impl Vocabulary for ReviewBucket {
    const ALL: &'static [Self] = &[Self::Unreviewed, Self::Required, Self::Approved, Self::Changes];

    fn value(self) -> &'static str {
        match self {
            Self::Approved => REVIEW_APPROVED,
            Self::Changes => REVIEW_CHANGES,
            Self::Required => REVIEW_REQUIRED,
            Self::Unreviewed => REVIEW_NONE,
        }
    }
}

impl ReviewBucket {
    pub fn label(self) -> &'static str {
        match self {
            Self::Approved => copy::PR_FACET_REVIEW_APPROVED,
            Self::Changes => copy::PR_FACET_REVIEW_CHANGES,
            Self::Required => copy::PR_FACET_REVIEW_REQUIRED,
            Self::Unreviewed => copy::PR_FACET_REVIEW_NONE,
        }
    }

    pub(super) fn of(
        decision: Option<PrReviewDecision>,
        reviewer_states: &[Option<PullRequestReviewerDisplayState>],
    ) -> Self {
        match decision {
            Some(PrReviewDecision::Approved) => Self::Approved,
            Some(PrReviewDecision::ChangesRequested)
                if !reviewer_states
                    .contains(&Some(PullRequestReviewerDisplayState::ChangesRequested))
                    && reviewer_states.iter().copied().any(is_requested) =>
            {
                Self::Required
            }
            Some(PrReviewDecision::ChangesRequested) => Self::Changes,
            Some(PrReviewDecision::ReviewRequired) => Self::Required,
            None => Self::from_reviewer_states(reviewer_states),
        }
    }

    fn from_reviewer_states(states: &[Option<PullRequestReviewerDisplayState>]) -> Self {
        let any = |wanted: PullRequestReviewerDisplayState| states.contains(&Some(wanted));
        if states.is_empty() {
            Self::Unreviewed
        } else if any(PullRequestReviewerDisplayState::ChangesRequested) {
            Self::Changes
        } else if any(PullRequestReviewerDisplayState::Approved) {
            Self::Approved
        } else {
            Self::Required
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PrListSort {
    #[default]
    Newest,
    Oldest,
    Updated,
    Comments,
    Size,
}

impl PrListSort {
    pub const ORDERED: &'static [Self] = <Self as Vocabulary>::ALL;

    pub fn sort_rows<R: Borrow<PullRequestRowView>>(self, rows: &mut [R]) {
        match self {
            Self::Newest => rows.sort_by_key(|row| Reverse(row.borrow().number)),
            Self::Oldest => rows.sort_by_key(|row| row.borrow().number),
            Self::Updated => rows.sort_by_key(|row| {
                let row = row.borrow();
                Reverse((row.facts.updated_at, row.number))
            }),
            Self::Comments => rows.sort_by_key(|row| {
                let row = row.borrow();
                Reverse((row.facts.comment_count, row.number))
            }),
            Self::Size => rows.sort_by_key(|row| {
                let row = row.borrow();
                Reverse((row_size(row), row.number))
            }),
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Newest => copy::PR_FACET_SORT_NEWEST,
            Self::Oldest => copy::PR_FACET_SORT_OLDEST,
            Self::Updated => copy::PR_FACET_SORT_UPDATED,
            Self::Comments => copy::PR_FACET_SORT_COMMENTS,
            Self::Size => copy::PR_FACET_SORT_SIZE,
        }
    }
}

impl Vocabulary for PrListSort {
    const ALL: &'static [Self] =
        &[Self::Newest, Self::Oldest, Self::Updated, Self::Comments, Self::Size];

    fn value(self) -> &'static str {
        match self {
            Self::Newest => SORT_NEWEST,
            Self::Oldest => SORT_OLDEST,
            Self::Updated => SORT_UPDATED,
            Self::Comments => SORT_COMMENTS,
            Self::Size => SORT_SIZE,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReviewerFact {
    pub login: String,
    pub team: bool,
    pub state: Option<PullRequestReviewerDisplayState>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RowFacts {
    pub author: Option<String>,
    pub base: Option<String>,
    pub head: Option<String>,
    pub ci: Option<CiBucket>,
    pub labels: Vec<String>,
    pub assignees: Vec<String>,
    pub reviewers: Vec<ReviewerFact>,
    pub stack: Option<String>,
    pub conflicting: bool,
    pub repository_id: String,
    pub stacked_on: Vec<String>,
    pub review: ReviewBucket,
    pub comment_count: Option<i64>,
    pub updated_at: Option<i64>,
    pub search_text: String,
}

pub(super) fn is_requested(state: Option<PullRequestReviewerDisplayState>) -> bool {
    state == Some(PullRequestReviewerDisplayState::Requested)
}

pub(super) fn has_reviewed(state: Option<PullRequestReviewerDisplayState>) -> bool {
    matches!(
        state,
        Some(
            PullRequestReviewerDisplayState::Commented
                | PullRequestReviewerDisplayState::Approved
                | PullRequestReviewerDisplayState::ChangesRequested
                | PullRequestReviewerDisplayState::Dismissed
        )
    )
}

impl RowFacts {
    pub(super) fn of(pull_request: &NormalizedPullRequest, repository_path: &str) -> Self {
        let display = &pull_request.display;
        let reviewers: Vec<ReviewerFact> = display
            .reviewers
            .iter()
            .flatten()
            .map(|reviewer| ReviewerFact {
                login: reviewer.login.to_lowercase(),
                team: reviewer.kind == Some(PullRequestReviewerDisplayKind::Team),
                state: reviewer.state,
            })
            .collect();
        let reviewer_states: Vec<Option<PullRequestReviewerDisplayState>> =
            reviewers.iter().map(|reviewer| reviewer.state).collect();
        let mut search_text = String::new();
        let texts = std::iter::once(pull_request.title.as_str())
            .chain(std::iter::once(repository_path))
            .chain(pull_request.author.as_deref())
            .chain(display.labels.iter().flatten().map(|label| label.name.as_str()));
        search_text.push_str(&pull_request.number.to_string());
        for text in texts {
            search_text.push_str(TEXT_SEPARATOR);
            search_text.extend(text.chars().flat_map(char::to_lowercase));
        }
        Self {
            author: pull_request.author.as_deref().map(str::to_lowercase),
            base: display.base_branch.as_deref().map(str::to_lowercase),
            head: display.head_branch.as_deref().map(str::to_lowercase),
            ci: display
                .ci_rollup
                .as_deref()
                .and_then(|rollup| CiBucket::of(ci_state(&rollup.to_lowercase()))),
            labels: display
                .labels
                .iter()
                .flatten()
                .map(|label| label.name.to_lowercase())
                .collect(),
            assignees: display
                .assignees
                .iter()
                .flatten()
                .map(|assignee| assignee.login.to_lowercase())
                .collect(),
            reviewers,
            stack: display.stack_name.as_deref().map(str::to_lowercase),
            conflicting: display.mergeability == Some(PullRequestMergeability::Conflicting),
            repository_id: pull_request.provider_repository_id.to_lowercase(),
            stacked_on: Vec::new(),
            review: ReviewBucket::of(pull_request.review_decision, &reviewer_states),
            comment_count: display.comment_count,
            updated_at: pull_request.provider_updated_at,
            search_text,
        }
    }
}

fn reviewer_matches(
    facts: &RowFacts,
    team: bool,
    login: &str,
    state: fn(Option<PullRequestReviewerDisplayState>) -> bool,
) -> bool {
    facts
        .reviewers
        .iter()
        .any(|reviewer| reviewer.team == team && reviewer.login == login && state(reviewer.state))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TermKey {
    Is,
    Author,
    Assignee,
    ReviewRequested,
    TeamReviewRequested,
    ReviewedBy,
    Label,
    Ci,
    Review,
    Base,
    Head,
    Stack,
    Repo,
    RepoId,
    HeadOid,
    StackedOn,
    Sort,
    Text,
    Unknown,
}

impl TermKey {
    fn from_name(name: &str) -> Self {
        match name {
            KEY_IS => Self::Is,
            KEY_AUTHOR => Self::Author,
            KEY_ASSIGNEE => Self::Assignee,
            KEY_REVIEW_REQUESTED => Self::ReviewRequested,
            KEY_TEAM_REVIEW_REQUESTED => Self::TeamReviewRequested,
            KEY_REVIEWED_BY => Self::ReviewedBy,
            KEY_LABEL => Self::Label,
            KEY_CI => Self::Ci,
            KEY_REVIEW => Self::Review,
            KEY_BASE => Self::Base,
            KEY_HEAD => Self::Head,
            KEY_STACK => Self::Stack,
            KEY_REPO => Self::Repo,
            KEY_REPO_ID => Self::RepoId,
            KEY_HEAD_OID => Self::HeadOid,
            KEY_STACKED_ON => Self::StackedOn,
            KEY_SORT => Self::Sort,
            _ => Self::Unknown,
        }
    }

    fn allowed(self) -> Option<Vec<&'static str>> {
        match self {
            Self::Is => Some(IsValue::names()),
            Self::Ci => Some(CiBucket::names()),
            Self::Review => Some(ReviewBucket::names()),
            Self::Sort => Some(PrListSort::names()),
            _ => None,
        }
    }

    fn matches(self, value: &str, row: &PullRequestRowView) -> bool {
        let is_viewer = value == VIEWER_ALIAS;
        let facts = &row.facts;
        let same = |field: &Option<String>| field.as_deref() == Some(value);
        match self {
            Self::Is => IsValue::parse(value).is_some_and(|wanted| match wanted {
                IsValue::Draft => row.detail.draft,
                IsValue::Open => row.detail.state == Some(PrQueryState::Open),
                IsValue::Closed => row.detail.state == Some(PrQueryState::Closed),
                IsValue::Merged => row.detail.state == Some(PrQueryState::Merged),
                IsValue::Locked => row.detail.state == Some(PrQueryState::Locked),
                IsValue::Conflict => facts.conflicting,
                IsValue::Stacked => facts.stack.is_some(),
            }),
            Self::Author if is_viewer => row.viewer.authored,
            Self::Author => same(&facts.author),
            Self::Assignee if is_viewer => row.viewer.assigned,
            Self::Assignee => facts.assignees.iter().any(|assignee| assignee == value),
            Self::ReviewRequested if is_viewer => row.viewer.review_requested,
            Self::ReviewRequested => reviewer_matches(facts, false, value, is_requested),
            Self::TeamReviewRequested if is_viewer => row.viewer.team_review_requested,
            Self::TeamReviewRequested => reviewer_matches(facts, true, value, is_requested),
            Self::ReviewedBy if is_viewer => row.viewer.reviewed,
            Self::ReviewedBy => reviewer_matches(facts, false, value, has_reviewed),
            Self::Label => facts.labels.iter().any(|label| label == value),
            Self::Ci => CiBucket::parse(value).is_some_and(|wanted| facts.ci == Some(wanted)),
            Self::Review => ReviewBucket::parse(value) == Some(facts.review),
            Self::Base => same(&facts.base),
            Self::Head => same(&facts.head),
            Self::Stack => same(&facts.stack),
            Self::Repo => repository_matches_pattern(&row.repository, value),
            Self::RepoId => facts.repository_id == value,
            Self::HeadOid => row.head.as_ref().is_some_and(|head| head.oid.to_lowercase() == value),
            Self::Text => facts.search_text.contains(value),
            Self::StackedOn if is_viewer => row.viewer.stacked_on,
            Self::StackedOn => facts.stacked_on.iter().any(|author| author == value),
            Self::Sort | Self::Unknown => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Validity {
    Valid,
    Unknown,
    InvalidValue { suggestion: Option<String> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryTerm {
    pub text: String,
    pub key: TermKey,
    pub name: String,
    pub values: Vec<String>,
    pub value_spans: Vec<Range<usize>>,
    pub negated: bool,
    pub span: Range<usize>,
    pub validity: Validity,
}

fn is_key_name(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphabetic() || c == NEGATION_PREFIX)
}

fn piece_ranges(raw: &str) -> Vec<Range<usize>> {
    let mut ranges = Vec::new();
    let mut start = 0;
    let mut quoted = false;
    for (index, ch) in raw.char_indices() {
        if ch == QUOTE {
            quoted = !quoted;
        } else if ch == VALUE_SEPARATOR && !quoted {
            ranges.push(start..index);
            start = index + VALUE_SEPARATOR.len_utf8();
        }
    }
    ranges.push(start..raw.len());
    ranges
}

fn value_pieces(raw: &str) -> Vec<(String, Range<usize>)> {
    piece_ranges(raw)
        .into_iter()
        .filter_map(|range| {
            let value = raw.get(range.clone())?.trim_matches(QUOTE).trim();
            (!value.is_empty()).then(|| (value.to_lowercase(), range))
        })
        .collect()
}

fn edit_distance(left: &str, right: &str) -> Option<usize> {
    let right: Vec<char> = right.chars().collect();
    let mut row: Vec<usize> = (0..=right.len()).collect();
    for (index, left_char) in left.chars().enumerate() {
        let mut diagonal = index;
        let mut before = index + 1;
        for (cell, right_char) in row.iter_mut().skip(1).zip(&right) {
            let above = *cell;
            before =
                (diagonal + usize::from(left_char != *right_char)).min(above + 1).min(before + 1);
            diagonal = above;
            *cell = before;
        }
    }
    row.last().copied()
}

fn nearest(word: &str, candidates: &[&str]) -> Option<String> {
    candidates
        .iter()
        .filter_map(|candidate| {
            edit_distance(word, candidate)
                .filter(|distance| *distance <= SUGGESTION_MAX_DISTANCE)
                .map(|distance| (distance, *candidate))
        })
        .min_by_key(|(distance, _)| *distance)
        .map(|(_, candidate)| candidate.to_owned())
}

fn validity_of(key: TermKey, values: &[String]) -> Validity {
    if key == TermKey::Unknown {
        return Validity::Unknown;
    }
    let Some(allowed) = key.allowed() else {
        return Validity::Valid;
    };
    match values.iter().find(|value| !allowed.contains(&value.as_str())) {
        Some(invalid) => Validity::InvalidValue { suggestion: nearest(invalid, &allowed) },
        None => Validity::Valid,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HintProblem {
    UnknownQualifier(String),
    InvalidValue(String),
}

pub fn open_only_query() -> String {
    format!("{KEY_IS}{KEY_SEPARATOR}{IS_OPEN}")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenFix {
    pub span: Range<usize>,
    pub original: String,
    pub replacement: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryHint {
    pub problem: HintProblem,
    pub fix: Option<TokenFix>,
}

fn fix_at(input: &str, span: Range<usize>, replacement: String) -> Option<TokenFix> {
    let original = input.get(span.clone())?;
    (replacement != original).then(|| TokenFix { span, original: original.to_owned(), replacement })
}

impl QueryTerm {
    fn hint(&self, input: &str) -> Option<QueryHint> {
        match &self.validity {
            Validity::Valid => None,
            Validity::Unknown => {
                let start =
                    self.span.start + usize::from(self.negated) * NEGATION_PREFIX.len_utf8();
                let keys: Vec<&str> = QUALIFIERS.iter().map(|(key, _)| *key).collect();
                let fix = nearest(&self.name, &keys)
                    .and_then(|key| fix_at(input, start..start + self.name.len(), key));
                Some(QueryHint { problem: HintProblem::UnknownQualifier(self.name.clone()), fix })
            }
            Validity::InvalidValue { suggestion } => {
                let allowed = self.key.allowed()?;
                let position =
                    self.values.iter().position(|value| !allowed.contains(&value.as_str()))?;
                let fix = suggestion.as_ref().filter(|_| !self.was_cut()).and_then(|suggestion| {
                    fix_at(input, self.value_spans.get(position)?.clone(), suggestion.clone())
                });
                Some(QueryHint {
                    problem: HintProblem::InvalidValue(self.values.get(position)?.clone()),
                    fix,
                })
            }
        }
    }

    fn parse(span: Range<usize>, text: &str, token: &str) -> Self {
        let (negated, unsigned) = match token.strip_prefix(NEGATION_PREFIX) {
            Some(rest) => (true, rest),
            None => (false, token),
        };
        match unsigned.split_once(KEY_SEPARATOR) {
            Some((name, raw)) if is_key_name(name) => {
                let key = TermKey::from_name(&name.to_lowercase());
                let raw_start = span.start + token.len() - raw.len();
                let (values, value_spans): (Vec<String>, Vec<Range<usize>>) = value_pieces(raw)
                    .into_iter()
                    .map(|(value, range)| (value, raw_start + range.start..raw_start + range.end))
                    .unzip();
                let validity = validity_of(key, &values);
                Self {
                    text: text.to_owned(),
                    key,
                    name: name.to_lowercase(),
                    values,
                    value_spans,
                    negated,
                    span,
                    validity,
                }
            }
            _ => {
                let free = token.trim_matches(QUOTE).trim_start_matches(REFERENCE_PREFIX);
                let values = Some(fold_case(free)).filter(|free| !free.is_empty());
                Self {
                    text: text.to_owned(),
                    key: TermKey::Text,
                    name: String::new(),
                    values: values.into_iter().collect(),
                    value_spans: Vec::new(),
                    negated: false,
                    span,
                    validity: Validity::Valid,
                }
            }
        }
    }

    fn was_cut(&self) -> bool {
        self.text.chars().count() > MAX_TOKEN_CHARS
    }

    fn is_state_filter(&self) -> bool {
        self.key == TermKey::Is
            && !self.values.is_empty()
            && self.values.iter().all(|value| STATE_VALUES.contains(&value.as_str()))
    }

    fn constrains(&self) -> bool {
        self.validity == Validity::Valid && !self.values.is_empty() && self.key != TermKey::Sort
    }

    fn matches(&self, row: &PullRequestRowView) -> bool {
        self.values.iter().any(|value| self.key.matches(value, row))
    }

    fn sort(&self) -> Option<PrListSort> {
        (self.key == TermKey::Sort && self.validity == Validity::Valid && !self.negated)
            .then(|| self.values.first().and_then(|value| PrListSort::parse(value)))
            .flatten()
    }
}

fn token_spans(input: &str) -> Vec<Range<usize>> {
    let mut spans = Vec::new();
    let mut start: Option<usize> = None;
    let mut quoted = false;
    for (index, ch) in input.char_indices() {
        match (start, ch.is_whitespace() && !quoted) {
            (None, true) | (Some(_), false) => {}
            (None, false) => start = Some(index),
            (Some(begin), true) => {
                spans.push(begin..index);
                start = None;
                if spans.len() == MAX_QUERY_TERMS {
                    return spans;
                }
            }
        }
        if ch == QUOTE {
            quoted = !quoted;
        }
    }
    if let Some(begin) = start {
        spans.push(begin..input.len());
    }
    spans
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PrListQuery {
    pub terms: Vec<QueryTerm>,
    pub sort: PrListSort,
    required: Vec<Vec<QueryTerm>>,
    excluded: Vec<QueryTerm>,
}

impl PrListQuery {
    pub fn parse(input: &str) -> Self {
        let terms: Vec<QueryTerm> = token_spans(input)
            .into_iter()
            .map(|span| {
                let text = &input[span.clone()];
                let token: String = text.chars().take(MAX_TOKEN_CHARS).collect();
                QueryTerm::parse(span, text, &token)
            })
            .collect();
        let mut sort = PrListSort::default();
        for applied in terms.iter().filter_map(QueryTerm::sort) {
            sort = applied;
        }
        let mut required: Vec<Vec<QueryTerm>> = Vec::new();
        let mut excluded = Vec::new();
        for term in terms.iter().filter(|term| term.constrains()) {
            let shared = term.key != TermKey::Text;
            if term.negated {
                excluded.push(term.clone());
            } else if let Some(group) = required
                .iter_mut()
                .find(|group| shared && group.first().is_some_and(|first| first.key == term.key))
            {
                group.push(term.clone());
            } else {
                required.push(vec![term.clone()]);
            }
        }
        Self { terms, sort, required, excluded }
    }

    pub fn hint(&self, input: &str) -> Option<QueryHint> {
        let term = self.terms.iter().find(|term| term.validity != Validity::Valid)?;
        term.hint(input)
    }

    pub fn narrows_beyond_state(&self) -> bool {
        self.terms.iter().any(|term| term.constrains() && !term.negated && !term.is_state_filter())
    }

    pub fn title_marks(&self, title: &str) -> Vec<Range<usize>> {
        let mut marks: Vec<Range<usize>> = self
            .terms
            .iter()
            .filter(|term| term.key == TermKey::Text && !term.negated)
            .flat_map(|term| term.values.iter())
            .filter(|needle| needle.chars().count() >= MIN_HIGHLIGHT_CHARS)
            .flat_map(|needle| needle_marks(title, needle))
            .collect();
        marks.sort_by_key(|mark| (mark.start, mark.end));
        let mut merged: Vec<Range<usize>> = Vec::with_capacity(marks.len());
        for mark in marks {
            match merged.last_mut() {
                Some(last) if mark.start <= last.end => last.end = last.end.max(mark.end),
                _ => merged.push(mark),
            }
        }
        merged
    }

    pub fn admits(&self, row: &PullRequestRowView) -> bool {
        self.required.iter().all(|group| group.iter().any(|term| term.matches(row)))
            && self.excluded.iter().all(|term| !term.matches(row))
    }

    pub fn without_state(&self) -> Self {
        self.without(|term| term.is_state_filter())
    }

    fn without(&self, dropped: impl Fn(&QueryTerm) -> bool) -> Self {
        let kept: Vec<&str> = self
            .terms
            .iter()
            .filter(|term| !dropped(term))
            .map(|term| term.text.as_str())
            .collect();
        Self::parse(&kept.join(TEXT_SEPARATOR))
    }

    pub fn sort(&self, rows: &mut [&PullRequestRowView]) {
        self.sort.sort_rows(rows);
    }
}

const MIN_HIGHLIGHT_CHARS: usize = 2;

fn fold_case(text: &str) -> String {
    text.chars().flat_map(char::to_lowercase).collect()
}

fn match_end(text: &str, start: usize, needle: &str) -> Option<usize> {
    let mut wanted = needle.chars();
    for (offset, ch) in text.get(start..)?.char_indices() {
        for lowered in ch.to_lowercase() {
            if wanted.next() != Some(lowered) {
                return None;
            }
        }
        if wanted.as_str().is_empty() {
            return Some(start + offset + ch.len_utf8());
        }
    }
    None
}

fn needle_marks<'a>(text: &'a str, needle: &'a str) -> impl Iterator<Item = Range<usize>> + 'a {
    text.char_indices()
        .filter_map(move |(start, _)| match_end(text, start, needle).map(|end| start..end))
}

fn row_size(row: &PullRequestRowView) -> Option<i64> {
    row.detail.change.map(|change| change.additions.saturating_add(change.deletions))
}

const QUALIFIERS: [(&str, &str); 13] = [
    (KEY_IS, copy::PR_QUERY_DESC_IS),
    (KEY_AUTHOR, copy::PR_QUERY_DESC_AUTHOR),
    (KEY_ASSIGNEE, copy::PR_QUERY_DESC_ASSIGNEE),
    (KEY_REVIEW_REQUESTED, copy::PR_QUERY_DESC_REVIEW_REQUESTED),
    (KEY_TEAM_REVIEW_REQUESTED, copy::PR_QUERY_DESC_TEAM_REVIEW_REQUESTED),
    (KEY_REVIEWED_BY, copy::PR_QUERY_DESC_REVIEWED_BY),
    (KEY_LABEL, copy::PR_QUERY_DESC_LABEL),
    (KEY_CI, copy::PR_QUERY_DESC_CI),
    (KEY_REVIEW, copy::PR_QUERY_DESC_REVIEW),
    (KEY_BASE, copy::PR_QUERY_DESC_BASE),
    (KEY_HEAD, copy::PR_QUERY_DESC_HEAD),
    (KEY_STACK, copy::PR_QUERY_DESC_STACK),
    (KEY_SORT, copy::PR_QUERY_DESC_SORT),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Adornment {
    Person { initials: String, avatar: Option<AvatarSource> },
    Ci(BadgeTone),
    Square(ReviewBucket),
    Swatch(u32),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suggestion {
    pub label: String,
    pub description: Option<&'static str>,
    pub count: Option<usize>,
    pub adornment: Option<Adornment>,
    pub applied: String,
    pub caret: usize,
    pub completes_term: bool,
}

struct Splice<'a> {
    input: &'a str,
    replace: Range<usize>,
}

impl Splice<'_> {
    fn suggestion(&self, label: String, completes_term: bool) -> Option<Suggestion> {
        let head = self.input.get(..self.replace.start)?;
        let tail = self.input.get(self.replace.end..)?;
        let spacer = if completes_term && !tail.starts_with(char::is_whitespace) {
            TEXT_SEPARATOR
        } else {
            ""
        };
        Some(Suggestion {
            applied: format!("{head}{label}{spacer}{tail}"),
            caret: self.replace.start + label.len() + spacer.len(),
            label,
            description: None,
            count: None,
            adornment: None,
            completes_term,
        })
    }
}

fn is_clean(character: char) -> bool {
    !character.is_control() && !is_bidi_control(character) && character != QUOTE
}

fn is_plain_value(value: &str) -> bool {
    !value.is_empty()
        && value.chars().all(|character| {
            is_clean(character) && !character.is_whitespace() && character != VALUE_SEPARATOR
        })
}

fn distinct(values: impl Iterator<Item = String>) -> Vec<String> {
    values.collect::<BTreeSet<_>>().into_iter().collect()
}

fn vocabulary_names<V: Vocabulary>() -> Vec<String> {
    V::names().into_iter().map(str::to_owned).collect()
}

fn reviewer_logins(
    rows: &[&PullRequestRowView],
    team: bool,
    state: impl Fn(Option<PullRequestReviewerDisplayState>) -> bool,
) -> Vec<String> {
    distinct(
        rows.iter()
            .flat_map(|row| row.facts.reviewers.iter())
            .filter(|reviewer| reviewer.team == team && state(reviewer.state))
            .map(|reviewer| reviewer.login.clone()),
    )
}

fn value_candidates(key: TermKey, rows: &[&PullRequestRowView]) -> Vec<String> {
    let facts = || rows.iter().map(|row| &row.facts);
    let viewer = || std::iter::once(VIEWER_ALIAS.to_owned());
    match key {
        TermKey::Is => vocabulary_names::<IsValue>(),
        TermKey::Ci => vocabulary_names::<CiBucket>(),
        TermKey::Review => vocabulary_names::<ReviewBucket>(),
        TermKey::Sort => vocabulary_names::<PrListSort>(),
        TermKey::Author => {
            viewer().chain(distinct(facts().filter_map(|fact| fact.author.clone()))).collect()
        }
        TermKey::Assignee => viewer()
            .chain(distinct(facts().flat_map(|fact| fact.assignees.iter().cloned())))
            .collect(),
        TermKey::ReviewRequested => {
            viewer().chain(reviewer_logins(rows, false, is_requested)).collect()
        }
        TermKey::ReviewedBy => viewer().chain(reviewer_logins(rows, false, has_reviewed)).collect(),
        TermKey::TeamReviewRequested => {
            viewer().chain(reviewer_logins(rows, true, is_requested)).collect()
        }
        TermKey::Label => distinct(facts().flat_map(|fact| fact.labels.iter().cloned())),
        TermKey::Base => distinct(facts().filter_map(|fact| fact.base.clone())),
        TermKey::Head => distinct(facts().filter_map(|fact| fact.head.clone())),
        TermKey::Stack => distinct(facts().filter_map(|fact| fact.stack.clone())),
        TermKey::Repo
        | TermKey::RepoId
        | TermKey::HeadOid
        | TermKey::StackedOn
        | TermKey::Text
        | TermKey::Unknown => Vec::new(),
    }
}

fn occurrences(key: TermKey, value: &str, rows: &[&PullRequestRowView]) -> Option<usize> {
    (key != TermKey::Sort).then(|| rows.iter().filter(|row| key.matches(value, row)).count())
}

fn person_adornment(value: &str, avatar: Option<AvatarSource>) -> Adornment {
    Adornment::Person { initials: initials(value.trim_start_matches(HANDLE_PREFIX)), avatar }
}

fn adornment_of(key: TermKey, value: &str, rows: &[&PullRequestRowView]) -> Option<Adornment> {
    match key {
        TermKey::Author | TermKey::ReviewRequested | TermKey::ReviewedBy => {
            Some(person_adornment(value, None))
        }
        TermKey::Assignee => Some(person_adornment(
            value,
            rows.iter()
                .flat_map(|row| row.detail.assignees.iter().flatten())
                .find(|assignee| assignee.login.to_lowercase() == value)
                .and_then(|assignee| assignee.avatar.clone()),
        )),
        TermKey::Ci => Some(Adornment::Ci(ci_tone(value))),
        TermKey::Review => ReviewBucket::parse(value).map(Adornment::Square),
        TermKey::Label => rows
            .iter()
            .filter_map(|row| row.detail.labels.as_ref())
            .flatten()
            .find(|label| label.name.to_lowercase() == value)
            .and_then(|label| label.color)
            .map(Adornment::Swatch),
        _ => None,
    }
}

pub const MAX_FACET_OPTIONS: usize = 50;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FacetKey {
    pub key: TermKey,
    pub name: &'static str,
}

const AUTHOR_FACET: FacetKey = FacetKey { key: TermKey::Author, name: KEY_AUTHOR };
const ASSIGNEE_FACET: FacetKey = FacetKey { key: TermKey::Assignee, name: KEY_ASSIGNEE };
const LABEL_FACET: FacetKey = FacetKey { key: TermKey::Label, name: KEY_LABEL };
const REVIEW_FACET: FacetKey = FacetKey { key: TermKey::Review, name: KEY_REVIEW };
const REVIEWED_BY_FACET: FacetKey = FacetKey { key: TermKey::ReviewedBy, name: KEY_REVIEWED_BY };
const REVIEW_REQUESTED_FACET: FacetKey =
    FacetKey { key: TermKey::ReviewRequested, name: KEY_REVIEW_REQUESTED };
const CI_FACET: FacetKey = FacetKey { key: TermKey::Ci, name: KEY_CI };
const SORT_FACET: FacetKey = FacetKey { key: TermKey::Sort, name: KEY_SORT };

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrFacet {
    Author,
    Label,
    Reviews,
    Assignee,
    Ci,
    Sort,
    Scope,
    Overflow,
}

impl PrFacet {
    pub const ALL: [Self; 6] =
        [Self::Author, Self::Label, Self::Reviews, Self::Assignee, Self::Ci, Self::Sort];

    fn keys(self) -> &'static [FacetKey] {
        match self {
            Self::Author => &[AUTHOR_FACET],
            Self::Label => &[LABEL_FACET],
            Self::Reviews => &[REVIEW_FACET, REVIEWED_BY_FACET, REVIEW_REQUESTED_FACET],
            Self::Assignee => &[ASSIGNEE_FACET],
            Self::Ci => &[CI_FACET],
            Self::Sort => &[SORT_FACET],
            Self::Scope | Self::Overflow => &[],
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Author => copy::PR_FACET_AUTHOR,
            Self::Label => copy::PR_FACET_LABEL,
            Self::Reviews => copy::PR_FACET_REVIEWS,
            Self::Assignee => copy::PR_FACET_ASSIGNEE,
            Self::Ci => copy::PR_FACET_CI,
            Self::Sort => copy::PR_FACET_SORT,
            Self::Scope => copy::PR_HEADER_SCOPE_TITLE,
            Self::Overflow => copy::PR_HEADER_MORE,
        }
    }

    pub fn filterable(self) -> bool {
        matches!(self, Self::Author | Self::Assignee | Self::Label)
    }

    pub fn filter_tab(self) -> bool {
        !matches!(self, Self::Sort | Self::Scope | Self::Overflow)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FacetOption {
    pub key: FacetKey,
    pub value: String,
    pub label: String,
    pub selected: bool,
    pub count: Option<usize>,
    pub adornment: Option<Adornment>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryEdit {
    pub query: String,
    pub caret: usize,
}

pub fn splice_token(input: &str, span: Range<usize>, fix: &str) -> Option<QueryEdit> {
    input.get(span.clone())?;
    let head = input.get(..span.start)?;
    let tail = input.get(span.end..)?;
    if fix.is_empty() {
        let (head, tail) = (head.trim_end(), tail.trim_start());
        let separator = usize::from(!head.is_empty() && !tail.is_empty());
        let query = format!("{head}{}{tail}", TEXT_SEPARATOR.repeat(separator));
        Some(QueryEdit { query, caret: head.len() + separator })
    } else {
        Some(QueryEdit { query: format!("{head}{fix}{tail}"), caret: span.start + fix.len() })
    }
}

fn quoted(value: &str) -> String {
    if is_plain_value(value) { value.to_owned() } else { format!("{QUOTE}{value}{QUOTE}") }
}

fn appendable(name: &str, value: &str) -> bool {
    !value.is_empty()
        && value.chars().all(is_clean)
        && format!("{name}{KEY_SEPARATOR}{}", quoted(value)).chars().count() <= MAX_TOKEN_CHARS
}

fn append_token(input: &str, name: &str, value: &str) -> Result<String, FacetRefusal> {
    let head = input.trim_end();
    let separator = if head.is_empty() { "" } else { TEXT_SEPARATOR };
    let token = format!("{name}{KEY_SEPARATOR}{}", quoted(value));
    let appended = format!("{head}{separator}{token}");
    let tail = appended.len() - token.len()..appended.len();
    let spans = token_spans(&appended);
    if spans.last() == Some(&tail) {
        Ok(appended)
    } else if spans.len() >= MAX_QUERY_TERMS {
        Err(FacetRefusal::TermLimit)
    } else {
        Err(FacetRefusal::OpenQuote)
    }
}

fn value_label(key: TermKey, value: &str) -> String {
    match (key, value) {
        (TermKey::ReviewedBy, VIEWER_ALIAS) => copy::PR_FACET_REVIEWED_BY_YOU.to_owned(),
        (TermKey::ReviewRequested, VIEWER_ALIAS) => copy::PR_FACET_AWAITING_YOUR_REVIEW.to_owned(),
        (TermKey::Assignee, VIEWER_ALIAS) => copy::PR_FACET_ASSIGNED_TO_YOU.to_owned(),
        _ => escape_control(&value.chars().take(MAX_TOKEN_CHARS).collect::<String>()),
    }
}

fn labelled<V: Vocabulary>(label: fn(V) -> &'static str) -> Vec<(String, String)> {
    V::ALL.iter().map(|value| (label(*value).to_owned(), value.value().to_owned())).collect()
}

fn labelled_candidates(option: FacetKey, rows: &[&PullRequestRowView]) -> Vec<(String, String)> {
    match option.key {
        TermKey::Ci => labelled(CiBucket::label),
        TermKey::Review => labelled(ReviewBucket::label),
        TermKey::Sort => labelled(PrListSort::label),
        key => value_candidates(key, rows)
            .into_iter()
            .map(|value| (value_label(key, &value), value))
            .collect(),
    }
}

fn without_value(input: &str, term: &QueryTerm, value: &str) -> Option<String> {
    if input.get(term.span.clone())? != term.text || term.text.chars().count() > MAX_TOKEN_CHARS {
        return None;
    }
    let first = term.value_spans.first()?;
    let prefix = input.get(term.span.start..first.start)?;
    let remaining = term
        .values
        .iter()
        .zip(&term.value_spans)
        .filter(|(held, _)| held.as_str() != value)
        .map(|(_, span)| input.get(span.clone()))
        .collect::<Option<Vec<&str>>>()?;
    let fix = if remaining.is_empty() {
        String::new()
    } else {
        format!("{prefix}{}", remaining.join(&VALUE_SEPARATOR.to_string()))
    };
    Some(splice_token(input, term.span.clone(), &fix)?.query)
}

impl PrListQuery {
    fn holders<'a>(
        &'a self,
        option: FacetKey,
        value: &'a str,
        negated: bool,
    ) -> impl Iterator<Item = &'a QueryTerm> + 'a {
        self.terms.iter().filter(move |term| {
            term.key == option.key
                && term.negated == negated
                && term.validity == Validity::Valid
                && term.values.iter().any(|held| held == value)
        })
    }

    fn selects(&self, option: FacetKey, value: &str) -> bool {
        if option.key == TermKey::Sort {
            return self.sort.value() == value;
        }
        self.holders(option, value, false).next().is_some()
    }

    pub fn active_count(&self, facet: PrFacet) -> usize {
        self.terms
            .iter()
            .filter(|term| {
                facet.keys().iter().any(|option| option.key == term.key)
                    && !term.negated
                    && term.validity == Validity::Valid
            })
            .flat_map(|term| term.values.iter().map(|value| (term.name.as_str(), value.as_str())))
            .collect::<BTreeSet<_>>()
            .len()
    }

    fn counted_rows<'a>(
        &self,
        key: TermKey,
        rows: &[&'a PullRequestRowView],
    ) -> Vec<&'a PullRequestRowView> {
        if key == TermKey::Sort {
            return Vec::new();
        }
        let base = self.without(|term| term.key == key);
        rows.iter().copied().filter(|row| base.admits(row)).collect()
    }

    fn facet_option(
        &self,
        key: FacetKey,
        (label, value): (String, String),
        rows: &[&PullRequestRowView],
        counted: &[&PullRequestRowView],
    ) -> FacetOption {
        FacetOption {
            key,
            selected: self.selects(key, &value),
            label,
            count: occurrences(key.key, &value, counted),
            adornment: adornment_of(key.key, &value, rows),
            value,
        }
    }

    pub fn facet_options(
        &self,
        facet: PrFacet,
        filter: &str,
        rows: &[&PullRequestRowView],
    ) -> Vec<FacetOption> {
        let needle = filter.to_lowercase();
        let keyed: Vec<(FacetKey, Vec<&PullRequestRowView>)> =
            facet.keys().iter().map(|key| (*key, self.counted_rows(key.key, rows))).collect();
        let mut options = Vec::new();
        for (index, (key, counted)) in keyed.iter().enumerate() {
            let key = *key;
            for (label, value) in labelled_candidates(key, rows) {
                let alias_only = index > 0 && value != VIEWER_ALIAS;
                if alias_only || !appendable(key.name, &value) || !value.contains(&needle) {
                    continue;
                }
                options.push(self.facet_option(key, (label, value), rows, counted));
            }
        }
        if facet.filterable() {
            options.sort_by_key(|option| Reverse(option.count));
        }
        options.truncate(MAX_FACET_OPTIONS);
        let held =
            self.terms.iter().filter(|term| !term.negated && term.validity == Validity::Valid);
        for term in held {
            let Some((key, counted)) = keyed.iter().find(|(key, _)| key.key == term.key) else {
                continue;
            };
            let key = *key;
            for value in term.values.iter().filter(|value| value.contains(&needle)) {
                let listed =
                    options.iter().any(|option| option.key == key && option.value == *value);
                if key.key != TermKey::Sort && !listed {
                    let label = value_label(key.key, value);
                    options.push(self.facet_option(key, (label, value.clone()), rows, counted));
                }
            }
        }
        options
    }

    pub fn toggled(
        &self,
        input: &str,
        option: FacetKey,
        value: &str,
    ) -> Result<String, FacetRefusal> {
        let mut applied = input.to_owned();
        if option.key == TermKey::Sort {
            let sorts = self.terms.iter().filter(|term| term.key == option.key && !term.negated);
            for term in sorts.rev() {
                applied = splice_token(&applied, term.span.clone(), "")
                    .ok_or(FacetRefusal::NotEditable)?
                    .query;
            }
            return if value == PrListSort::default().value() {
                Ok(applied)
            } else {
                append_token(&applied, option.name, value)
            };
        }
        let mut holders: Vec<&QueryTerm> = self.holders(option, value, false).collect();
        let selecting = holders.is_empty();
        if selecting {
            if !appendable(option.name, value) {
                return Err(FacetRefusal::NotEditable);
            }
            holders = self.holders(option, value, true).collect();
        }
        for term in holders.into_iter().rev() {
            applied = without_value(&applied, term, value).ok_or(FacetRefusal::NotEditable)?;
        }
        if selecting { append_token(&applied, option.name, value) } else { Ok(applied) }
    }
}

pub fn suggestions(
    input: &str,
    cursor: usize,
    rows: &[&PullRequestRowView],
) -> Option<Vec<Suggestion>> {
    if !input.is_char_boundary(cursor) {
        return None;
    }
    let span =
        match token_spans(input).into_iter().find(|span| (span.start..=span.end).contains(&cursor))
        {
            Some(span) => span,
            None => cursor..cursor,
        };
    let token = input.get(span.clone())?;
    let (negation, body) = match token.strip_prefix(NEGATION_PREFIX) {
        Some(body) => (NEGATION_PREFIX.len_utf8(), body),
        None => (0, token),
    };
    let items = match body.split_once(KEY_SEPARATOR) {
        None => qualifiers(input, &body.to_lowercase(), span.start + negation..span.end)?,
        Some((name, rest)) => values(input, &name.to_lowercase(), rest, span.end, rows)?,
    };
    Some(items)
}

fn qualifiers(input: &str, prefix: &str, replace: Range<usize>) -> Option<Vec<Suggestion>> {
    let splice = Splice { input, replace };
    QUALIFIERS
        .iter()
        .filter(|(name, _)| name.starts_with(prefix))
        .map(|(name, description)| {
            splice
                .suggestion(format!("{name}{KEY_SEPARATOR}"), false)
                .map(|suggestion| Suggestion { description: Some(description), ..suggestion })
        })
        .collect()
}

fn values(
    input: &str,
    name: &str,
    rest: &str,
    end: usize,
    rows: &[&PullRequestRowView],
) -> Option<Vec<Suggestion>> {
    let key = TermKey::from_name(name);
    let typed = rest.get(piece_ranges(rest).last()?.start..)?;
    if typed.starts_with(QUOTE) {
        return Some(Vec::new());
    }
    let splice = Splice { input, replace: end - typed.len()..end };
    let prefix = typed.to_lowercase();
    let mut items = value_candidates(key, rows)
        .into_iter()
        .filter(|value| value.starts_with(&prefix) && is_plain_value(value))
        .map(|value| {
            let adornment = adornment_of(key, &value, rows);
            let count = occurrences(key, &value, rows);
            splice.suggestion(value, true).map(|suggestion| Suggestion {
                count,
                adornment,
                ..suggestion
            })
        })
        .collect::<Option<Vec<_>>>()?;
    items.sort_by_key(|item| Reverse(item.count));
    items.truncate(MAX_VALUE_SUGGESTIONS);
    Some(items)
}
