use serde::{Deserialize, Serialize};
use shared_errors::{Error, Result};
use shared_types::{PrQuery, PrQueryState};

use crate::sql::error::sql_err;
use crate::sql::records::{validate_text_field, MAX_TEXT_FIELD_BYTES};
use crate::sql::tables::SQL_RECORD_SUBJECT;
use crate::sql::types::{CommitOid, PullRequestState, RecordId};

pub const SAVED_VIEW_FILTER_MAX_DEPTH: usize = shared_types::PR_QUERY_MAX_DEPTH;
pub const SAVED_VIEW_FILTER_MAX_CLAUSES: usize = shared_types::PR_QUERY_MAX_CLAUSES;
pub const SAVED_VIEW_FILTER_MAX_TEXT_BYTES: usize = shared_types::PR_QUERY_MAX_TEXT_BYTES;

pub const UNSUPPORTED_PREDICATE_MESSAGE: &str = "predicate not supported by the current schema";
pub const UNSUPPORTED_ASSIGNEE: &str = "assignee";
pub const UNSUPPORTED_REVIEW_REQUESTED: &str = "review_requested";
pub const UNSUPPORTED_CI_STATUS: &str = "ci_status";
pub const UNSUPPORTED_HAS_CONFLICT: &str = "has_conflict";
pub const UNSUPPORTED_IS_STACKED: &str = "is_stacked";

