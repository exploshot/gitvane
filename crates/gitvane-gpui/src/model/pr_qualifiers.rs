use chrono::{DateTime, NaiveDate, Utc};
use shared_types::pr_query::{
    PrQuery, PrQueryRange, PrQueryRangeField, PrQueryReview, PrQueryState,
    repository_matches_pattern,
};
use shared_types::pull_request_ipc::PullRequestReviewerDisplayState;

use super::pr_list_query::{
    CI_FAILURE, CI_PENDING, CI_SUCCESS, KEY_SEPARATOR, NEGATION_PREFIX, PrListSort, QUOTE,
    REFERENCE_PREFIX, ReviewBucket, SORT_COMMENTS, SORT_NEWEST, SORT_OLDEST, SORT_SIZE,
    SORT_UPDATED, TEXT_SEPARATOR, TermKey, VALUE_SEPARATOR, VIEWER_ALIAS, Vocabulary, has_reviewed,
    is_requested, reviewer_matches,
};
use super::pr_query_expr::{GROUP_CLOSE, GROUP_OPEN, KEYWORD_AND, KEYWORD_OR};
use super::pull_requests::PullRequestRowView;
use super::repository_pull_requests::LocalRowView;
use super::times::SECONDS_PER_DAY;
use crate::copy;

pub(super) const KEY_IS: &str = "is";
const KEY_STATE: &str = "state";
const KEY_DRAFT: &str = "draft";
const ALIAS_WIP: &str = "wip";
const KEY_NO: &str = "no";
pub(super) const KEY_AUTHOR: &str = "author";
pub(super) const KEY_ASSIGNEE: &str = "assignee";
pub(super) const KEY_REVIEW_REQUESTED: &str = "review-requested";
const KEY_TEAM_REVIEW_REQUESTED: &str = "team-review-requested";
pub(super) const KEY_REVIEWED_BY: &str = "reviewed-by";
pub(super) const KEY_APPROVED_BY: &str = "approved-by";
pub(super) const KEY_INVOLVES: &str = "involves";
pub(super) const KEY_LABEL: &str = "label";
pub(super) const KEY_CI: &str = "ci";
const ALIAS_STATUS: &str = "status";
pub(super) const KEY_REVIEW: &str = "review";
pub(super) const KEY_BASE: &str = "base";
const ALIAS_TARGET_BRANCH: &str = "target-branch";
pub(super) const KEY_HEAD: &str = "head";
const ALIAS_SOURCE_BRANCH: &str = "source-branch";
const KEY_STACK: &str = "stack";
pub(super) const KEY_REPO: &str = "repo";
pub(super) const KEY_REPO_ID: &str = "repo-id";
pub(super) const KEY_HEAD_OID: &str = "head-oid";
pub(super) const KEY_STACKED_ON: &str = "stacked-on";
pub(super) const KEY_SORT: &str = "sort";
pub(super) const KEY_CREATED: &str = "created";
pub(super) const KEY_UPDATED: &str = "updated";
pub(super) const KEY_MERGED: &str = "merged";
pub(super) const KEY_CLOSED: &str = "closed";
pub(super) const KEY_COMMENTS: &str = "comments";
const KEY_MENTIONS: &str = "mentions";
const ALIASES_UNSUPPORTED: [&str; 3] = ["commenter", "my-reaction", "milestone"];
pub(super) const KEY_TEXT: &str = "";

pub(super) const IS_OPEN: &str = "open";
const IS_CLOSED: &str = "closed";
const IS_MERGED: &str = "merged";
const IS_LOCKED: &str = "locked";
const IS_CONFLICT: &str = "conflict";
const IS_STACKED: &str = "stacked";
const IS_DRAFT: &str = "draft";
const IS_PR: &str = "pr";
const IS_VALUES: [&str; 8] =
    [IS_OPEN, IS_CLOSED, IS_MERGED, IS_LOCKED, IS_DRAFT, IS_CONFLICT, IS_STACKED, IS_PR];
pub(super) const STATE_VALUES: [&str; 4] = [IS_OPEN, IS_CLOSED, IS_MERGED, IS_LOCKED];

