use std::cmp::Reverse;
use std::ops::Range;

use shared_types::pr_query::PrQueryState;
use shared_types::pull_request_ipc::{
    NormalizedPullRequest, PrReviewDecision, PullRequestReviewerDisplay,
    PullRequestReviewerDisplayKind, PullRequestReviewerDisplayState,
};

use super::pull_requests::{LabelView, PullRequestRowDetail, ViewerSignals};
use super::stack::{CiState, ci_state};

pub const MAX_QUERY_TERMS: usize = 32;
pub const MAX_TOKEN_CHARS: usize = 128;
pub const SUGGESTION_MAX_DISTANCE: usize = 3;

const VIEWER_ALIAS: &str = "@me";
const NEGATION_PREFIX: char = '-';
const KEY_SEPARATOR: char = ':';
const VALUE_SEPARATOR: char = ',';
const QUOTE: char = '"';
const REFERENCE_PREFIX: char = '#';
const TEXT_SEPARATOR: &str = " ";

const KEY_IS: &str = "is";
const KEY_AUTHOR: &str = "author";
const KEY_REVIEW_REQUESTED: &str = "review-requested";
const KEY_TEAM_REVIEW_REQUESTED: &str = "team-review-requested";
const KEY_REVIEWED_BY: &str = "reviewed-by";
const KEY_LABEL: &str = "label";
const KEY_CI: &str = "ci";
const KEY_REVIEW: &str = "review";
const KEY_BASE: &str = "base";
const KEY_HEAD: &str = "head";
const KEY_STACK: &str = "stack";
const KEY_SORT: &str = "sort";

const IS_OPEN: &str = "open";
const IS_CLOSED: &str = "closed";
const IS_MERGED: &str = "merged";
const IS_DRAFT: &str = "draft";
const IS_VALUES: [&str; 4] = [IS_OPEN, IS_CLOSED, IS_MERGED, IS_DRAFT];

const CI_SUCCESS: &str = "success";
const CI_FAILURE: &str = "failure";
const CI_PENDING: &str = "pending";
const CI_VALUES: [&str; 3] = [CI_SUCCESS, CI_FAILURE, CI_PENDING];

const REVIEW_APPROVED: &str = "approved";
const REVIEW_CHANGES: &str = "changes";
const REVIEW_REQUIRED: &str = "required";
const REVIEW_NONE: &str = "none";
const REVIEW_VALUES: [&str; 4] = [REVIEW_APPROVED, REVIEW_CHANGES, REVIEW_REQUIRED, REVIEW_NONE];

const SORT_NEWEST: &str = "newest";
const SORT_OLDEST: &str = "oldest";
const SORT_UPDATED: &str = "updated";
const SORT_COMMENTS: &str = "comments";
const SORT_SIZE: &str = "size";
const SORT_VALUES: [&str; 5] = [SORT_NEWEST, SORT_OLDEST, SORT_UPDATED, SORT_COMMENTS, SORT_SIZE];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CiBucket {
    Success,
    Failure,
    Pending,
}

