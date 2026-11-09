use std::collections::BTreeMap;

use diesel::dsl::{InnerJoinQuerySource, exists, not};
use diesel::expression::BoxableExpression;
use diesel::prelude::*;
use diesel::sql_types::{Bool, Nullable, Text};
use diesel::sqlite::Sqlite;
use shared_errors::{Error, Result};
use shared_types::{PR_QUERY_EMPTY_GROUP, PrQuery};

use crate::sql::db_models::DbPullRequest;
use crate::sql::error::map_backend_error;
use crate::sql::filter::stored_pull_request_state;
use crate::sql::limits::PULL_REQUEST_LIST_LIMIT;
use crate::sql::presets::CURRENT_ACCOUNT_IDENTITY;
use crate::sql::records::{PullRequestRecord, fold_login};
use crate::sql::schema::provider_account::dsl as provider_account_dsl;
use crate::sql::schema::provider_account_team::dsl as provider_account_team_dsl;
use crate::sql::schema::provider_repository::dsl as provider_repository_dsl;
use crate::sql::schema::pull_request::dsl as pull_request_dsl;
use crate::sql::schema::pull_request_reviewer::dsl as pull_request_reviewer_dsl;
use crate::sql::schema::repository::dsl as repository_dsl;
use crate::sql::schema::repository_provider_link::dsl as repository_provider_link_dsl;
use crate::sql::tables::PULL_REQUEST_TABLE;
use crate::sql::types::{PullRequestReviewerKind, PullRequestReviewerState, RecordId};

const LIST_OPERATION: &str = "pull_request_filter_list";
const LABEL_ENCODE_FAILURE: &str = "pull request label filter could not be encoded";
const PAGE_LIMIT_UNREPRESENTABLE: &str = "pull request list limit is unrepresentable as usize";
const FULL_PATH_SEPARATOR: &str = "/";
const FULL_PATH_PREFIX_POSITION: i32 = 1;
const OPEN_STATE: &str = "open";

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

diesel::define_sql_function! {
    fn json_quote(value: Nullable<Text>) -> Text;
}

pub(crate) type FilterSource = InnerJoinQuerySource<
    crate::sql::schema::pull_request::table,
    crate::sql::schema::provider_repository::table,
>;
pub(crate) type FilterPredicate = Box<dyn BoxableExpression<FilterSource, Sqlite, SqlType = Bool>>;

pub type StackBranchIndex = BTreeMap<String, Vec<String>>;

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
        stacks: &StackBranchIndex,
    ) -> Result<SavedPrViewMatches> {
        filter.validated()?;
        if let Some(accounts) = scope
            && accounts.is_empty()
        {
            return Ok(SavedPrViewMatches {
                pull_requests: Vec::new(),
                repositories: Vec::new(),
                truncated: false,
            });
        }
        let predicate = translate(filter, stacks)?;
        let limit = usize::try_from(PULL_REQUEST_LIST_LIMIT)
            .map_err(|_| Error::Validation { reason: PAGE_LIMIT_UNREPRESENTABLE.to_string() })?;
        let query_limit = PULL_REQUEST_LIST_LIMIT + 1;
        let mut query = pull_request_dsl::pull_request
            .inner_join(provider_repository_dsl::provider_repository)
            .filter(super::provider_repository::active_provider_repository())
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
        stacks: &StackBranchIndex,
    ) -> Result<SavedPrViewMatchCount> {
        let matches = Self::list_matching_scoped(conn, scope, filter, stacks)?;
        let matched = i64::try_from(matches.pull_requests.len())
            .map_err(|_| Error::Validation { reason: PAGE_LIMIT_UNREPRESENTABLE.to_string() })?;
        Ok(SavedPrViewMatchCount { matched, truncated: matches.truncated })
    }
}

pub(crate) fn translate(query: &PrQuery, stacks: &StackBranchIndex) -> Result<FilterPredicate> {
    translate_polarity(query, true, stacks)
}