const YES: &str = "yes";
const NO: &str = "no";
const DRAFT_VALUES: [&str; 2] = [YES, NO];
const NO_ASSIGNEE: &str = "assignee";
const NO_LABEL: &str = "label";
const NO_MILESTONE: &str = "milestone";
const NO_VALUES: [&str; 3] = [NO_ASSIGNEE, NO_LABEL, NO_MILESTONE];

pub(super) const REVIEW_APPROVED: &str = "approved";
pub(super) const REVIEW_CHANGES: &str = "changes";
const REVIEW_CHANGES_REQUESTED: &str = "changes_requested";
pub(super) const REVIEW_REQUIRED: &str = "required";
pub(super) const REVIEW_NONE: &str = "none";
const REVIEW_VALUES: [&str; 5] =
    [REVIEW_NONE, REVIEW_REQUIRED, REVIEW_APPROVED, REVIEW_CHANGES, REVIEW_CHANGES_REQUESTED];
const CI_VALUES: [&str; 3] = [CI_FAILURE, CI_SUCCESS, CI_PENDING];
const SORT_VALUES: [&str; 5] = [SORT_NEWEST, SORT_OLDEST, SORT_UPDATED, SORT_COMMENTS, SORT_SIZE];

const DATE_FORMAT: &str = "%Y-%m-%d";
const RANGE_SEPARATOR: &str = "..";
const OPEN_BOUND: &str = "*";
const AT_LEAST: &str = ">=";
const AT_MOST: &str = "<=";
const ABOVE: &str = ">";
const BELOW: &str = "<";
const OR_SEPARATOR: &str = " OR ";

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Fact {
    Stack(String),
}

impl Fact {
    fn admits(&self, row: &PullRequestRowView) -> bool {
        match self {
            Self::Stack(name) => {
                row.facts.stack.as_deref().is_some_and(|held| held.eq_ignore_ascii_case(name))
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Built {
    Query(PrQuery),
    Fact(Fact),
    Sort(PrListSort),
    Unsupported,
    Invalid,
}

impl Built {
    pub(super) fn admits(&self, row: &PullRequestRowView) -> bool {
        match self {
            Self::Query(query) => admits(query, row),
            Self::Fact(fact) => fact.admits(row),
            Self::Sort(_) | Self::Unsupported | Self::Invalid => false,
        }
    }

    pub(super) fn admits_local(&self, row: &LocalRowView) -> bool {
        match self {
            Self::Query(query) => admits_local(query, row),
            Self::Fact(_) | Self::Sort(_) | Self::Unsupported | Self::Invalid => false,
        }
    }

    pub(super) fn query(&self) -> Option<PrQuery> {
        match self {
            Self::Query(query) => Some(query.clone()),
            _ => None,
        }
    }
}

pub(super) struct Qualifier {
    pub name: &'static str,
    pub aliases: &'static [&'static str],
    pub key: TermKey,
    pub description: Option<::texts::Text>,
    pub values: &'static [&'static str],
    pub build: fn(&str) -> Built,
    decompose: fn(&PrQuery) -> Option<(String, bool)>,
}

impl Qualifier {
    pub(super) fn answers_to(&self, name: &str) -> bool {
        self.name == name || self.aliases.contains(&name)
    }

    pub(super) fn build_checked(&self, value: &str) -> Built {
        if !value.is_empty() && (self.values.is_empty() || self.values.contains(&value)) {
            (self.build)(value)
        } else {
            Built::Invalid
        }
    }

    pub(super) fn names(&self) -> impl Iterator<Item = &'static str> {
        std::iter::once(self.name).chain(self.aliases.iter().copied())
    }
}

fn flag_decomposition(value: &str, wanted: bool) -> Option<(String, bool)> {
    Some((value.to_owned(), !wanted))
}

fn no_decomposition(_: &PrQuery) -> Option<(String, bool)> {
    None
}

fn state_token(state: &PrQueryState) -> &'static str {
    match state {
        PrQueryState::Open => IS_OPEN,
        PrQueryState::Closed => IS_CLOSED,
        PrQueryState::Merged => IS_MERGED,
        PrQueryState::Locked => IS_LOCKED,
    }
}

