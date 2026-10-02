use diesel::prelude::*;
use shared_errors::{Error, Result};
use shared_types::{
    LocalCommitOid, LocalPullRequestId, LocalPullRequestRecord, LocalPullRequestRevisionOid,
    LocalPullRequestState, LocalRepositoryIdentity,
};

use crate::sql::error::map_backend_error;
use crate::sql::limits::LOCAL_PULL_REQUEST_PROJECTION_LIST_LIMIT;
use crate::sql::records::LocalPullRequestProjectionRecord;
use crate::sql::tables::LOCAL_PULL_REQUEST_PROJECTION_TABLE;

const UPSERT_OPERATION: &str = "local_pull_request_projection_upsert";
const GET_OPERATION: &str = "local_pull_request_projection_get";
const LIST_OPERATION: &str = "local_pull_request_projection_list";
const DELETE_OPERATION: &str = "local_pull_request_projection_delete";
const INVALID_STATE: &str = "local pull request projection has an invalid state";
const UNREPRESENTABLE_REVISION: &str = "local pull request revision is unrepresentable in SQLite";

#[derive(Queryable, Selectable)]
#[diesel(table_name = crate::sql::schema::local_pull_request_projection)]
#[diesel(check_for_backend(diesel::sqlite::Sqlite))]
struct DbLocalPullRequestProjection {
    generation: i64,
    repository_identity: String,
    local_pull_request_id: String,
    title: String,
    state: String,
    base_oid: String,
    head_oid: String,
    revision: i64,
    revision_oid: String,
    projected_at: i64,
}

#[derive(Insertable)]
#[diesel(table_name = crate::sql::schema::local_pull_request_projection)]
struct DbNewLocalPullRequestProjection<'a> {
    repository_identity: &'a str,
    local_pull_request_id: &'a str,
    title: &'a str,
    state: &'static str,
    base_oid: &'a str,
    head_oid: &'a str,
    revision: i64,
    revision_oid: &'a str,
    projected_at: i64,
}

pub(crate) struct LocalPullRequestProjectionRepository;

impl LocalPullRequestProjectionRepository {
    pub(crate) fn upsert(
        connection: &mut SqliteConnection,
        projection: &LocalPullRequestProjectionRecord,
    ) -> Result<()> {
        use crate::sql::schema::local_pull_request_projection::dsl;

        let row = DbNewLocalPullRequestProjection::from_projection(projection)?;
        diesel::delete(
            dsl::local_pull_request_projection
                .filter(dsl::repository_identity.eq(row.repository_identity))
                .filter(dsl::local_pull_request_id.eq(row.local_pull_request_id)),
        )
        .execute(connection)
        .map_err(|error| {
            map_backend_error(UPSERT_OPERATION, LOCAL_PULL_REQUEST_PROJECTION_TABLE, error)
        })?;
        diesel::insert_into(dsl::local_pull_request_projection)
            .values(&row)
            .execute(connection)
            .map_err(|error| {
                map_backend_error(UPSERT_OPERATION, LOCAL_PULL_REQUEST_PROJECTION_TABLE, error)
            })?;
        Ok(())
    }

    pub(crate) fn upsert_if_unchanged(
        connection: &mut SqliteConnection,
        projection: &LocalPullRequestProjectionRecord,
        expected: Option<&LocalPullRequestProjectionRecord>,
    ) -> Result<bool> {
        let current =
            Self::get(connection, &projection.record.repository_identity, &projection.record.id)?;
        if current.as_ref() != expected {
            return Ok(false);
        }
        Self::upsert(connection, projection)?;
        Ok(true)
    }

    pub(crate) fn get(
        connection: &mut SqliteConnection,
        repository_identity: &LocalRepositoryIdentity,
        id: &LocalPullRequestId,
    ) -> Result<Option<LocalPullRequestProjectionRecord>> {
        use crate::sql::schema::local_pull_request_projection::dsl;

        let row: Option<DbLocalPullRequestProjection> = dsl::local_pull_request_projection
            .filter(dsl::repository_identity.eq(repository_identity.as_str()))
            .filter(dsl::local_pull_request_id.eq(id.as_str()))
            .select(DbLocalPullRequestProjection::as_select())
            .first(connection)
            .optional()
            .map_err(|error| {
                map_backend_error(GET_OPERATION, LOCAL_PULL_REQUEST_PROJECTION_TABLE, error)
            })?;
        row.map(DbLocalPullRequestProjection::into_projection).transpose()
    }