fn translate_polarity(
    query: &PrQuery,
    positive: bool,
    stacks: &StackBranchIndex,
) -> Result<FilterPredicate> {
    match query {
        PrQuery::And(children) => combine(
            children,
            if positive { GroupKind::And } else { GroupKind::Or },
            positive,
            stacks,
        ),
        PrQuery::Or(children) => combine(
            children,
            if positive { GroupKind::Or } else { GroupKind::And },
            positive,
            stacks,
        ),
        PrQuery::Not(inner) => translate_polarity(inner, !positive, stacks),
        PrQuery::Author(name) => {
            let matched = Box::new(pull_request_dsl::author.eq(name.clone()).assume_not_null());
            let missing = Box::new(pull_request_dsl::author.is_null());
            Ok(two_valued_nullable(matched, missing, positive))
        }
        PrQuery::State(state) => {
            let stored = stored_pull_request_state(state);
            let predicate = pull_request_dsl::state.eq(stored);
            Ok(polarity(Box::new(predicate), positive))
        }
        PrQuery::Label(label) => {
            let needle = label_needle(label)?;
            let matched =
                Box::new(instr(pull_request_dsl::labels_json.assume_not_null(), needle).gt(0));
            let missing = Box::new(pull_request_dsl::labels_json.is_null());
            Ok(two_valued_nullable(matched, missing, positive))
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
                let my_login = provider_account_dsl::provider_account
                    .filter(
                        provider_account_dsl::id.eq(provider_repository_dsl::provider_account_id),
                    )
                    .select(provider_account_dsl::login)
                    .single_value();
                let user_requests = pull_request_reviewer_dsl::pull_request_reviewer
                    .filter(
                        pull_request_reviewer_dsl::reviewer_kind.eq(PullRequestReviewerKind::User),
                    )
                    .filter(
                        pull_request_reviewer_dsl::review_state
                            .eq(PullRequestReviewerState::Requested)
                            .or(pull_request_reviewer_dsl::review_state
                                .eq(PullRequestReviewerState::Pending)),
                    )
                    .filter(pull_request_reviewer_dsl::reviewer_login.nullable().eq(my_login))
                    .select(pull_request_reviewer_dsl::pull_request_id);
                let team_requests = pull_request_reviewer_dsl::pull_request_reviewer
                    .inner_join(
                        provider_account_team_dsl::provider_account_team
                            .on(provider_account_team_dsl::team_slug
                                .eq(pull_request_reviewer_dsl::reviewer_login)),
                    )
                    .filter(
                        pull_request_reviewer_dsl::reviewer_kind.eq(PullRequestReviewerKind::Team),
                    )
                    .filter(
                        pull_request_reviewer_dsl::review_state
                            .eq(PullRequestReviewerState::Requested)
                            .or(pull_request_reviewer_dsl::review_state
                                .eq(PullRequestReviewerState::Pending)),
                    )
                    .filter(
                        provider_account_team_dsl::provider_account_id
                            .eq(provider_repository_dsl::provider_account_id),
                    )
                    .filter(
                        instr(
                            ascii_lower(provider_repository_dsl::full_path),
                            provider_account_team_dsl::organization_login
                                .concat(FULL_PATH_SEPARATOR),
                        )
                        .eq(FULL_PATH_PREFIX_POSITION),
                    )
                    .select(pull_request_reviewer_dsl::pull_request_id);
                return Ok(polarity(
                    Box::new(
                        pull_request_dsl::id
                            .eq_any(user_requests)
                            .or(pull_request_dsl::id.eq_any(team_requests)),
                    ),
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
                let my_login = provider_account_dsl::provider_account
                    .filter(
                        provider_account_dsl::id.eq(provider_repository_dsl::provider_account_id),
                    )
                    .select(provider_account_dsl::login)
                    .single_value();
                let matched = Box::new(
                    instr(
                        ascii_lower(pull_request_dsl::assignees_json.assume_not_null()),
                        json_quote(my_login),
                    )
                    .gt(0),
                );
                let missing = Box::new(pull_request_dsl::assignees_json.is_null());
                return Ok(three_valued_nullable(matched, missing, positive));
            }
            let needle = label_needle(&fold_login(login))?;
            let matched = Box::new(
                instr(ascii_lower(pull_request_dsl::assignees_json.assume_not_null()), needle)
                    .gt(0),
            );
            let missing = Box::new(pull_request_dsl::assignees_json.is_null());
            Ok(three_valued_nullable(matched, missing, positive))
        }
        PrQuery::CiStatus(status) => {
            let matched = Box::new(
                pull_request_dsl::ci_status.eq(status.to_ascii_lowercase()).assume_not_null(),
            );
            let missing = Box::new(pull_request_dsl::ci_status.is_null());
            Ok(three_valued_nullable(matched, missing, positive))
        }
        PrQuery::HasConflict(value) => {
            let matched = Box::new(pull_request_dsl::has_conflict.eq(*value).assume_not_null());
            let missing = Box::new(pull_request_dsl::has_conflict.is_null());
            Ok(three_valued_nullable(matched, missing, positive))
        }
        PrQuery::IsStacked(value) => {
            let matched = Box::new(pull_request_dsl::is_stacked.eq(*value).assume_not_null());
            let missing = Box::new(pull_request_dsl::is_stacked.is_null());
            Ok(three_valued_nullable(matched, missing, positive))
        }
        PrQuery::StackedOnMyBranches(login) => {
            if login == CURRENT_ACCOUNT_IDENTITY {
                let parent = diesel::alias!(crate::sql::schema::pull_request as parent);
                let my_login = provider_account_dsl::provider_account
                    .filter(
                        provider_account_dsl::id.eq(provider_repository_dsl::provider_account_id),
                    )
                    .select(provider_account_dsl::login)
                    .single_value();
                let parent_match = parent
                    .filter(
                        parent
                            .field(pull_request_dsl::provider_repository_id)
                            .eq(pull_request_dsl::provider_repository_id),
                    )
                    .filter(parent.field(pull_request_dsl::state).eq(OPEN_STATE))
                    .filter(
                        ascii_lower(parent.field(pull_request_dsl::author).assume_not_null())
                            .nullable()
                            .eq(my_login),
                    )
                    .filter(
                        parent
                            .field(pull_request_dsl::head_ref_name)
                            .eq(pull_request_dsl::base_ref_name),
                    )
                    .filter(parent.field(pull_request_dsl::id).ne(pull_request_dsl::id));
                let matched = Box::new(
                    pull_request_dsl::base_ref_name
                        .is_not_null()
                        .and(exists(parent_match).or(local_stack_match(stacks))),
                );
                let missing = Box::new(pull_request_dsl::base_ref_name.is_null());
                return Ok(three_valued_nullable(matched, missing, positive));
            }
            let parent = diesel::alias!(crate::sql::schema::pull_request as parent);
            let parent_match = parent
                .filter(
                    parent
                        .field(pull_request_dsl::provider_repository_id)
                        .eq(pull_request_dsl::provider_repository_id),
                )
                .filter(parent.field(pull_request_dsl::state).eq(OPEN_STATE))
                .filter(
                    ascii_lower(parent.field(pull_request_dsl::author).assume_not_null())
                        .eq(fold_login(login)),
                )
                .filter(
                    parent
                        .field(pull_request_dsl::head_ref_name)
                        .eq(pull_request_dsl::base_ref_name),
                )
                .filter(parent.field(pull_request_dsl::id).ne(pull_request_dsl::id));
            let matched =
                Box::new(pull_request_dsl::base_ref_name.is_not_null().and(exists(parent_match)));
            let missing = Box::new(pull_request_dsl::base_ref_name.is_null());
            Ok(three_valued_nullable(matched, missing, positive))
        }
    }
}

fn two_valued_nullable(
    matched: FilterPredicate,
    missing: FilterPredicate,
    positive: bool,
) -> FilterPredicate {
    if positive { Box::new(not(missing).and(matched)) } else { Box::new(missing.or(not(matched))) }
}

fn three_valued_nullable(
    matched: FilterPredicate,
    missing: FilterPredicate,
    positive: bool,
) -> FilterPredicate {
    Box::new(not(missing).and(polarity(matched, positive)))
}

fn polarity(predicate: FilterPredicate, positive: bool) -> FilterPredicate {
    if positive { predicate } else { Box::new(not(predicate)) }
}

fn combine(
    children: &[PrQuery],
    kind: GroupKind,
    positive: bool,
    stacks: &StackBranchIndex,
) -> Result<FilterPredicate> {
    let (first, rest) = children
        .split_first()
        .ok_or_else(|| Error::Validation { reason: PR_QUERY_EMPTY_GROUP.to_string() })?;
    let mut accumulated = translate_polarity(first, positive, stacks)?;
    for child in rest {
        let next = translate_polarity(child, positive, stacks)?;
        accumulated = match kind {
            GroupKind::And => Box::new(accumulated.and(next)),
            GroupKind::Or => Box::new(accumulated.or(next)),
        };
    }
    Ok(accumulated)
}

fn local_stack_match(stacks: &StackBranchIndex) -> FilterPredicate {
    let mut accumulated: FilterPredicate = Box::new(false.into_sql::<Bool>());
    for (identity, branches) in stacks {
        let linked =
            exists(
                repository_dsl::repository
                    .inner_join(repository_provider_link_dsl::repository_provider_link.on(
                        repository_provider_link_dsl::local_repository_id.eq(repository_dsl::id),
                    ))
                    .filter(repository_dsl::canonical_git_dir.eq(identity.clone()))
                    .filter(
                        repository_provider_link_dsl::provider_repository_id
                            .eq(pull_request_dsl::provider_repository_id),
                    ),
            );
        let on_branch = pull_request_dsl::base_ref_name.eq_any(branches.clone()).assume_not_null();
        accumulated = Box::new(accumulated.or(linked.and(on_branch)));
    }
    accumulated
}

fn label_needle(label: &str) -> Result<String> {
    serde_json::to_string(label)
        .map_err(|error| Error::Validation { reason: format!("{LABEL_ENCODE_FAILURE}: {error}") })
}