fn build_is(value: &str) -> Built {
    Built::Query(match value {
        IS_OPEN => PrQuery::State(PrQueryState::Open),
        IS_CLOSED => PrQuery::State(PrQueryState::Closed),
        IS_MERGED => PrQuery::State(PrQueryState::Merged),
        IS_LOCKED => PrQuery::State(PrQueryState::Locked),
        IS_DRAFT => PrQuery::IsDraft(true),
        IS_CONFLICT => PrQuery::HasConflict(true),
        IS_STACKED => PrQuery::IsStacked(true),
        IS_PR => PrQuery::Anything,
        _ => return Built::Invalid,
    })
}

fn decompose_is(query: &PrQuery) -> Option<(String, bool)> {
    match query {
        PrQuery::Anything => Some((IS_PR.to_owned(), false)),
        PrQuery::State(state) => Some((state_token(state).to_owned(), false)),
        PrQuery::IsDraft(wanted) => flag_decomposition(IS_DRAFT, *wanted),
        PrQuery::HasConflict(wanted) => flag_decomposition(IS_CONFLICT, *wanted),
        PrQuery::IsStacked(wanted) => flag_decomposition(IS_STACKED, *wanted),
        _ => None,
    }
}

fn build_draft(value: &str) -> Built {
    match value {
        YES => Built::Query(PrQuery::IsDraft(true)),
        NO => Built::Query(PrQuery::Not(Box::new(PrQuery::IsDraft(true)))),
        _ => Built::Invalid,
    }
}

fn build_no(value: &str) -> Built {
    match value {
        NO_ASSIGNEE => Built::Query(PrQuery::HasAssignee(false)),
        NO_LABEL => Built::Query(PrQuery::HasLabel(false)),
        NO_MILESTONE => Built::Unsupported,
        _ => Built::Invalid,
    }
}

fn decompose_no(query: &PrQuery) -> Option<(String, bool)> {
    match query {
        PrQuery::HasAssignee(present) => Some((NO_ASSIGNEE.to_owned(), *present)),
        PrQuery::HasLabel(present) => Some((NO_LABEL.to_owned(), *present)),
        _ => None,
    }
}

fn build_review(value: &str) -> Built {
    Built::Query(PrQuery::Review(match value {
        REVIEW_NONE => PrQueryReview::None,
        REVIEW_REQUIRED => PrQueryReview::Required,
        REVIEW_APPROVED => PrQueryReview::Approved,
        REVIEW_CHANGES | REVIEW_CHANGES_REQUESTED => PrQueryReview::ChangesRequested,
        _ => return Built::Invalid,
    }))
}

fn review_token(review: &PrQueryReview) -> &'static str {
    match review {
        PrQueryReview::None => REVIEW_NONE,
        PrQueryReview::Required => REVIEW_REQUIRED,
        PrQueryReview::Approved => REVIEW_APPROVED,
        PrQueryReview::ChangesRequested => REVIEW_CHANGES,
    }
}

fn review_bucket(review: &PrQueryReview) -> ReviewBucket {
    match review {
        PrQueryReview::None => ReviewBucket::Unreviewed,
        PrQueryReview::Required => ReviewBucket::Required,
        PrQueryReview::Approved => ReviewBucket::Approved,
        PrQueryReview::ChangesRequested => ReviewBucket::Changes,
    }
}

fn build_sort(value: &str) -> Built {
    match PrListSort::parse(value) {
        Some(sort) => Built::Sort(sort),
        None => Built::Invalid,
    }
}

#[derive(Debug, Clone, Copy)]
enum RangeKind {
    Count,
    Date,
}

fn operand(kind: RangeKind, text: &str) -> Option<(i64, i64)> {
    match kind {
        RangeKind::Count => text.parse::<i64>().ok().map(|count| (count, count)),
        RangeKind::Date => {
            let start = NaiveDate::parse_from_str(text, DATE_FORMAT)
                .ok()?
                .and_hms_opt(0, 0, 0)?
                .and_utc()
                .timestamp();
            Some((start, start + SECONDS_PER_DAY - 1))
        }
    }
}

fn bound(kind: RangeKind, text: &str, edge: fn((i64, i64)) -> i64) -> Option<Option<i64>> {
    if text == OPEN_BOUND { Some(None) } else { Some(Some(edge(operand(kind, text)?))) }
}