    pub(crate) fn list(
        connection: &mut SqliteConnection,
        repository_identity: &LocalRepositoryIdentity,
    ) -> Result<Vec<LocalPullRequestProjectionRecord>> {
        use crate::sql::schema::local_pull_request_projection::dsl;

        let rows: Vec<DbLocalPullRequestProjection> = dsl::local_pull_request_projection
            .filter(dsl::repository_identity.eq(repository_identity.as_str()))
            .order(dsl::local_pull_request_id.asc())
            .limit(LOCAL_PULL_REQUEST_PROJECTION_LIST_LIMIT)
            .select(DbLocalPullRequestProjection::as_select())
            .load(connection)
            .map_err(|error| {
                map_backend_error(LIST_OPERATION, LOCAL_PULL_REQUEST_PROJECTION_TABLE, error)
            })?;
        rows.into_iter().map(DbLocalPullRequestProjection::into_projection).collect()
    }

    pub(crate) fn delete(
        connection: &mut SqliteConnection,
        repository_identity: &LocalRepositoryIdentity,
        id: &LocalPullRequestId,
    ) -> Result<bool> {
        use crate::sql::schema::local_pull_request_projection::dsl;

        let deleted = diesel::delete(
            dsl::local_pull_request_projection
                .filter(dsl::repository_identity.eq(repository_identity.as_str()))
                .filter(dsl::local_pull_request_id.eq(id.as_str())),
        )
        .execute(connection)
        .map_err(|error| {
            map_backend_error(DELETE_OPERATION, LOCAL_PULL_REQUEST_PROJECTION_TABLE, error)
        })?;
        Ok(deleted > 0)
    }

    pub(crate) fn delete_if_unchanged(
        connection: &mut SqliteConnection,
        projection: &LocalPullRequestProjectionRecord,
    ) -> Result<bool> {
        use crate::sql::schema::local_pull_request_projection::dsl;

        let row = DbNewLocalPullRequestProjection::from_projection(projection)?;
        let generation = projection.generation.ok_or_else(|| Error::Validation {
            reason: "local pull request projection snapshot has no generation".to_owned(),
        })?;
        let deleted = diesel::delete(
            dsl::local_pull_request_projection
                .filter(dsl::generation.eq(generation))
                .filter(dsl::repository_identity.eq(row.repository_identity))
                .filter(dsl::local_pull_request_id.eq(row.local_pull_request_id))
                .filter(dsl::title.eq(row.title))
                .filter(dsl::state.eq(row.state))
                .filter(dsl::base_oid.eq(row.base_oid))
                .filter(dsl::head_oid.eq(row.head_oid))
                .filter(dsl::revision.eq(row.revision))
                .filter(dsl::revision_oid.eq(row.revision_oid))
                .filter(dsl::projected_at.eq(row.projected_at)),
        )
        .execute(connection)
        .map_err(|error| {
            map_backend_error(DELETE_OPERATION, LOCAL_PULL_REQUEST_PROJECTION_TABLE, error)
        })?;
        Ok(deleted > 0)
    }
}

impl DbLocalPullRequestProjection {
    fn into_projection(self) -> Result<LocalPullRequestProjectionRecord> {
        let revision = u64::try_from(self.revision)
            .map_err(|_| Error::Validation { reason: UNREPRESENTABLE_REVISION.to_string() })?;
        let state = match self.state.as_str() {
            "open" => LocalPullRequestState::Open,
            "closed" => LocalPullRequestState::Closed,
            _ => return Err(Error::Validation { reason: INVALID_STATE.to_string() }),
        };
        Ok(LocalPullRequestProjectionRecord {
            record: LocalPullRequestRecord {
                repository_identity: LocalRepositoryIdentity::new(self.repository_identity),
                id: LocalPullRequestId::new(self.local_pull_request_id),
                title: self.title,
                state,
                base_oid: LocalCommitOid::new(self.base_oid),
                head_oid: LocalCommitOid::new(self.head_oid),
                revision,
                revision_oid: LocalPullRequestRevisionOid::new(self.revision_oid),
            },
            projected_at: self.projected_at,
            generation: Some(self.generation),
        })
    }
}

impl<'a> DbNewLocalPullRequestProjection<'a> {
    fn from_projection(projection: &'a LocalPullRequestProjectionRecord) -> Result<Self> {
        let revision = i64::try_from(projection.record.revision)
            .map_err(|_| Error::Validation { reason: UNREPRESENTABLE_REVISION.to_string() })?;
        Ok(Self {
            repository_identity: projection.record.repository_identity.as_str(),
            local_pull_request_id: projection.record.id.as_str(),
            title: &projection.record.title,
            state: match &projection.record.state {
                LocalPullRequestState::Open => "open",
                LocalPullRequestState::Closed => "closed",
            },
            base_oid: projection.record.base_oid.as_str(),
            head_oid: projection.record.head_oid.as_str(),
            revision,
            revision_oid: projection.record.revision_oid.as_str(),
            projected_at: projection.projected_at,
        })
    }
}
