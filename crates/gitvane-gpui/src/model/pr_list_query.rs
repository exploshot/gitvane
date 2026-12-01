use std::cmp::Reverse;
use std::collections::BTreeSet;
use std::ops::Range;

use providers::contract::dto::is_bidi_control;
use shared_types::pr_query::PrQueryState;
use shared_types::pull_request_ipc::{
    NormalizedPullRequest, PrReviewDecision, PullRequestReviewerDisplayKind,
    PullRequestReviewerDisplayState,
};

use super::detail::initials;
use super::pull_requests::{PullRequestRowView, ci_tone};
use super::stack::{CiState, ci_state};
use crate::atoms::BadgeTone;
use crate::copy;

pub const MAX_QUERY_TERMS: usize = 32;
pub const MAX_TOKEN_CHARS: usize = 128;
pub const SUGGESTION_MAX_DISTANCE: usize = 3;
pub const MAX_VALUE_SUGGESTIONS: usize = 8;

const VIEWER_ALIAS: &str = "@me";
const HANDLE_PREFIX: char = '@';
const NEGATION_PREFIX: char = '-';
const KEY_SEPARATOR: char = ':';
const VALUE_SEPARATOR: char = ',';
const QUOTE: char = '"';
const REFERENCE_PREFIX: char = '#';
const TEXT_SEPARATOR: &str = " ";
const VALUE_JOIN: &str = ",";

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
    Draft,
}

impl Vocabulary for IsValue {
    const ALL: &'static [Self] = &[Self::Open, Self::Closed, Self::Merged, Self::Draft];

    fn value(self) -> &'static str {
        match self {
            Self::Open => IS_OPEN,
            Self::Closed => IS_CLOSED,
            Self::Merged => IS_MERGED,
            Self::Draft => IS_DRAFT,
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
    const ALL: &'static [Self] = &[Self::Success, Self::Failure, Self::Pending];

    fn value(self) -> &'static str {
        match self {
            Self::Success => CI_SUCCESS,
            Self::Failure => CI_FAILURE,
            Self::Pending => CI_PENDING,
        }
    }
}

