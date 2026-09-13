use diesel::dsl::{not, InnerJoinQuerySource};
use diesel::expression::BoxableExpression;
use diesel::prelude::*;
use diesel::sql_types::Bool;
use diesel::sqlite::Sqlite;
use shared_errors::{Error, Result};
use shared_types::{PrQuery, PR_QUERY_EMPTY_GROUP};

use crate::sql::db_models::DbPullRequest;
use crate::sql::error::map_backend_error;
use crate::sql::filter::stored_pull_request_state;
use crate::sql::limits::PULL_REQUEST_LIST_LIMIT;
use crate::sql::records::PullRequestRecord;
use crate::sql::schema::provider_repository::dsl as provider_repository_dsl;
use crate::sql::schema::pull_request::dsl as pull_request_dsl;
use crate::sql::tables::PULL_REQUEST_TABLE;

const LIST_OPERATION: &str = "pull_request_filter_list";
const LABEL_ENCODE_FAILURE: &str = "pull request label filter could not be encoded";

diesel::define_sql_function! {
    fn instr(
        haystack: diesel::sql_types::Text,
        needle: diesel::sql_types::Text,
    ) -> diesel::sql_types::Integer;
}

type FilterSource = InnerJoinQuerySource<
    crate::sql::schema::pull_request::table,
    crate::sql::schema::provider_repository::table,
>;
type FilterPredicate = Box<dyn BoxableExpression<FilterSource, Sqlite, SqlType = Bool>>;

#[derive(Clone, Copy)]
enum GroupKind {
    And,
    Or,
}

pub(crate) struct PrQueryRepository;

impl PrQueryRepository {
    pub(crate) fn list_matching(
        conn: &mut SqliteConnection,
        filter: &PrQuery,
    ) -> Result<Vec<PullRequestRecord>> {
        filter.validated()?;
        let predicate = translate(filter)?;
        let rows: Vec<DbPullRequest> = pull_request_dsl::pull_request
            .inner_join(provider_repository_dsl::provider_repository)
            .filter(predicate)
            .select(DbPullRequest::as_select())
            .order(pull_request_dsl::number.desc())
            .then_order_by(pull_request_dsl::id.desc())
            .limit(PULL_REQUEST_LIST_LIMIT)
            .load(conn)
            .map_err(|error| map_backend_error(LIST_OPERATION, PULL_REQUEST_TABLE, error))?;
        rows.into_iter().map(DbPullRequest::into_record).collect()
    }
}

fn translate(query: &PrQuery) -> Result<FilterPredicate> {
    match query {
        PrQuery::And(children) => combine(children, GroupKind::And),
        PrQuery::Or(children) => combine(children, GroupKind::Or),
        PrQuery::Not(inner) => {
            let predicate = not(translate(inner)?);
            Ok(Box::new(predicate))
        }
        PrQuery::Author(name) => {
            let matched = pull_request_dsl::author.eq(name.clone()).assume_not_null();
            let predicate = pull_request_dsl::author.is_not_null().and(matched);
            Ok(Box::new(predicate))
        }
        PrQuery::State(state) => {
            let stored = stored_pull_request_state(state);
            let predicate = pull_request_dsl::state.eq(stored);
            Ok(Box::new(predicate))
        }
        PrQuery::Label(label) => {
            let needle = label_needle(label)?;
            let contains = instr(pull_request_dsl::labels_json.assume_not_null(), needle).gt(0);
            let predicate = pull_request_dsl::labels_json.is_not_null().and(contains);
            Ok(Box::new(predicate))
        }
        PrQuery::RepoPattern(text) => {
            let needle = text.clone();
            let predicate = instr(provider_repository_dsl::display_name, needle).gt(0);
            Ok(Box::new(predicate))
        }
    }
}

fn combine(children: &[PrQuery], kind: GroupKind) -> Result<FilterPredicate> {
    let (first, rest) = children
        .split_first()
        .ok_or_else(|| Error::Validation { reason: PR_QUERY_EMPTY_GROUP.to_string() })?;
    let mut accumulated = translate(first)?;
    for child in rest {
        let next = translate(child)?;
        accumulated = match kind {
            GroupKind::And => Box::new(accumulated.and(next)),
            GroupKind::Or => Box::new(accumulated.or(next)),
        };
    }
    Ok(accumulated)
}

fn label_needle(label: &str) -> Result<String> {
    serde_json::to_string(label)
        .map_err(|error| Error::Validation { reason: format!("{LABEL_ENCODE_FAILURE}: {error}") })
}
