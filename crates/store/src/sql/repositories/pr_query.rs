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
use crate::sql::presets::CURRENT_ACCOUNT_IDENTITY;
use crate::sql::records::{fold_login, PullRequestRecord};
use crate::sql::schema::provider_account::dsl as provider_account_dsl;
use crate::sql::schema::provider_account_team::dsl as provider_account_team_dsl;
use crate::sql::schema::provider_repository::dsl as provider_repository_dsl;
use crate::sql::schema::pull_request::dsl as pull_request_dsl;
use crate::sql::schema::pull_request_reviewer::dsl as pull_request_reviewer_dsl;
use crate::sql::tables::PULL_REQUEST_TABLE;
use crate::sql::types::{PullRequestReviewerKind, PullRequestReviewerState, RecordId};

const LIST_OPERATION: &str = "pull_request_filter_list";
const LABEL_ENCODE_FAILURE: &str = "pull request label filter could not be encoded";
const PAGE_LIMIT_UNREPRESENTABLE: &str = "pull request list limit is unrepresentable as usize";
const FULL_PATH_SEPARATOR: &str = "/";
const FULL_PATH_PREFIX_POSITION: i32 = 1;
const STACKED_ON_MY_BRANCHES_SQL: &str = "pull_request.base_ref_name IS NOT NULL AND (EXISTS (SELECT 1 FROM pull_request AS parent WHERE parent.provider_repository_id = pull_request.provider_repository_id AND parent.state = 'open' AND lower(parent.author) = ? AND parent.head_ref_name = pull_request.base_ref_name AND parent.id <> pull_request.id) OR EXISTS (SELECT 1 FROM stack_node AS node JOIN stack AS local_stack ON local_stack.id = node.stack_id JOIN repository AS local_repo ON local_repo.canonical_git_dir = local_stack.repository_identity JOIN repository_provider_link AS link ON link.local_repository_id = local_repo.id WHERE link.provider_repository_id = pull_request.provider_repository_id AND node.branch_name = pull_request.base_ref_name))";
const ASSIGNED_TO_ME_SQL: &str = "pull_request.assignees_json IS NOT NULL AND instr(lower(pull_request.assignees_json), json_quote((SELECT login FROM provider_account WHERE id = provider_repository.provider_account_id))) > 0";
const REVIEW_REQUESTED_ME_SQL: &str = "(EXISTS (SELECT 1 FROM pull_request_reviewer AS reviewer WHERE reviewer.pull_request_id = pull_request.id AND reviewer.reviewer_kind = 'user' AND reviewer.review_state IN ('requested', 'pending') AND reviewer.reviewer_login = (SELECT login FROM provider_account WHERE id = provider_repository.provider_account_id)) OR EXISTS (SELECT 1 FROM pull_request_reviewer AS reviewer JOIN provider_account_team AS team ON team.team_slug = reviewer.reviewer_login WHERE reviewer.pull_request_id = pull_request.id AND reviewer.reviewer_kind = 'team' AND reviewer.review_state IN ('requested', 'pending') AND team.provider_account_id = provider_repository.provider_account_id AND instr(lower(provider_repository.full_path), team.organization_login || '/') = 1))";
const STACKED_ON_MY_BRANCHES_ME_SQL: &str = "pull_request.base_ref_name IS NOT NULL AND (EXISTS (SELECT 1 FROM pull_request AS parent WHERE parent.provider_repository_id = pull_request.provider_repository_id AND parent.state = 'open' AND lower(parent.author) = (SELECT login FROM provider_account WHERE id = provider_repository.provider_account_id) AND parent.head_ref_name = pull_request.base_ref_name AND parent.id <> pull_request.id) OR EXISTS (SELECT 1 FROM stack_node AS node JOIN stack AS local_stack ON local_stack.id = node.stack_id JOIN repository AS local_repo ON local_repo.canonical_git_dir = local_stack.repository_identity JOIN repository_provider_link AS link ON link.provider_repository_id = pull_request.provider_repository_id WHERE node.branch_name = pull_request.base_ref_name AND link.local_repository_id = local_repo.id))";

