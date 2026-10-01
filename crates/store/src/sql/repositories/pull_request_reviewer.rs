use diesel::prelude::*;
use diesel::sql_types::Text;
use shared_errors::Result;

use crate::sql::db_models::{DbNewPullRequestReviewer, DbPullRequestReviewer};
use crate::sql::error::map_backend_error;
use crate::sql::limits::PULL_REQUEST_REVIEWER_LIST_LIMIT;
use crate::sql::records::{validate_reviewers, PullRequestReviewer};
use crate::sql::tables::PULL_REQUEST_REVIEWER_TABLE;
use crate::sql::types::RecordId;

const REPLACE_OPERATION: &str = "pull_request_reviewer_replace";
const LIST_OPERATION: &str = "pull_request_reviewer_list";
const MAX_REVIEWER_INSERT_ROWS: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReviewerReplacement {
    pub removed: usize,
    pub inserted: usize,
}

pub(crate) struct PullRequestReviewerRepository;

impl PullRequestReviewerRepository {
    pub(crate) fn replace_for_page(
        conn: &mut SqliteConnection,
        replacements: &[(RecordId, &[PullRequestReviewer])],
    ) -> Result<ReviewerReplacement> {
        use crate::sql::schema::pull_request_reviewer::dsl as reviewer_dsl;

        if replacements.is_empty() {
            return Ok(ReviewerReplacement { removed: 0, inserted: 0 });
        }

        let mut rows = Vec::new();
        for (id, reviewers) in replacements {
            validate_reviewers(reviewers)?;
            rows.extend(
                reviewers
                    .iter()
                    .map(|reviewer| DbNewPullRequestReviewer::from_record(id, reviewer)),
            );
        }

        let ids: Vec<&RecordId> = replacements.iter().map(|(id, _)| id).collect();
        let removed = diesel::delete(
            reviewer_dsl::pull_request_reviewer.filter(reviewer_dsl::pull_request_id.eq_any(ids)),
        )
        .execute(conn)
        .map_err(|error| {
            map_backend_error(REPLACE_OPERATION, PULL_REQUEST_REVIEWER_TABLE, error)
        })?;

        let mut inserted = 0;
        for chunk in rows.chunks(MAX_REVIEWER_INSERT_ROWS) {
            let mut query = diesel::sql_query(
                "INSERT INTO pull_request_reviewer (pull_request_id, reviewer_kind, reviewer_login, review_state) VALUES ",
            )
            .into_boxed::<diesel::sqlite::Sqlite>();
            for (index, row) in chunk.iter().enumerate() {
                if index > 0 {
                    query = query.sql(", ");
                }
                query = query
                    .sql("(?, ?, ?, ?)")
                    .bind::<Text, _>(row.pull_request_id.as_str())
                    .bind::<Text, _>(row.reviewer_kind.as_str())
                    .bind::<Text, _>(row.reviewer_login.as_str())
                    .bind::<Text, _>(row.review_state.as_str());
            }
            inserted += query.execute(conn).map_err(|error| {
                map_backend_error(REPLACE_OPERATION, PULL_REQUEST_REVIEWER_TABLE, error)
            })?;
        }
        Ok(ReviewerReplacement { removed, inserted })
    }

    pub(crate) fn replace_for_pull_request(
        conn: &mut SqliteConnection,
        pull_request_id: &RecordId,
        reviewers: &[PullRequestReviewer],
    ) -> Result<ReviewerReplacement> {
        use crate::sql::schema::pull_request_reviewer::dsl as reviewer_dsl;

        validate_reviewers(reviewers)?;
        let removed = diesel::delete(
            reviewer_dsl::pull_request_reviewer
                .filter(reviewer_dsl::pull_request_id.eq(pull_request_id)),
        )
        .execute(conn)
        .map_err(|error| {
            map_backend_error(REPLACE_OPERATION, PULL_REQUEST_REVIEWER_TABLE, error)
        })?;

        if reviewers.is_empty() {
            return Ok(ReviewerReplacement { removed, inserted: 0 });
        }

        let rows: Vec<DbNewPullRequestReviewer> = reviewers
            .iter()
            .map(|reviewer| DbNewPullRequestReviewer::from_record(pull_request_id, reviewer))
            .collect();
        let inserted = diesel::insert_into(reviewer_dsl::pull_request_reviewer)
            .values(rows)
            .execute(conn)
            .map_err(|error| {
                map_backend_error(REPLACE_OPERATION, PULL_REQUEST_REVIEWER_TABLE, error)
            })?;
        Ok(ReviewerReplacement { removed, inserted })
    }

    pub(crate) fn list_for_pull_request(
        conn: &mut SqliteConnection,
        pull_request_id: &RecordId,
    ) -> Result<Vec<PullRequestReviewer>> {
        use crate::sql::schema::pull_request_reviewer::dsl as reviewer_dsl;

        let rows: Vec<DbPullRequestReviewer> = reviewer_dsl::pull_request_reviewer
            .filter(reviewer_dsl::pull_request_id.eq(pull_request_id))
            .select(DbPullRequestReviewer::as_select())
            .order((reviewer_dsl::reviewer_kind.asc(), reviewer_dsl::reviewer_login.asc()))
            .limit(PULL_REQUEST_REVIEWER_LIST_LIMIT)
            .load(conn)
            .map_err(|error| {
                map_backend_error(LIST_OPERATION, PULL_REQUEST_REVIEWER_TABLE, error)
            })?;
        rows.into_iter().map(DbPullRequestReviewer::into_record).collect()
    }
}