impl CiBucket {
    fn tone(self) -> BadgeTone {
        match self {
            Self::Success => BadgeTone::Success,
            Self::Failure => BadgeTone::Danger,
            Self::Pending => BadgeTone::Warning,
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
    const ALL: &'static [Self] = &[Self::Approved, Self::Changes, Self::Required, Self::Unreviewed];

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
    fn of(
        decision: Option<PrReviewDecision>,
        reviewer_states: &[Option<PullRequestReviewerDisplayState>],
    ) -> Self {
        match decision {
            Some(PrReviewDecision::Approved) => Self::Approved,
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
    pub reviewers: Vec<ReviewerFact>,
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
    pub(super) fn of(pull_request: &NormalizedPullRequest) -> Self {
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
        let search_text = [pull_request.number.to_string(), pull_request.title.clone()]
            .into_iter()
            .chain(pull_request.author.clone())
            .chain(display.labels.iter().flatten().map(|label| label.name.clone()))
            .collect::<Vec<_>>()
            .join(TEXT_SEPARATOR)
            .to_lowercase();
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
            reviewers,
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
            }),
            Self::Author if is_viewer => row.viewer.authored,
            Self::Author => same(&facts.author),
            Self::ReviewRequested if is_viewer => row.viewer.review_requested,
            Self::ReviewRequested => reviewer_matches(facts, false, value, is_requested),
            Self::TeamReviewRequested => reviewer_matches(facts, true, value, is_requested),
            Self::ReviewedBy if is_viewer => row.viewer.reviewed,
            Self::ReviewedBy => reviewer_matches(facts, false, value, has_reviewed),
            Self::Label => facts.labels.iter().any(|label| label == value),
            Self::Ci => CiBucket::parse(value).is_some_and(|wanted| facts.ci == Some(wanted)),
            Self::Review => ReviewBucket::parse(value) == Some(facts.review),
            Self::Base => same(&facts.base),
            Self::Head => same(&facts.head),
            Self::Stack => row
                .detail
                .stack_position
                .is_some_and(|position| value.parse::<i64>() == Ok(position)),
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
        Some(invalid) => Validity::InvalidValue { suggestion: nearest(invalid, &allowed) },
        None => Validity::Valid,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunKind {
    Plain,
    Negation,
    Key,
    Separator,
    Value,
    Ci(BadgeTone),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryRun {
    pub text: String,
    pub kind: RunKind,
    pub invalid: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HintProblem {
    UnknownQualifier(String),
    InvalidValue(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenFix {
    pub span: Range<usize>,
    pub replacement: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryHint {
    pub problem: HintProblem,
    pub fix: Option<TokenFix>,
}

fn corrected_value(raw: &str, invalid: &str, suggestion: &str) -> String {
    if raw.starts_with(QUOTE) {
        return suggestion.to_owned();
    }
    raw.split(VALUE_SEPARATOR)
        .map(|piece| if piece.to_lowercase() == invalid { suggestion } else { piece })
        .collect::<Vec<&str>>()
        .join(VALUE_JOIN)
}

fn push_gap(runs: &mut Vec<QueryRun>, gap: &str) {
    if !gap.is_empty() {
        runs.push(QueryRun { text: gap.to_owned(), kind: RunKind::Plain, invalid: false });
    }
}

impl QueryTerm {
    fn unsigned<'a>(&self, token: &'a str) -> Option<&'a str> {
        if self.negated { token.strip_prefix(NEGATION_PREFIX) } else { Some(token) }
    }

    fn sign(&self) -> String {
        if self.negated { NEGATION_PREFIX.to_string() } else { String::new() }
    }

    fn runs(&self, token: &str) -> Option<Vec<QueryRun>> {
        let invalid = self.validity != Validity::Valid;
        let run = |text: &str, kind| QueryRun { text: text.to_owned(), kind, invalid };
        if self.key == TermKey::Text {
            return Some(vec![run(token, RunKind::Plain)]);
        }
        let (name, raw) = self.unsigned(token)?.split_once(KEY_SEPARATOR)?;
        let value_kind = match self.key {
            TermKey::Ci => self
                .values
                .first()
                .and_then(|value| CiBucket::parse(value))
                .map_or(RunKind::Value, |bucket| RunKind::Ci(bucket.tone())),
            _ => RunKind::Value,
        };
        let mut runs = Vec::new();
        if self.negated {
            runs.push(run(&self.sign(), RunKind::Negation));
        }
        runs.push(run(name, RunKind::Key));
        runs.push(run(&KEY_SEPARATOR.to_string(), RunKind::Separator));
        if !raw.is_empty() {
            runs.push(run(raw, value_kind));
        }
        Some(runs)
    }

    fn hint(&self, token: &str) -> Option<QueryHint> {
        let (name, raw) = self.unsigned(token)?.split_once(KEY_SEPARATOR)?;
        let sign = self.sign();
        match &self.validity {
            Validity::Valid => None,
            Validity::Unknown => {
                let keys: Vec<&str> = QUALIFIERS.iter().map(|(key, _)| *key).collect();
                let fix = nearest(&name.to_lowercase(), &keys).map(|key| TokenFix {
                    span: self.span.clone(),
                    replacement: format!("{sign}{key}{KEY_SEPARATOR}{raw}"),
                });
                Some(QueryHint { problem: HintProblem::UnknownQualifier(name.to_owned()), fix })
            }
            Validity::InvalidValue { suggestion } => {
                let allowed = self.key.allowed()?;
                let invalid =
                    self.values.iter().find(|value| !allowed.contains(&value.as_str()))?;
                let fix = suggestion.as_ref().map(|suggestion| TokenFix {
                    span: self.span.clone(),
                    replacement: format!(
                        "{sign}{name}{KEY_SEPARATOR}{}",
                        corrected_value(raw, invalid, suggestion)
                    ),
                });
                Some(QueryHint { problem: HintProblem::InvalidValue(invalid.clone()), fix })
            }
        }
    }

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
                let token: String = input[span.clone()].chars().take(MAX_TOKEN_CHARS).collect();
                QueryTerm::parse(span, &token)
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

    pub fn runs(&self, input: &str) -> Option<Vec<QueryRun>> {
        let mut runs = Vec::new();
        let mut cursor = 0;
        for term in &self.terms {
            push_gap(&mut runs, input.get(cursor..term.span.start)?);
            runs.extend(term.runs(input.get(term.span.clone())?)?);
            cursor = term.span.end;
        }
        push_gap(&mut runs, input.get(cursor..)?);
        Some(runs)
    }

    pub fn hint(&self, input: &str) -> Option<QueryHint> {
        let term = self.terms.iter().find(|term| term.validity != Validity::Valid)?;
        term.hint(input.get(term.span.clone())?)
    }

    pub fn has_free_text(&self) -> bool {
        self.terms.iter().any(|term| term.key == TermKey::Text && !term.values.is_empty())
    }

    pub fn admits(&self, row: &PullRequestRowView) -> bool {
        self.required.iter().all(|group| group.iter().any(|term| term.matches(row)))
            && self.excluded.iter().all(|term| !term.matches(row))
    }

    pub fn sort(&self, rows: &mut [&PullRequestRowView]) {
        match self.sort {
            PrListSort::Newest => rows.sort_by_key(|row| Reverse(row.number)),
            PrListSort::Oldest => rows.sort_by_key(|row| row.number),
            PrListSort::Updated => {
                rows.sort_by_key(|row| Reverse((row.facts.updated_at, row.number)))
            }
            PrListSort::Comments => {
                rows.sort_by_key(|row| Reverse((row.facts.comment_count, row.number)))
            }
            PrListSort::Size => rows.sort_by_key(|row| Reverse((row_size(row), row.number))),
        }
    }
}

fn row_size(row: &PullRequestRowView) -> Option<i64> {
    row.detail.change.map(|change| change.additions.saturating_add(change.deletions))
}

const QUALIFIERS: [(&str, &str); 12] = [
    (KEY_IS, copy::PR_QUERY_DESC_IS),
    (KEY_AUTHOR, copy::PR_QUERY_DESC_AUTHOR),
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
    Initials(String),
    Ci(BadgeTone),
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

fn is_plain_value(value: &str) -> bool {
    !value.is_empty()
        && value.chars().all(|character| {
            !character.is_whitespace()
                && !character.is_control()
                && !is_bidi_control(character)
                && character != QUOTE
                && character != VALUE_SEPARATOR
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
        TermKey::ReviewRequested => {
            viewer().chain(reviewer_logins(rows, false, is_requested)).collect()
        }
        TermKey::ReviewedBy => viewer().chain(reviewer_logins(rows, false, has_reviewed)).collect(),
        TermKey::TeamReviewRequested => reviewer_logins(rows, true, is_requested),
        TermKey::Label => distinct(facts().flat_map(|fact| fact.labels.iter().cloned())),
        TermKey::Base => distinct(facts().filter_map(|fact| fact.base.clone())),
        TermKey::Head => distinct(facts().filter_map(|fact| fact.head.clone())),
        TermKey::Stack | TermKey::Text | TermKey::Unknown => Vec::new(),
    }
}

fn adornment_of(key: TermKey, value: &str, rows: &[&PullRequestRowView]) -> Option<Adornment> {
    match key {
        TermKey::Author | TermKey::ReviewRequested | TermKey::ReviewedBy => {
            Some(Adornment::Initials(initials(value.trim_start_matches(HANDLE_PREFIX))))
        }
        TermKey::Ci => Some(Adornment::Ci(ci_tone(value))),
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
    let typed = rest.rsplit_once(VALUE_SEPARATOR).map_or(rest, |(_, last)| last);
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
            let count = (key != TermKey::Sort)
                .then(|| rows.iter().filter(|row| key.matches(&value, row)).count());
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
