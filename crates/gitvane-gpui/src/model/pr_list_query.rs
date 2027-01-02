use std::borrow::Borrow;
use std::cmp::Reverse;
use std::collections::BTreeSet;
use std::ops::Range;

use shared_errors::{Error, Result};
use shared_types::check_outcome::CheckOutcome;
use shared_types::pr_query::PrQuery;
use shared_types::pull_request_ipc::{
    NormalizedPullRequest, PrReviewDecision, PullRequestMergeability,
    PullRequestReviewerDisplayKind, PullRequestReviewerDisplayState,
};
use shared_types::text_safety::is_bidi_control;

use super::detail::initials;
use super::invalid;
use super::pr_qualifiers::{
    Built, IS_OPEN, KEY_ASSIGNEE, KEY_AUTHOR, KEY_CI, KEY_IS, KEY_LABEL, KEY_REVIEW,
    KEY_REVIEW_REQUESTED, KEY_REVIEWED_BY, KEY_SORT, KEY_TEXT, Qualifier, REVIEW_APPROVED,
    REVIEW_CHANGES, REVIEW_NONE, REVIEW_REQUIRED, STATE_VALUES, is_approved, listed_qualifiers,
    qualifier, qualifier_for, qualifier_names,
};
use super::pr_query_expr::{Expr, GroupFault, lex};
use super::pull_requests::{PullRequestRowView, ci_tone};
use super::repository_pull_requests::LocalRowView;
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
pub(super) const REFERENCE_PREFIX: char = '#';
pub(super) const TEXT_SEPARATOR: &str = " ";

pub(super) const CI_SUCCESS: &str = "success";
pub(super) const CI_FAILURE: &str = "failure";
pub(super) const CI_PENDING: &str = "pending";

pub(super) const SORT_NEWEST: &str = "newest";
pub(super) const SORT_OLDEST: &str = "oldest";
pub(super) const SORT_UPDATED: &str = "updated";
pub(super) const SORT_COMMENTS: &str = "comments";
pub(super) const SORT_SIZE: &str = "size";