fn first_second((start, _): (i64, i64)) -> i64 {
    start
}

fn last_second((_, end): (i64, i64)) -> i64 {
    end
}

fn parse_range(kind: RangeKind, text: &str) -> Option<PrQueryRange> {
    let (min, max) = if let Some(rest) = text.strip_prefix(AT_LEAST) {
        (Some(first_second(operand(kind, rest)?)), None)
    } else if let Some(rest) = text.strip_prefix(AT_MOST) {
        (None, Some(last_second(operand(kind, rest)?)))
    } else if let Some(rest) = text.strip_prefix(ABOVE) {
        (Some(last_second(operand(kind, rest)?).saturating_add(1)), None)
    } else if let Some(rest) = text.strip_prefix(BELOW) {
        (None, Some(first_second(operand(kind, rest)?).saturating_sub(1)))
    } else if let Some((low, high)) = text.split_once(RANGE_SEPARATOR) {
        (bound(kind, low, first_second)?, bound(kind, high, last_second)?)
    } else {
        let (start, end) = operand(kind, text)?;
        (Some(start), Some(end))
    };
    let range = PrQueryRange { min, max };
    range.validated().ok()?;
    Some(range)
}

fn range_built(value: &str, kind: RangeKind, make: fn(PrQueryRange) -> PrQuery) -> Built {
    match parse_range(kind, value) {
        Some(range) => Built::Query(make(range)),
        None => Built::Invalid,
    }
}

fn bound_text(kind: RangeKind, value: i64, last: bool) -> Option<String> {
    match kind {
        RangeKind::Count => Some(value.to_string()),
        RangeKind::Date => {
            let boundary = if last { value.checked_add(1)? } else { value };
            if boundary.rem_euclid(SECONDS_PER_DAY) != 0 {
                return None;
            }
            let day = DateTime::<Utc>::from_timestamp(value, 0)?;
            Some(day.format(DATE_FORMAT).to_string())
        }
    }
}

fn render_range(range: &PrQueryRange, kind: RangeKind) -> Option<String> {
    match (range.min, range.max) {
        (Some(min), Some(max)) => {
            let low = bound_text(kind, min, false)?;
            let high = bound_text(kind, max, true)?;
            Some(if low == high { low } else { format!("{low}{RANGE_SEPARATOR}{high}") })
        }
        (Some(min), None) => Some(format!("{AT_LEAST}{}", bound_text(kind, min, false)?)),
        (None, Some(max)) => Some(format!("{AT_MOST}{}", bound_text(kind, max, true)?)),
        (None, None) => None,
    }
}

macro_rules! text_row {
    ($name:expr, $aliases:expr, $key:expr, $description:expr, $variant:ident) => {
        Qualifier {
            name: $name,
            aliases: $aliases,
            key: $key,
            description: $description,
            values: &[],
            build: |value| Built::Query(PrQuery::$variant(value.to_owned())),
            decompose: |query| match query {
                PrQuery::$variant(value) => Some((value.clone(), false)),
                _ => None,
            },
        }
    };
}

macro_rules! range_row {
    ($name:expr, $description:expr, $variant:ident, $kind:expr) => {
        Qualifier {
            name: $name,
            aliases: &[],
            key: TermKey::Range,
            description: $description,
            values: &[],
            build: |value| range_built(value, $kind, PrQuery::$variant),
            decompose: |query| match query {
                PrQuery::$variant(range) => render_range(range, $kind).map(|text| (text, false)),
                _ => None,
            },
        }
    };
}

macro_rules! fact_row {
    ($name:expr, $key:expr, $description:expr, $variant:ident) => {
        Qualifier {
            name: $name,
            aliases: &[],
            key: $key,
            description: $description,
            values: &[],
            build: |value| Built::Fact(Fact::$variant(value.to_owned())),
            decompose: no_decomposition,
        }
    };
}