impl CiBucket {
    pub fn value(self) -> &'static str {
        match self {
            Self::Success => CI_SUCCESS,
            Self::Failure => CI_FAILURE,
            Self::Pending => CI_PENDING,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewBucket {
    Approved,
    Changes,
    Required,
    Unreviewed,
}

impl ReviewBucket {
    pub fn value(self) -> &'static str {
        match self {
            Self::Approved => REVIEW_APPROVED,
            Self::Changes => REVIEW_CHANGES,
            Self::Required => REVIEW_REQUIRED,
            Self::Unreviewed => REVIEW_NONE,
        }
    }

    fn of(decision: Option<PrReviewDecision>) -> Self {
        match decision {
            Some(PrReviewDecision::Approved) => Self::Approved,
            Some(PrReviewDecision::ChangesRequested) => Self::Changes,
            Some(PrReviewDecision::ReviewRequired) => Self::Required,
            None => Self::Unreviewed,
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
    fn from_value(value: &str) -> Option<Self> {
        match value {
            SORT_NEWEST => Some(Self::Newest),
            SORT_OLDEST => Some(Self::Oldest),
            SORT_UPDATED => Some(Self::Updated),
            SORT_COMMENTS => Some(Self::Comments),
            SORT_SIZE => Some(Self::Size),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowFacts {
    pub number: i32,
    pub author: Option<String>,
    pub state: PrQueryState,
    pub draft: bool,
    pub ci: Option<CiBucket>,
    pub review: ReviewBucket,
    pub base: Option<String>,
    pub head: Option<String>,
    pub stack_position: Option<i64>,
    pub comment_count: Option<i64>,
    pub additions: Option<i64>,
    pub deletions: Option<i64>,
    pub created_at: Option<i64>,
    pub updated_at: Option<i64>,
    pub labels: Vec<LabelView>,
    pub reviewers: Vec<PullRequestReviewerDisplay>,
    pub reviewed_by_viewer: bool,
    pub search_text: String,
}

fn is_requested(state: Option<PullRequestReviewerDisplayState>) -> bool {
    state == Some(PullRequestReviewerDisplayState::Requested)
}

fn has_reviewed(state: Option<PullRequestReviewerDisplayState>) -> bool {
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
    pub(super) fn of(
        pull_request: &NormalizedPullRequest,
        viewer: Option<&str>,
        detail: &PullRequestRowDetail,
    ) -> Self {
        let display = &pull_request.display;
        let labels: Vec<LabelView> = detail.labels.iter().flatten().cloned().collect();
        let search_text = [pull_request.number.to_string(), pull_request.title.clone()]
            .into_iter()
            .chain(pull_request.author.clone())
            .chain(labels.iter().map(|label| label.name.clone()))
            .collect::<Vec<_>>()
            .join(TEXT_SEPARATOR)
            .to_lowercase();
        let mut facts = Self {
            number: pull_request.number,
            author: pull_request.author.clone(),
            state: pull_request.state.clone(),
            draft: display.draft == Some(true),
            ci: display
                .ci_rollup
                .as_deref()
                .and_then(|rollup| CiBucket::of(ci_state(&rollup.to_lowercase()))),
            review: ReviewBucket::of(pull_request.review_decision),
            base: display.base_branch.clone(),
            head: display.head_branch.clone(),
            stack_position: display.stack_position,
            comment_count: display.comment_count,
            additions: display.additions,
            deletions: display.deletions,
            created_at: display.created_at,
            updated_at: pull_request.provider_updated_at,
            labels,
            reviewers: display.reviewers.iter().flatten().cloned().collect(),
            reviewed_by_viewer: false,
            search_text,
        };
        facts.reviewed_by_viewer =
            viewer.is_some_and(|login| facts.reviewer_matches(false, login, has_reviewed));
        facts
    }

    fn reviewer_matches(
        &self,
        team: bool,
        login: &str,
        state: fn(Option<PullRequestReviewerDisplayState>) -> bool,
    ) -> bool {
        self.reviewers.iter().any(|reviewer| {
            (reviewer.kind == Some(PullRequestReviewerDisplayKind::Team)) == team
                && reviewer.login.eq_ignore_ascii_case(login)
                && state(reviewer.state)
        })
    }

    fn size(&self) -> Option<i64> {
        self.additions.zip(self.deletions).map(|(added, removed)| added.saturating_add(removed))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TermKey {
    Is,
    Author,
    ReviewRequested,
    TeamReviewRequested,
    ReviewedBy,
    Label,
    Ci,
    Review,
    Base,
    Head,
    Stack,
    Sort,
    Text,
    Unknown,
}

impl TermKey {
    fn from_name(name: &str) -> Self {
        match name {
            KEY_IS => Self::Is,
            KEY_AUTHOR => Self::Author,
            KEY_REVIEW_REQUESTED => Self::ReviewRequested,
            KEY_TEAM_REVIEW_REQUESTED => Self::TeamReviewRequested,
            KEY_REVIEWED_BY => Self::ReviewedBy,
            KEY_LABEL => Self::Label,
            KEY_CI => Self::Ci,
            KEY_REVIEW => Self::Review,
            KEY_BASE => Self::Base,
            KEY_HEAD => Self::Head,
            KEY_STACK => Self::Stack,
            KEY_SORT => Self::Sort,
            _ => Self::Unknown,
        }
    }

    fn allowed(self) -> Option<&'static [&'static str]> {
        match self {
            Self::Is => Some(&IS_VALUES),
            Self::Ci => Some(&CI_VALUES),
            Self::Review => Some(&REVIEW_VALUES),
            Self::Sort => Some(&SORT_VALUES),
            _ => None,
        }
    }

    fn matches(self, value: &str, facts: &RowFacts, viewer: &ViewerSignals) -> bool {
        let is_viewer = value == VIEWER_ALIAS;
        let same = |field: &Option<String>| {
            field.as_deref().is_some_and(|field| field.eq_ignore_ascii_case(value))
        };
        match self {
            Self::Is => match value {
                IS_DRAFT => facts.draft,
                IS_OPEN => facts.state == PrQueryState::Open,
                IS_CLOSED => facts.state == PrQueryState::Closed,
                IS_MERGED => facts.state == PrQueryState::Merged,
                _ => false,
            },
            Self::Author if is_viewer => viewer.authored,
            Self::Author => same(&facts.author),
            Self::ReviewRequested if is_viewer => viewer.review_requested,
            Self::ReviewRequested => facts.reviewer_matches(false, value, is_requested),
            Self::TeamReviewRequested => facts.reviewer_matches(true, value, is_requested),
            Self::ReviewedBy if is_viewer => facts.reviewed_by_viewer,
            Self::ReviewedBy => facts.reviewer_matches(false, value, has_reviewed),
            Self::Label => facts.labels.iter().any(|label| label.name.eq_ignore_ascii_case(value)),
            Self::Ci => facts.ci.map(CiBucket::value) == Some(value),
            Self::Review => facts.review.value() == value,
            Self::Base => same(&facts.base),
            Self::Head => same(&facts.head),
            Self::Stack => {
                facts.stack_position.is_some_and(|position| value.parse::<i64>() == Ok(position))
            }
            Self::Text => facts.search_text.contains(value),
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
    pub key: TermKey,
    pub values: Vec<String>,
    pub negated: bool,
    pub span: Range<usize>,
    pub validity: Validity,
}

fn is_key_name(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphabetic() || c == NEGATION_PREFIX)
}

fn values_of(raw: &str) -> Vec<String> {
    let pieces: Vec<&str> =
        if raw.starts_with(QUOTE) { vec![raw] } else { raw.split(VALUE_SEPARATOR).collect() };
    pieces
        .into_iter()
        .map(|piece| piece.trim_matches(QUOTE).to_lowercase())
        .filter(|piece| !piece.is_empty())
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
        Some(invalid) => Validity::InvalidValue { suggestion: nearest(invalid, allowed) },
        None => Validity::Valid,
    }
}

impl QueryTerm {
    fn parse(span: Range<usize>, token: &str) -> Self {
        let (negated, unsigned) = match token.strip_prefix(NEGATION_PREFIX) {
            Some(rest) => (true, rest),
            None => (false, token),
        };
        match unsigned.split_once(KEY_SEPARATOR) {
            Some((name, raw)) if is_key_name(name) => {
                let key = TermKey::from_name(&name.to_lowercase());
                let values = values_of(raw);
                let validity = validity_of(key, &values);
                Self { key, values, negated, span, validity }
            }
            _ => {
                let text = token.trim_matches(QUOTE).trim_start_matches(REFERENCE_PREFIX);
                let values = Some(text.to_lowercase()).filter(|text| !text.is_empty());
                Self {
                    key: TermKey::Text,
                    values: values.into_iter().collect(),
                    negated: false,
                    span,
                    validity: Validity::Valid,
                }
            }
        }
    }

    fn constrains(&self) -> bool {
        self.validity == Validity::Valid && !self.values.is_empty() && self.key != TermKey::Sort
    }

    fn matches(&self, facts: &RowFacts, viewer: &ViewerSignals) -> bool {
        self.values.iter().any(|value| self.key.matches(value, facts, viewer))
    }

    fn sort(&self) -> Option<PrListSort> {
        (self.key == TermKey::Sort && self.validity == Validity::Valid && !self.negated)
            .then(|| self.values.first().and_then(|value| PrListSort::from_value(value)))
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
}

impl PrListQuery {
    pub fn parse(input: &str) -> Self {
        let terms: Vec<QueryTerm> = token_spans(input)
            .into_iter()
            .map(|span| {
                let token: String = input[span.clone()].chars().take(MAX_TOKEN_CHARS).collect();
                QueryTerm::parse(span, &token)
            })
            .collect();
        let mut sort = PrListSort::default();
        for applied in terms.iter().filter_map(QueryTerm::sort) {
            sort = applied;
        }
        Self { terms, sort }
    }

    pub fn has_free_text(&self) -> bool {
        self.terms.iter().any(|term| term.key == TermKey::Text && !term.values.is_empty())
    }

    pub fn admits(&self, facts: &RowFacts, viewer: &ViewerSignals) -> bool {
        let active = || self.terms.iter().filter(|term| term.constrains());
        active().filter(|term| !term.negated).all(|term| match term.key {
            TermKey::Text => term.matches(facts, viewer),
            key => active()
                .filter(|other| !other.negated && other.key == key)
                .any(|other| other.matches(facts, viewer)),
        }) && active().filter(|term| term.negated).all(|term| !term.matches(facts, viewer))
    }

    pub fn sort<T>(&self, items: &mut [T], facts: impl Fn(&T) -> &RowFacts) {
        match self.sort {
            PrListSort::Newest => items.sort_by_key(|item| Reverse(facts(item).number)),
            PrListSort::Oldest => items.sort_by_key(|item| facts(item).number),
            PrListSort::Updated => items.sort_by_key(|item| {
                let row = facts(item);
                Reverse((row.updated_at, row.number))
            }),
            PrListSort::Comments => items.sort_by_key(|item| {
                let row = facts(item);
                Reverse((row.comment_count, row.number))
            }),
            PrListSort::Size => items.sort_by_key(|item| {
                let row = facts(item);
                Reverse((row.size(), row.number))
            }),
        }
    }
}