diesel::define_sql_function! {
    #[sql_name = "lower"]
    fn ascii_lower(value: diesel::sql_types::Text) -> diesel::sql_types::Text;
}

diesel::define_sql_function! {
    fn instr(
        haystack: diesel::sql_types::Text,
        needle: diesel::sql_types::Text,
    ) -> diesel::sql_types::Integer;
}

pub(crate) type FilterSource = InnerJoinQuerySource<
    crate::sql::schema::pull_request::table,
    crate::sql::schema::provider_repository::table,
>;
pub(crate) type FilterPredicate = Box<dyn BoxableExpression<FilterSource, Sqlite, SqlType = Bool>>;

#[derive(Clone, Copy)]
enum GroupKind {
    And,
    Or,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedPrViewMatches {
    pub pull_requests: Vec<PullRequestRecord>,
    pub repositories: Vec<SavedPrViewRepository>,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedPrViewRepository {
    pub remote_id: String,
    pub full_path: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SavedPrViewMatchCount {
    pub matched: i64,
    pub truncated: bool,
}

pub(crate) struct PrQueryRepository;

impl PrQueryRepository {
    pub(crate) fn list_matching_scoped(
        conn: &mut SqliteConnection,
        scope: Option<&[RecordId]>,
        filter: &PrQuery,
    ) -> Result<SavedPrViewMatches> {
        filter.validated()?;
        if let Some(accounts) = scope {
            if accounts.is_empty() {
                return Ok(SavedPrViewMatches {
                    pull_requests: Vec::new(),
                    repositories: Vec::new(),
                    truncated: false,
                });
            }
        }
        let predicate = translate(filter)?;
        let limit = usize::try_from(PULL_REQUEST_LIST_LIMIT)
            .map_err(|_| Error::Validation { reason: PAGE_LIMIT_UNREPRESENTABLE.to_string() })?;
        let query_limit = PULL_REQUEST_LIST_LIMIT + 1;
        let mut query = pull_request_dsl::pull_request
            .inner_join(provider_repository_dsl::provider_repository)
            .filter(predicate)
            .into_boxed();

        if let Some(accounts) = scope {
            let account_ids: Vec<&str> = accounts.iter().map(RecordId::as_str).collect();
            query = query.filter(provider_repository_dsl::provider_account_id.eq_any(account_ids));
        }

        let mut rows: Vec<(DbPullRequest, String, String)> = query
            .select((
                DbPullRequest::as_select(),
                provider_repository_dsl::remote_repository_id,
                provider_repository_dsl::full_path,
            ))
            .order(pull_request_dsl::number.desc())
            .then_order_by(pull_request_dsl::id.desc())
            .limit(query_limit)
            .load(conn)
            .map_err(|error| map_backend_error(LIST_OPERATION, PULL_REQUEST_TABLE, error))?;

        let truncated = rows.len() > limit;
        if truncated {
            rows.truncate(limit);
        }

        let mut pull_requests = Vec::with_capacity(rows.len());
        let mut repositories = Vec::with_capacity(rows.len());
        for (row, remote_id, full_path) in rows {
            pull_requests.push(row.into_record()?);
            repositories.push(SavedPrViewRepository { remote_id, full_path });
        }

        Ok(SavedPrViewMatches { pull_requests, repositories, truncated })
    }

    pub(crate) fn count_matching_scoped(
        conn: &mut SqliteConnection,
        scope: Option<&[RecordId]>,
        filter: &PrQuery,
    ) -> Result<SavedPrViewMatchCount> {
        let matches = Self::list_matching_scoped(conn, scope, filter)?;
        let matched = i64::try_from(matches.pull_requests.len())
            .map_err(|_| Error::Validation { reason: PAGE_LIMIT_UNREPRESENTABLE.to_string() })?;
        Ok(SavedPrViewMatchCount { matched, truncated: matches.truncated })
    }
}

pub(crate) fn translate(query: &PrQuery) -> Result<FilterPredicate> {
    translate_polarity(query, true)
}

fn translate_polarity(query: &PrQuery, positive: bool) -> Result<FilterPredicate> {
    match query {
        PrQuery::And(children) => {
            combine(children, if positive { GroupKind::And } else { GroupKind::Or }, positive)
        }
        PrQuery::Or(children) => {
            combine(children, if positive { GroupKind::Or } else { GroupKind::And }, positive)
        }
        PrQuery::Not(inner) => translate_polarity(inner, !positive),
        PrQuery::Author(name) => {
            let matched = if positive {
                Box::new(pull_request_dsl::author.eq(name.clone()).assume_not_null())
                    as FilterPredicate
            } else {
                Box::new(pull_request_dsl::author.ne(name.clone()).assume_not_null())
                    as FilterPredicate
            };
            let predicate = pull_request_dsl::author.is_not_null().and(matched);
            Ok(Box::new(predicate))
        }
        PrQuery::State(state) => {
            let stored = stored_pull_request_state(state);
            let predicate = pull_request_dsl::state.eq(stored);
            Ok(polarity(Box::new(predicate), positive))
        }
        PrQuery::Label(label) => {
            let needle = label_needle(label)?;
            let contains = if positive {
                Box::new(instr(pull_request_dsl::labels_json.assume_not_null(), needle).gt(0))
                    as FilterPredicate
            } else {
                Box::new(instr(pull_request_dsl::labels_json.assume_not_null(), needle).eq(0))
                    as FilterPredicate
            };
            let predicate = pull_request_dsl::labels_json.is_not_null().and(contains);
            Ok(Box::new(predicate))
        }
        PrQuery::RepoPattern(text) => {
            let needle = text.clone();
            let predicate = instr(provider_repository_dsl::display_name, needle).gt(0);
            Ok(polarity(Box::new(predicate), positive))
        }
        PrQuery::RepoIdEquals(text) => {
            let predicate = provider_repository_dsl::id.eq(text.clone());
            Ok(polarity(Box::new(predicate), positive))
        }
        PrQuery::TitleContains(text) => {
            let needle = text.clone();
            let predicate = instr(pull_request_dsl::title, needle).gt(0);
            Ok(polarity(Box::new(predicate), positive))
        }
        PrQuery::HeadOidEquals(text) => {
            let predicate = pull_request_dsl::head_oid.eq(text.clone());
            Ok(polarity(Box::new(predicate), positive))
        }
        PrQuery::ReviewRequested(login) => {
            if login == CURRENT_ACCOUNT_IDENTITY {
                return Ok(polarity(
                    Box::new(diesel::dsl::sql::<Bool>(REVIEW_REQUESTED_ME_SQL)),
                    positive,
                ));
            }
            // see NGG-339: the request must still be outstanding, or an
            // answered review keeps reading as work the reviewer has yet to do.
            let outstanding = || {
                pull_request_reviewer_dsl::review_state
                    .eq(PullRequestReviewerState::Requested)
                    .or(pull_request_reviewer_dsl::review_state
                        .eq(PullRequestReviewerState::Pending))
            };
            let requested_of = pull_request_reviewer_dsl::pull_request_reviewer
                .filter(pull_request_reviewer_dsl::reviewer_login.eq(fold_login(login)))
                .filter(pull_request_reviewer_dsl::reviewer_kind.eq(PullRequestReviewerKind::User))
                .filter(outstanding())
                .select(pull_request_reviewer_dsl::pull_request_id);
            // see NGG-359
            let requested_of_team = pull_request_reviewer_dsl::pull_request_reviewer
                .inner_join(
                    provider_account_team_dsl::provider_account_team
                        .on(provider_account_team_dsl::team_slug
                            .eq(pull_request_reviewer_dsl::reviewer_login)),
                )
                .filter(pull_request_reviewer_dsl::reviewer_kind.eq(PullRequestReviewerKind::Team))
                .filter(outstanding())
                .filter(
                    provider_account_team_dsl::provider_account_id
                        .eq(provider_repository_dsl::provider_account_id),
                )
                .filter(
                    instr(
                        ascii_lower(provider_repository_dsl::full_path),
                        provider_account_team_dsl::organization_login.concat(FULL_PATH_SEPARATOR),
                    )
                    .eq(FULL_PATH_PREFIX_POSITION),
                )
                .select(pull_request_reviewer_dsl::pull_request_id);
            let accounts_signed_in_as = provider_account_dsl::provider_account
                .filter(provider_account_dsl::login.eq(fold_login(login)))
                .select(provider_account_dsl::id);
            let team_predicate = pull_request_dsl::id
                .eq_any(requested_of_team)
                .and(provider_repository_dsl::provider_account_id.eq_any(accounts_signed_in_as));
            let predicate = pull_request_dsl::id.eq_any(requested_of).or(team_predicate);
            Ok(polarity(Box::new(predicate), positive))
        }
        PrQuery::Assignee(login) => {
            if login == CURRENT_ACCOUNT_IDENTITY {
                let predicate =
                    polarity(Box::new(diesel::dsl::sql::<Bool>(ASSIGNED_TO_ME_SQL)), positive);
                return Ok(Box::new(pull_request_dsl::assignees_json.is_not_null().and(predicate)));
            }
            let needle = label_needle(&fold_login(login))?;
            let matched = if positive {
                Box::new(
                    instr(ascii_lower(pull_request_dsl::assignees_json.assume_not_null()), needle)
                        .gt(0),
                ) as FilterPredicate
            } else {
                Box::new(
                    instr(ascii_lower(pull_request_dsl::assignees_json.assume_not_null()), needle)
                        .eq(0),
                ) as FilterPredicate
            };
            Ok(Box::new(pull_request_dsl::assignees_json.is_not_null().and(matched)))
        }
        PrQuery::CiStatus(status) => {
            let matched = if positive {
                Box::new(
                    pull_request_dsl::ci_status.eq(status.to_ascii_lowercase()).assume_not_null(),
                ) as FilterPredicate
            } else {
                Box::new(
                    pull_request_dsl::ci_status.ne(status.to_ascii_lowercase()).assume_not_null(),
                ) as FilterPredicate
            };
            Ok(Box::new(pull_request_dsl::ci_status.is_not_null().and(matched)))
        }
        PrQuery::HasConflict(value) => {
            let matched = pull_request_dsl::has_conflict
                .eq(if positive { *value } else { !*value })
                .assume_not_null();
            Ok(Box::new(pull_request_dsl::has_conflict.is_not_null().and(matched)))
        }
        PrQuery::IsStacked(value) => {
            let matched = pull_request_dsl::is_stacked
                .eq(if positive { *value } else { !*value })
                .assume_not_null();
            Ok(Box::new(pull_request_dsl::is_stacked.is_not_null().and(matched)))
        }
        PrQuery::StackedOnMyBranches(login) => {
            if login == CURRENT_ACCOUNT_IDENTITY {
                let predicate = polarity(
                    Box::new(diesel::dsl::sql::<Bool>(STACKED_ON_MY_BRANCHES_ME_SQL)),
                    positive,
                );
                return Ok(Box::new(pull_request_dsl::base_ref_name.is_not_null().and(predicate)));
            }
            let predicate = diesel::dsl::sql::<Bool>(STACKED_ON_MY_BRANCHES_SQL)
                .bind::<diesel::sql_types::Text, _>(fold_login(login));
            Ok(Box::new(
                pull_request_dsl::base_ref_name
                    .is_not_null()
                    .and(polarity(Box::new(predicate), positive)),
            ))
        }
    }
}

fn polarity(predicate: FilterPredicate, positive: bool) -> FilterPredicate {
    if positive {
        predicate
    } else {
        Box::new(not(predicate))
    }
}

fn combine(children: &[PrQuery], kind: GroupKind, positive: bool) -> Result<FilterPredicate> {
    let (first, rest) = children
        .split_first()
        .ok_or_else(|| Error::Validation { reason: PR_QUERY_EMPTY_GROUP.to_string() })?;
    let mut accumulated = translate_polarity(first, positive)?;
    for child in rest {
        let next = translate_polarity(child, positive)?;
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