static QUALIFIERS: &[Qualifier] = &[
    Qualifier {
        name: KEY_IS,
        aliases: &[],
        key: TermKey::Is,
        description: Some(copy::PR_QUERY_DESC_IS),
        values: &IS_VALUES,
        build: build_is,
        decompose: decompose_is,
    },
    Qualifier {
        name: KEY_STATE,
        aliases: &[],
        key: TermKey::Is,
        description: Some(copy::PR_QUERY_DESC_STATE),
        values: &STATE_VALUES,
        build: build_is,
        decompose: no_decomposition,
    },
    Qualifier {
        name: KEY_DRAFT,
        aliases: &[ALIAS_WIP],
        key: TermKey::Draft,
        description: Some(copy::PR_QUERY_DESC_DRAFT),
        values: &DRAFT_VALUES,
        build: build_draft,
        decompose: no_decomposition,
    },
    Qualifier {
        name: KEY_NO,
        aliases: &[],
        key: TermKey::No,
        description: Some(copy::PR_QUERY_DESC_NO),
        values: &NO_VALUES,
        build: build_no,
        decompose: decompose_no,
    },
    text_row!(KEY_AUTHOR, &[], TermKey::Author, Some(copy::PR_QUERY_DESC_AUTHOR), Author),
    text_row!(KEY_ASSIGNEE, &[], TermKey::Assignee, Some(copy::PR_QUERY_DESC_ASSIGNEE), Assignee),
    text_row!(
        KEY_REVIEW_REQUESTED,
        &[],
        TermKey::ReviewRequested,
        Some(copy::PR_QUERY_DESC_REVIEW_REQUESTED),
        ReviewRequested
    ),
    text_row!(
        KEY_TEAM_REVIEW_REQUESTED,
        &[],
        TermKey::TeamReviewRequested,
        Some(copy::PR_QUERY_DESC_TEAM_REVIEW_REQUESTED),
        TeamReviewRequested
    ),
    text_row!(
        KEY_REVIEWED_BY,
        &[],
        TermKey::ReviewedBy,
        Some(copy::PR_QUERY_DESC_REVIEWED_BY),
        ReviewedBy
    ),
    text_row!(
        KEY_APPROVED_BY,
        &[],
        TermKey::ApprovedBy,
        Some(copy::PR_QUERY_DESC_APPROVED_BY),
        ApprovedBy
    ),
    text_row!(KEY_INVOLVES, &[], TermKey::Involves, Some(copy::PR_QUERY_DESC_INVOLVES), Involves),
    text_row!(KEY_LABEL, &[], TermKey::Label, Some(copy::PR_QUERY_DESC_LABEL), Label),
    Qualifier {
        name: KEY_CI,
        aliases: &[ALIAS_STATUS],
        key: TermKey::Ci,
        description: Some(copy::PR_QUERY_DESC_CI),
        values: &CI_VALUES,
        build: |value| Built::Query(PrQuery::CiStatus(value.to_owned())),
        decompose: |query| match query {
            PrQuery::CiStatus(value) => Some((value.clone(), false)),
            _ => None,
        },
    },
    Qualifier {
        name: KEY_REVIEW,
        aliases: &[],
        key: TermKey::Review,
        description: Some(copy::COMMON_REVIEW_STATUS),
        values: &REVIEW_VALUES,
        build: build_review,
        decompose: |query| match query {
            PrQuery::Review(review) => Some((review_token(review).to_owned(), false)),
            _ => None,
        },
    },
    text_row!(
        KEY_BASE,
        &[ALIAS_TARGET_BRANCH],
        TermKey::Base,
        Some(copy::COMMON_TARGET_BRANCH),
        BaseBranch
    ),
    text_row!(
        KEY_HEAD,
        &[ALIAS_SOURCE_BRANCH],
        TermKey::Head,
        Some(copy::PR_QUERY_DESC_HEAD),
        HeadBranch
    ),
    fact_row!(KEY_STACK, TermKey::Stack, Some(copy::PR_QUERY_DESC_STACK), Stack),
    text_row!(
        KEY_REPO,
        &[],
        TermKey::Repo,
        Some(copy::COMMON_REPOSITORY_NAME_CONTAINS),
        RepoPattern
    ),
    text_row!(KEY_REPO_ID, &[], TermKey::RepoId, Some(copy::PR_QUERY_DESC_REPO_ID), RepoIdEquals),
    text_row!(
        KEY_HEAD_OID,
        &[],
        TermKey::HeadOid,
        Some(copy::PR_QUERY_DESC_HEAD_OID),
        HeadOidEquals
    ),
    text_row!(
        KEY_STACKED_ON,
        &[],
        TermKey::StackedOn,
        Some(copy::PR_QUERY_DESC_STACKED_ON),
        StackedOnMyBranches
    ),
    Qualifier {
        name: KEY_SORT,
        aliases: &[],
        key: TermKey::Sort,
        description: Some(copy::PR_QUERY_DESC_SORT),
        values: &SORT_VALUES,
        build: build_sort,
        decompose: no_decomposition,
    },
    range_row!(KEY_CREATED, Some(copy::PR_QUERY_DESC_CREATED), Created, RangeKind::Date),
    range_row!(KEY_UPDATED, Some(copy::PR_QUERY_DESC_UPDATED), Updated, RangeKind::Date),
    range_row!(KEY_MERGED, Some(copy::PR_QUERY_DESC_MERGED), Merged, RangeKind::Date),
    range_row!(KEY_CLOSED, Some(copy::PR_QUERY_DESC_CLOSED), Closed, RangeKind::Date),
    range_row!(KEY_COMMENTS, Some(copy::PR_QUERY_DESC_COMMENTS), Comments, RangeKind::Count),
    Qualifier {
        name: KEY_MENTIONS,
        aliases: &ALIASES_UNSUPPORTED,
        key: TermKey::Unsupported,
        description: Some(copy::PR_QUERY_DESC_UNSUPPORTED),
        values: &[],
        build: |_| Built::Unsupported,
        decompose: no_decomposition,
    },
    text_row!(KEY_TEXT, &[], TermKey::Text, None, TitleContains),
];