const ROOT_DEPTH: usize = 1;
const ENCODE_OPERATION: &str = "saved_view_filter_encode";
const DECODE_OPERATION: &str = "saved_view_filter_decode";
const TOO_DEEP: &str = "saved view filter nesting exceeds its budget";
const TOO_MANY_CLAUSES: &str = "saved view filter clause count exceeds its budget";
const EMPTY_GROUP: &str = "saved view filter group needs at least one clause";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum SavedViewFilter {
    All(Vec<SavedViewFilter>),
    Any(Vec<SavedViewFilter>),
    Not(Box<SavedViewFilter>),
    StateEquals(PullRequestState),
    TitleContains(String),
    HeadOidEquals(CommitOid),
    ProviderRepositoryEquals(RecordId),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedPrViewRecord {
    pub id: RecordId,
    pub provider_account_id: Option<RecordId>,
    pub name: String,
    pub filter: PrQuery,
    pub sort_order: i32,
    pub updated_at: i64,
}

#[derive(Debug)]
pub struct SavedPrViewFailure {
    pub id: String,
    pub name: String,
    pub error: Error,
}

#[derive(Debug)]
pub struct SavedPrViewLoad {
    pub views: Vec<SavedPrViewRecord>,
    pub rejected: Vec<SavedPrViewFailure>,
}

impl SavedViewFilter {
    pub fn validated(&self) -> Result<()> {
        let mut clauses = 0usize;
        self.walk(ROOT_DEPTH, &mut clauses)
    }

    pub fn to_validated_json(&self) -> Result<String> {
        self.validated()?;
        serde_json::to_string(self).map_err(sql_err(ENCODE_OPERATION, SQL_RECORD_SUBJECT))
    }

    pub fn from_validated_json(raw: &str) -> Result<Self> {
        let parsed: Self =
            serde_json::from_str(raw).map_err(sql_err(DECODE_OPERATION, SQL_RECORD_SUBJECT))?;
        parsed.validated()?;
        Ok(parsed)
    }

    fn walk(&self, depth: usize, clauses: &mut usize) -> Result<()> {
        if depth > SAVED_VIEW_FILTER_MAX_DEPTH {
            return Err(Error::Validation { reason: TOO_DEEP.to_string() });
        }
        *clauses += 1;
        if *clauses > SAVED_VIEW_FILTER_MAX_CLAUSES {
            return Err(Error::Validation { reason: TOO_MANY_CLAUSES.to_string() });
        }
        match self {
            Self::All(group) | Self::Any(group) => {
                if group.is_empty() {
                    return Err(Error::Validation { reason: EMPTY_GROUP.to_string() });
                }
                for clause in group {
                    clause.walk(depth + 1, clauses)?;
                }
                Ok(())
            }
            Self::Not(clause) => clause.walk(depth + 1, clauses),
            Self::StateEquals(_) | Self::HeadOidEquals(_) | Self::ProviderRepositoryEquals(_) => {
                Ok(())
            }
            Self::TitleContains(needle) => {
                validate_text_field(needle, SAVED_VIEW_FILTER_MAX_TEXT_BYTES)
            }
        }
    }
}

impl SavedPrViewRecord {
    pub fn validated(&self) -> Result<()> {
        validate_text_field(&self.name, MAX_TEXT_FIELD_BYTES)?;
        self.filter.validated()
    }
}

impl TryFrom<SavedViewFilter> for PrQuery {
    type Error = Error;

    fn try_from(filter: SavedViewFilter) -> Result<Self> {
        match filter {
            SavedViewFilter::All(children) => {
                let mut bridged = Vec::with_capacity(children.len());
                for child in children {
                    bridged.push(PrQuery::try_from(child)?);
                }
                Ok(PrQuery::And(bridged))
            }
            SavedViewFilter::Any(children) => {
                let mut bridged = Vec::with_capacity(children.len());
                for child in children {
                    bridged.push(PrQuery::try_from(child)?);
                }
                Ok(PrQuery::Or(bridged))
            }
            SavedViewFilter::Not(child) => {
                let bridged = PrQuery::try_from(*child)?;
                Ok(PrQuery::Not(Box::new(bridged)))
            }
            SavedViewFilter::StateEquals(state) => {
                let query_state = query_pull_request_state(&state);
                Ok(PrQuery::State(query_state))
            }
            SavedViewFilter::TitleContains(needle) => Ok(PrQuery::TitleContains(needle)),
            SavedViewFilter::HeadOidEquals(oid) => {
                Ok(PrQuery::HeadOidEquals(oid.as_str().to_string()))
            }
            SavedViewFilter::ProviderRepositoryEquals(repo_id) => {
                Ok(PrQuery::RepoIdEquals(repo_id.as_str().to_string()))
            }
        }
    }
}

pub fn parse_persisted_filter(raw: &str) -> Result<PrQuery> {
    match PrQuery::from_validated_json(raw) {
        Ok(query) => Ok(query),
        Err(pr_error) => SavedViewFilter::from_validated_json(raw)
            .map_err(|_| pr_error)
            .and_then(PrQuery::try_from),
    }
}

pub fn validate_supported(query: &PrQuery) -> Result<()> {
    match query {
        PrQuery::And(children) | PrQuery::Or(children) => {
            for child in children {
                validate_supported(child)?;
            }
            Ok(())
        }
        PrQuery::Not(child) => validate_supported(child),
        PrQuery::Author(_)
        | PrQuery::State(_)
        | PrQuery::Label(_)
        | PrQuery::RepoPattern(_)
        | PrQuery::RepoIdEquals(_)
        | PrQuery::TitleContains(_)
        | PrQuery::HeadOidEquals(_) => Ok(()),
        PrQuery::Assignee(_) => Err(unsupported_predicate_error(UNSUPPORTED_ASSIGNEE)),
        PrQuery::ReviewRequested(_) => {
            Err(unsupported_predicate_error(UNSUPPORTED_REVIEW_REQUESTED))
        }
        PrQuery::CiStatus(_) => Err(unsupported_predicate_error(UNSUPPORTED_CI_STATUS)),
        PrQuery::HasConflict(_) => Err(unsupported_predicate_error(UNSUPPORTED_HAS_CONFLICT)),
        PrQuery::IsStacked(_) => Err(unsupported_predicate_error(UNSUPPORTED_IS_STACKED)),
    }
}

pub fn unsupported_predicate_error(predicate: &str) -> Error {
    Error::Validation { reason: format!("{UNSUPPORTED_PREDICATE_MESSAGE}: {predicate}") }
}

pub(crate) fn stored_pull_request_state(state: &PrQueryState) -> PullRequestState {
    match state {
        PrQueryState::Open => PullRequestState::Open,
        PrQueryState::Merged => PullRequestState::Merged,
        PrQueryState::Closed => PullRequestState::Closed,
        PrQueryState::Locked => PullRequestState::Locked,
    }
}

pub(crate) fn query_pull_request_state(state: &PullRequestState) -> PrQueryState {
    match state {
        PullRequestState::Open => PrQueryState::Open,
        PullRequestState::Merged => PrQueryState::Merged,
        PullRequestState::Closed => PrQueryState::Closed,
        PullRequestState::Locked => PrQueryState::Locked,
    }
}