pub(super) trait Vocabulary: Sized + Copy + PartialEq + 'static {
    const ALL: &'static [Self];

    fn value(self) -> &'static str;

    fn parse(value: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|candidate| candidate.value() == value)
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
    pub fn label(self) -> ::texts::Text {
        match self {
            Self::Success => copy::PR_FACET_CI_SUCCESS,
            Self::Failure => copy::PR_FACET_CI_FAILURE,
            Self::Pending => copy::COMMON_PENDING,
        }
    }

    fn of(outcome: CheckOutcome) -> Option<Self> {
        match outcome {
            CheckOutcome::Passed => Some(Self::Success),
            CheckOutcome::Failed | CheckOutcome::Cancelled => Some(Self::Failure),
            CheckOutcome::Running | CheckOutcome::Pending => Some(Self::Pending),
            CheckOutcome::Neutral | CheckOutcome::Unknown => None,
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
    pub fn label(self) -> ::texts::Text {
        match self {
            Self::Approved => copy::COMMON_APPROVED_GENEHMIGT,
            Self::Changes => copy::COMMON_CHANGES_REQUESTED,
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

    pub fn sort_local(self, rows: &mut [&LocalRowView]) {
        match self {
            Self::Oldest => rows.sort_by_key(|row| row.committed_at),
            Self::Newest | Self::Updated | Self::Comments | Self::Size => {
                rows.sort_by_key(|row| Reverse(row.committed_at))
            }
        }
    }

    pub fn label(self) -> ::texts::Text {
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
    pub labels_known: bool,
    pub assignees: Vec<String>,
    pub assignees_known: bool,
    pub reviewers: Vec<ReviewerFact>,
    pub stack: Option<String>,
    pub conflicting: bool,
    pub repository_id: String,
    pub stacked_on: Vec<String>,
    pub review: ReviewBucket,
    pub comment_count: Option<i64>,
    pub created_at: Option<i64>,
    pub updated_at: Option<i64>,
    pub closed_at: Option<i64>,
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
                .and_then(|rollup| CiBucket::of(CheckOutcome::of(rollup))),
            labels: display
                .labels
                .iter()
                .flatten()
                .map(|label| label.name.to_lowercase())
                .collect(),
            labels_known: display.labels.is_some(),
            assignees: display
                .assignees
                .iter()
                .flatten()
                .map(|assignee| assignee.login.to_lowercase())
                .collect(),
            assignees_known: display.assignees.is_some(),
            reviewers,
            stack: display.stack_name.as_deref().map(str::to_lowercase),
            conflicting: display.mergeability == Some(PullRequestMergeability::Conflicting),
            repository_id: pull_request.provider_repository_id.to_lowercase(),
            stacked_on: Vec::new(),
            review: ReviewBucket::of(pull_request.review_decision, &reviewer_states),
            comment_count: display.comment_count,
            created_at: display.created_at,
            updated_at: pull_request.provider_updated_at,
            closed_at: display.closed_at,
            search_text,
        }
    }
}

pub(super) fn reviewer_matches(
    facts: &RowFacts,
    team: bool,
    login: &str,
    state: fn(Option<PullRequestReviewerDisplayState>) -> bool,
) -> bool {
    facts.reviewers.iter().any(|reviewer| {
        reviewer.team == team && reviewer.login.eq_ignore_ascii_case(login) && state(reviewer.state)
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TermKey {
    Is,
    Draft,
    No,
    Author,
    Assignee,
    ReviewRequested,
    TeamReviewRequested,
    ReviewedBy,
    ApprovedBy,
    Involves,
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
    Range,
    Unsupported,
    Text,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Validity {
    Valid,
    Unknown,
    Unsupported,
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
    built: Vec<Built>,
    ignored: bool,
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

fn value_pieces(raw: &str, fold: bool) -> Vec<(String, Range<usize>)> {
    piece_ranges(raw)
        .into_iter()
        .filter_map(|range| {
            let piece = raw.get(range.clone())?;
            let closed = piece.strip_prefix(QUOTE).is_some_and(|rest| rest.ends_with(QUOTE));
            let value = piece.trim_matches(QUOTE).trim();
            let value = if fold { value.to_lowercase() } else { value.to_owned() };
            (closed || !value.is_empty()).then_some((value, range))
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

fn validity_of(row: &Qualifier, values: &[String], built: &[Built]) -> Validity {
    if built.contains(&Built::Unsupported) {
        return Validity::Unsupported;
    }
    let Some(position) = built.iter().position(|item| *item == Built::Invalid) else {
        return Validity::Valid;
    };
    let suggestion = values.get(position).and_then(|invalid| nearest(invalid, row.values));
    Validity::InvalidValue { suggestion }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HintProblem {
    UnknownQualifier(String),
    InvalidValue(String),
    TermLimit,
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
            Validity::Valid | Validity::Unsupported => None,
            Validity::Unknown => {
                let start =
                    self.span.start + usize::from(self.negated) * NEGATION_PREFIX.len_utf8();
                let fix = nearest(&self.name, &qualifier_names())
                    .and_then(|key| fix_at(input, start..start + self.name.len(), key));
                Some(QueryHint { problem: HintProblem::UnknownQualifier(self.name.clone()), fix })
            }
            Validity::InvalidValue { suggestion } => {
                let position = self.built.iter().position(|item| *item == Built::Invalid)?;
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
        let named = unsigned.split_once(KEY_SEPARATOR).filter(|(name, _)| is_key_name(name));
        let Some((name, raw)) = named else {
            let free = unsigned.trim_matches(QUOTE).trim_start_matches(REFERENCE_PREFIX);
            let values: Vec<String> =
                Some(fold_case(free)).filter(|free| !free.is_empty()).into_iter().collect();
            let built = qualifier(KEY_TEXT).map_or_else(Vec::new, |row| {
                values.iter().map(|value| (row.build)(value)).collect()
            });
            return Self {
                text: text.to_owned(),
                key: TermKey::Text,
                name: String::new(),
                values,
                value_spans: Vec::new(),
                negated,
                span,
                validity: Validity::Valid,
                built,
                ignored: false,
            };
        };
        let name = name.to_lowercase();
        let raw_start = span.start + token.len() - raw.len();
        let fold = qualifier(&name).is_some_and(|row| !row.values.is_empty());
        let (values, value_spans): (Vec<String>, Vec<Range<usize>>) = value_pieces(raw, fold)
            .into_iter()
            .map(|(value, range)| (value, raw_start + range.start..raw_start + range.end))
            .unzip();
        let (key, built, validity) = match qualifier(&name) {
            Some(row) => {
                let built: Vec<Built> =
                    values.iter().map(|value| row.build_checked(value)).collect();
                let validity = validity_of(row, &values, &built);
                (row.key, built, validity)
            }
            None => (TermKey::Unknown, Vec::new(), Validity::Unknown),
        };
        Self {
            text: text.to_owned(),
            key,
            name,
            values,
            value_spans,
            negated,
            span,
            validity,
            built,
            ignored: false,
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
        self.validity == Validity::Valid
            && !self.ignored
            && !self.values.is_empty()
            && self.key != TermKey::Sort
    }

    fn neutral(&self) -> bool {
        !self.built.is_empty()
            && self.built.iter().all(|item| *item == Built::Query(PrQuery::Anything))
    }

    fn verdict(&self, row: &PullRequestRowView) -> Option<bool> {
        self.constrains().then(|| self.built.iter().any(|item| item.admits(row)) != self.negated)
    }

    fn local_verdict(&self, row: &LocalRowView) -> Option<bool> {
        self.constrains()
            .then(|| self.built.iter().any(|item| item.admits_local(row)) != self.negated)
    }

    fn query(&self) -> Option<PrQuery> {
        let mut queries: Vec<PrQuery> = self.built.iter().filter_map(Built::query).collect();
        let joined = match queries.len() {
            0 => return None,
            1 => queries.pop()?,
            _ => PrQuery::Or(queries),
        };
        Some(if self.negated { PrQuery::Not(Box::new(joined)) } else { joined })
    }

    fn sort(&self) -> Option<PrListSort> {
        (self.key == TermKey::Sort && self.validity == Validity::Valid && !self.negated)
            .then(|| self.values.first().and_then(|value| PrListSort::parse(value)))
            .flatten()
    }
}

pub(super) fn token_spans(input: &str) -> Vec<Range<usize>> {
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
    expr: Option<Expr>,
    refusal: Option<Refusal>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Refusal {
    Unsupported(String),
    NegatedAnything,
    Group(GroupFault),
}

impl Refusal {
    fn of(terms: &[QueryTerm], fault: Option<GroupFault>) -> Option<Self> {
        fault.map(Self::Group).or_else(|| {
            terms.iter().find_map(|term| {
                if term.validity == Validity::Unsupported {
                    Some(Self::Unsupported(term.name.clone()))
                } else {
                    (term.negated && term.neutral()).then_some(Self::NegatedAnything)
                }
            })
        })
    }

    fn error(&self) -> Error {
        invalid(&match self {
            Self::Unsupported(name) => copy::pr_view_unsupported(name),
            Self::NegatedAnything => copy::PR_VIEW_NEGATED_ANYTHING.to_owned(),
            Self::Group(GroupFault::Unbalanced) => copy::PR_VIEW_GROUP_UNBALANCED.to_owned(),
            Self::Group(GroupFault::TooDeep) => copy::PR_VIEW_GROUP_TOO_DEEP.to_owned(),
        })
    }
}

fn refused(term: &QueryTerm) -> Error {
    let token: String = term.text.chars().take(MAX_TOKEN_CHARS).collect();
    invalid(&copy::pr_view_refused(escape_control(&token)))
}

impl PrListQuery {
    pub fn parse(input: &str) -> Self {
        let lexed = lex(input);
        let terms: Vec<QueryTerm> = lexed
            .words
            .iter()
            .filter_map(|span| {
                let text = input.get(span.clone())?;
                let token: String = text.chars().take(MAX_TOKEN_CHARS).collect();
                Some(QueryTerm::parse(span.clone(), text, &token))
            })
            .collect();
        let mut sort = PrListSort::default();
        for applied in terms.iter().filter_map(QueryTerm::sort) {
            sort = applied;
        }
        let refusal = Refusal::of(&terms, lexed.fault);
        Self { terms, sort, expr: lexed.parse(), refusal }
    }

    pub fn refusal(&self) -> Option<Error> {
        self.refusal.as_ref().map(Refusal::error)
    }

    pub(super) fn to_pr_query(&self) -> Result<PrQuery> {
        if let Some(error) = self.refusal() {
            return Err(error);
        }
        for term in &self.terms {
            let listed_only = term.key == TermKey::Sort
                || term.built.iter().any(|item| matches!(item, Built::Fact(_) | Built::Sort(_)));
            if term.validity != Validity::Valid || listed_only {
                return Err(refused(term));
            }
        }
        let leaf = |index: usize| self.terms.get(index).and_then(QueryTerm::query);
        let query = self
            .expr
            .as_ref()
            .and_then(|expr| expr.to_query(&leaf))
            .ok_or_else(|| invalid(copy::PR_VIEW_EMPTY_QUERY.as_str()))?;
        query.validated()?;
        Ok(query)
    }

    pub fn hint(&self, input: &str) -> Option<QueryHint> {
        let spans = token_spans(input);
        if spans.len() == MAX_QUERY_TERMS
            && spans.last().is_some_and(|span| !input[span.end..].trim().is_empty())
        {
            return Some(QueryHint { problem: HintProblem::TermLimit, fix: None });
        }
        let term = self.terms.iter().find(|term| term.validity != Validity::Valid)?;
        term.hint(input)
    }

    pub fn narrows_beyond_state(&self) -> bool {
        self.terms.iter().any(|term| {
            term.constrains() && !term.negated && !term.is_state_filter() && !term.neutral()
        })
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
        self.refusal.is_none()
            && self.expr.as_ref().is_none_or(|expr| {
                expr.eval(&|index| self.terms.get(index)?.verdict(row)) != Some(false)
            })
    }

    pub fn admits_local(&self, row: &LocalRowView) -> bool {
        self.refusal.is_none()
            && self.expr.as_ref().is_none_or(|expr| {
                expr.eval(&|index| self.terms.get(index)?.local_verdict(row)) != Some(false)
            })
    }

    pub fn without_state(&self) -> Self {
        self.without(|term| term.is_state_filter())
    }

    fn without(&self, dropped: impl Fn(&QueryTerm) -> bool) -> Self {
        let mut kept = self.clone();
        for term in &mut kept.terms {
            let drop = dropped(term);
            term.ignored |= drop;
        }
        kept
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

fn value_candidates(key: TermKey, fixed: &[&str], rows: &[&PullRequestRowView]) -> Vec<String> {
    let facts = || rows.iter().map(|row| &row.facts);
    let viewer = || std::iter::once(VIEWER_ALIAS.to_owned());
    match key {
        TermKey::Author => {
            viewer().chain(distinct(facts().filter_map(|fact| fact.author.clone()))).collect()
        }
        TermKey::Involves => viewer()
            .chain(distinct(
                facts().flat_map(|fact| fact.author.iter().chain(&fact.assignees).cloned()),
            ))
            .collect(),
        TermKey::Assignee => viewer()
            .chain(distinct(facts().flat_map(|fact| fact.assignees.iter().cloned())))
            .collect(),
        TermKey::ReviewRequested => {
            viewer().chain(reviewer_logins(rows, false, is_requested)).collect()
        }
        TermKey::ReviewedBy => viewer().chain(reviewer_logins(rows, false, has_reviewed)).collect(),
        TermKey::ApprovedBy => viewer().chain(reviewer_logins(rows, false, is_approved)).collect(),
        TermKey::TeamReviewRequested => {
            viewer().chain(reviewer_logins(rows, true, is_requested)).collect()
        }
        TermKey::Label => distinct(facts().flat_map(|fact| fact.labels.iter().cloned())),
        TermKey::Base => distinct(facts().filter_map(|fact| fact.base.clone())),
        TermKey::Head => distinct(facts().filter_map(|fact| fact.head.clone())),
        TermKey::Stack => distinct(facts().filter_map(|fact| fact.stack.clone())),
        _ => fixed.iter().map(|value| (*value).to_owned()).collect(),
    }
}

fn vocabulary_of(key: TermKey) -> &'static [&'static str] {
    qualifier_for(key).map_or(&[][..], |row| row.values)
}

fn occurrences(key: TermKey, value: &str, rows: &[&PullRequestRowView]) -> Option<usize> {
    if key == TermKey::Sort {
        return None;
    }
    let built = qualifier_for(key)?.build_checked(value);
    Some(rows.iter().filter(|row| built.admits(row)).count())
}

fn person_adornment(value: &str, avatar: Option<AvatarSource>) -> Adornment {
    Adornment::Person { initials: initials(value.trim_start_matches(HANDLE_PREFIX)), avatar }
}

fn adornment_of(key: TermKey, value: &str, rows: &[&PullRequestRowView]) -> Option<Adornment> {
    match key {
        TermKey::Author
        | TermKey::ReviewRequested
        | TermKey::ReviewedBy
        | TermKey::ApprovedBy
        | TermKey::Involves => Some(person_adornment(value, None)),
        TermKey::Assignee => Some(person_adornment(
            value,
            rows.iter()
                .flat_map(|row| row.detail.assignees.iter().flatten())
                .find(|assignee| assignee.login.eq_ignore_ascii_case(value))
                .and_then(|assignee| assignee.avatar.clone()),
        )),
        TermKey::Ci => Some(Adornment::Ci(ci_tone(value))),
        TermKey::Review => ReviewBucket::parse(value).map(Adornment::Square),
        TermKey::Label => rows
            .iter()
            .filter_map(|row| row.detail.labels.as_ref())
            .flatten()
            .find(|label| label.name.eq_ignore_ascii_case(value))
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

    pub fn title(self) -> ::texts::Text {
        match self {
            Self::Author => copy::COMMON_AUTHOR,
            Self::Label => copy::COMMON_LABEL_LABEL,
            Self::Reviews => copy::COMMON_REVIEWS,
            Self::Assignee => copy::COMMON_ASSIGNEE,
            Self::Ci => copy::COMMON_CI,
            Self::Sort => copy::PR_FACET_SORT,
            Self::Scope => copy::COMMON_VIEW_ANSICHT,
            Self::Overflow => copy::COMMON_MORE_MEHR,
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

fn append_token(input: &str, name: &str, value: &str) -> std::result::Result<String, FacetRefusal> {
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
        TermKey::Ci => labelled(|item| CiBucket::label(item).as_str()),
        TermKey::Review => labelled(|item| ReviewBucket::label(item).as_str()),
        TermKey::Sort => labelled(|item| PrListSort::label(item).as_str()),
        key => value_candidates(key, vocabulary_of(key), rows)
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
            for value in term.values.iter().filter(|value| value.to_lowercase().contains(&needle)) {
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
    ) -> std::result::Result<String, FacetRefusal> {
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
        if !selecting {
            return Ok(applied);
        }
        match self.extended(&applied, option, value) {
            Some(extended) => Ok(extended),
            None => append_token(&applied, option.name, value),
        }
    }

    fn extended(&self, input: &str, option: FacetKey, value: &str) -> Option<String> {
        let term = self.terms.iter().find(|term| {
            term.key == option.key && !term.negated && term.validity == Validity::Valid
        })?;
        let last = term.value_spans.last()?;
        let addition = format!("{VALUE_SEPARATOR}{}", quoted(value));
        let fits = term.text.chars().count() + addition.chars().count() <= MAX_TOKEN_CHARS;
        (fits && input.get(term.span.clone())? == term.text).then(|| {
            let (head, tail) = input.split_at(last.end);
            format!("{head}{addition}{tail}")
        })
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
        match lex(input).words.into_iter().find(|span| (span.start..=span.end).contains(&cursor)) {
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
    listed_qualifiers()
        .filter(|row| row.key != TermKey::Unsupported && row.name.starts_with(prefix))
        .map(|row| {
            splice.suggestion(format!("{}{KEY_SEPARATOR}", row.name), false).map(|suggestion| {
                Suggestion { description: row.description.map(|text| text.as_str()), ..suggestion }
            })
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
    let (key, fixed) =
        qualifier(name).map_or((TermKey::Unknown, &[][..]), |row| (row.key, row.values));
    let typed = rest.get(piece_ranges(rest).last()?.start..)?;
    if typed.starts_with(QUOTE) {
        return Some(Vec::new());
    }
    let splice = Splice { input, replace: end - typed.len()..end };
    let prefix = typed.to_lowercase();
    let mut items = value_candidates(key, fixed, rows)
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