pub(super) fn qualifier(name: &str) -> Option<&'static Qualifier> {
    QUALIFIERS.iter().find(|candidate| candidate.answers_to(name))
}

pub(super) fn qualifier_for(key: TermKey) -> Option<&'static Qualifier> {
    QUALIFIERS.iter().find(|candidate| candidate.key == key)
}

pub(super) fn listed_qualifiers() -> impl Iterator<Item = &'static Qualifier> {
    QUALIFIERS.iter().filter(|candidate| !matches!(candidate.key, TermKey::Text))
}

pub fn qualifier_names() -> Vec<&'static str> {
    listed_qualifiers().flat_map(Qualifier::names).collect()
}

pub(super) struct Atom {
    pub qualifier: &'static Qualifier,
    pub value: String,
    pub flipped: bool,
}

pub(super) fn decompose(query: &PrQuery) -> Option<Atom> {
    QUALIFIERS.iter().find_map(|qualifier| {
        (qualifier.decompose)(query).map(|(value, flipped)| Atom { qualifier, value, flipped })
    })
}

pub(super) fn is_approved(state: Option<PullRequestReviewerDisplayState>) -> bool {
    state == Some(PullRequestReviewerDisplayState::Approved)
}

fn is_viewer(login: &str) -> bool {
    login == VIEWER_ALIAS
}

fn admits_local(query: &PrQuery, row: &LocalRowView) -> bool {
    match query {
        PrQuery::And(items) => items.iter().all(|item| admits_local(item, row)),
        PrQuery::Or(items) => items.iter().any(|item| admits_local(item, row)),
        PrQuery::Not(inner) => !admits_local(inner, row),
        PrQuery::Anything => true,
        PrQuery::State(PrQueryState::Open) => !row.merged,
        PrQuery::State(PrQueryState::Merged) => row.merged,
        PrQuery::TitleContains(text) => row.title.to_lowercase().contains(text.as_str()),
        _ => false,
    }
}

pub(super) fn admits(query: &PrQuery, row: &PullRequestRowView) -> bool {
    let facts = &row.facts;
    let viewer = &row.viewer;
    let same = |field: Option<&str>, wanted: &str| {
        field.is_some_and(|held| held.eq_ignore_ascii_case(wanted))
    };
    let listed = |fields: &[String], wanted: &str| {
        fields.iter().any(|held| held.eq_ignore_ascii_case(wanted))
    };
    let reviewer = |login: &str| {
        facts.reviewers.iter().any(|held| !held.team && held.login.eq_ignore_ascii_case(login))
    };
    match query {
        PrQuery::And(items) => items.iter().all(|item| admits(item, row)),
        PrQuery::Or(items) => items.iter().any(|item| admits(item, row)),
        PrQuery::Not(inner) => !admits(inner, row),
        PrQuery::Author(login) if is_viewer(login) => viewer.authored,
        PrQuery::Author(login) => same(facts.author.as_deref(), login),
        PrQuery::State(state) => row.detail.state.as_ref() == Some(state),
        PrQuery::Label(label) => listed(&facts.labels, label),
        PrQuery::RepoPattern(pattern) => repository_matches_pattern(&row.repository, pattern),
        PrQuery::RepoIdEquals(id) => facts.repository_id.eq_ignore_ascii_case(id),
        PrQuery::TitleContains(text) => facts.search_text.contains(text.as_str()),
        PrQuery::HeadOidEquals(oid) => {
            row.head.as_ref().is_some_and(|head| head.oid.eq_ignore_ascii_case(oid))
        }
        PrQuery::Assignee(login) if is_viewer(login) => viewer.assigned,
        PrQuery::Assignee(login) => listed(&facts.assignees, login),
        PrQuery::ReviewRequested(login) if is_viewer(login) => viewer.review_requested,
        PrQuery::ReviewRequested(login) => reviewer_matches(facts, false, login, is_requested),
        PrQuery::TeamReviewRequested(team) if is_viewer(team) => viewer.team_review_requested,
        PrQuery::TeamReviewRequested(team) => reviewer_matches(facts, true, team, is_requested),
        PrQuery::ReviewedBy(login) if is_viewer(login) => viewer.reviewed,
        PrQuery::ReviewedBy(login) => reviewer_matches(facts, false, login, has_reviewed),
        PrQuery::ApprovedBy(login) if is_viewer(login) => viewer.approved,
        PrQuery::ApprovedBy(login) => reviewer_matches(facts, false, login, is_approved),
        PrQuery::Involves(login) if is_viewer(login) => {
            viewer.authored || viewer.assigned || viewer.reviewed || viewer.review_requested
        }
        PrQuery::Involves(login) => {
            same(facts.author.as_deref(), login)
                || listed(&facts.assignees, login)
                || reviewer(login)
        }
        PrQuery::CiStatus(status) => {
            facts.ci.is_some_and(|bucket| bucket.value().eq_ignore_ascii_case(status))
        }
        PrQuery::HasConflict(wanted) => facts.conflicting == *wanted,
        PrQuery::IsStacked(wanted) => facts.stack.is_some() == *wanted,
        PrQuery::IsDraft(wanted) => row.detail.draft == *wanted,
        PrQuery::StackedOnMyBranches(login) if is_viewer(login) => viewer.stacked_on,
        PrQuery::StackedOnMyBranches(login) => listed(&facts.stacked_on, login),
        PrQuery::HeadBranch(branch) => same(facts.head.as_deref(), branch),
        PrQuery::BaseBranch(branch) => same(facts.base.as_deref(), branch),
        PrQuery::Review(review) => facts.review == review_bucket(review),
        PrQuery::HasAssignee(wanted) => {
            facts.assignees_known && !facts.assignees.is_empty() == *wanted
        }
        PrQuery::HasLabel(wanted) => facts.labels_known && !facts.labels.is_empty() == *wanted,
        PrQuery::Created(_)
        | PrQuery::Updated(_)
        | PrQuery::Merged(_)
        | PrQuery::Closed(_)
        | PrQuery::Comments(_) => in_range(query, row),
        PrQuery::Anything => true,
    }
}

fn in_range(query: &PrQuery, row: &PullRequestRowView) -> bool {
    let facts = &row.facts;
    let Some((field, range)) = query.ranged() else {
        return false;
    };
    let value = match field {
        PrQueryRangeField::Created => facts.created_at,
        PrQueryRangeField::Updated => facts.updated_at,
        PrQueryRangeField::Comments => facts.comment_count,
        PrQueryRangeField::Closed => facts.closed_at,
        PrQueryRangeField::Merged => {
            if row.detail.state == Some(PrQueryState::Merged) {
                facts.closed_at
            } else {
                None
            }
        }
    };
    value.is_some_and(|at| range.contains(at))
}

fn value_text(value: &str) -> Option<String> {
    if value.contains(QUOTE) {
        return None;
    }
    let needs_quotes = value.chars().any(|character| {
        character.is_whitespace() || [VALUE_SEPARATOR, GROUP_OPEN, GROUP_CLOSE].contains(&character)
    });
    Some(if needs_quotes { format!("{QUOTE}{value}{QUOTE}") } else { value.to_owned() })
}

fn text_token(value: &str) -> Option<String> {
    let plain = !value.is_empty()
        && value.chars().all(|character| {
            !character.is_whitespace()
                && ![QUOTE, KEY_SEPARATOR, GROUP_OPEN, GROUP_CLOSE].contains(&character)
        })
        && !value.starts_with([NEGATION_PREFIX, REFERENCE_PREFIX])
        && ![KEYWORD_AND, KEYWORD_OR].contains(&value);
    if plain {
        Some(value.to_owned())
    } else if value.contains(QUOTE) {
        None
    } else {
        Some(format!("{QUOTE}{value}{QUOTE}"))
    }
}

fn sign(negated: bool) -> String {
    negated.then_some(NEGATION_PREFIX).into_iter().collect()
}

fn leaf_token(query: &PrQuery, negated: bool) -> Option<String> {
    let atom = decompose(query)?;
    let negated = negated != atom.flipped;
    if atom.qualifier.name == KEY_TEXT {
        return Some(format!("{}{}", sign(negated), text_token(&atom.value)?));
    }
    Some(format!(
        "{}{}{KEY_SEPARATOR}{}",
        sign(negated),
        atom.qualifier.name,
        value_text(&atom.value)?
    ))
}

fn comma_token(items: &[PrQuery], negated: bool) -> Option<String> {
    let atoms = items.iter().map(decompose).collect::<Option<Vec<_>>>()?;
    let first = atoms.first()?;
    let shared = atoms.len() > 1
        && first.qualifier.name != KEY_TEXT
        && atoms.iter().all(|atom| !atom.flipped && atom.qualifier.name == first.qualifier.name);
    if !shared {
        return None;
    }
    let values = atoms
        .iter()
        .map(|atom| value_text(&atom.value))
        .collect::<Option<Vec<_>>>()?
        .join(&VALUE_SEPARATOR.to_string());
    Some(format!("{}{}{KEY_SEPARATOR}{values}", sign(negated), first.qualifier.name))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Context {
    Top,
    Conjunction,
}

fn negated_group(group: &PrQuery) -> Option<String> {
    let text = render_group(group, Context::Top)?;
    Some(format!("{NEGATION_PREFIX}{GROUP_OPEN}{text}{GROUP_CLOSE}"))
}

fn render_group(query: &PrQuery, context: Context) -> Option<String> {
    match query {
        PrQuery::And(items) => Some(
            items
                .iter()
                .map(|item| render_group(item, Context::Conjunction))
                .collect::<Option<Vec<_>>>()?
                .join(TEXT_SEPARATOR),
        ),
        PrQuery::Or(items) => {
            if let Some(token) = comma_token(items, false) {
                return Some(token);
            }
            let text = items
                .iter()
                .map(|item| render_group(item, Context::Top))
                .collect::<Option<Vec<_>>>()?
                .join(OR_SEPARATOR);
            Some(if context == Context::Conjunction {
                format!("{GROUP_OPEN}{text}{GROUP_CLOSE}")
            } else {
                text
            })
        }
        PrQuery::Not(inner) => match inner.as_ref() {
            PrQuery::Not(twice) => render_group(twice, context),
            PrQuery::Or(items) => comma_token(items, true).or_else(|| negated_group(inner)),
            PrQuery::And(_) => negated_group(inner),
            leaf => leaf_token(leaf, true),
        },
        leaf => leaf_token(leaf, false),
    }
}

pub(super) fn render(query: &PrQuery) -> Option<String> {
    render_group(query, Context::Top)
}
