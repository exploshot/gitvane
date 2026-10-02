// see NGG-359
use diesel::dsl::count_star;
use diesel::prelude::*;
use shared_errors::{Error, Result};
use shared_types::ViewerTeams;

use crate::sql::db_models::{DbProviderAccountTeam, DbProviderAccountTeamRefresh};
use crate::sql::error::{SqlTransactionError, map_backend_error, unwrap_transaction};
use crate::sql::schema::provider_account_team::dsl as team_dsl;
use crate::sql::schema::provider_account_team_refresh::dsl as refresh_dsl;
use crate::sql::tables::{PROVIDER_ACCOUNT_TEAM_REFRESH_TABLE, PROVIDER_ACCOUNT_TEAM_TABLE};
use crate::sql::types::RecordId;

const REPLACE_PROVIDER_ACCOUNT_TEAMS_OPERATION: &str = "provider_account_team_replace";
const REPLACE_PROVIDER_ACCOUNT_TEAMS_IF_NEWER_OPERATION: &str =
    "provider_account_team_replace_if_newer";
const CLEAR_PROVIDER_ACCOUNT_TEAMS_IF_REFRESH_MATCHES_OPERATION: &str =
    "provider_account_team_clear_if_refresh_matches";
const FIND_PROVIDER_ACCOUNT_TEAM_REFRESH_OPERATION: &str = "provider_account_team_refresh_find";

const TEAM_COUNT_UNREPRESENTABLE: &str = "stored viewer team count is unrepresentable as usize";
const RESERVED_TEAM_REFRESH_TIMESTAMP: &str = "viewer team refresh timestamp is reserved";
pub const UNAVAILABLE_TEAM_REFRESH_TIMESTAMP: i64 = i64::MAX;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProviderAccountTeamRefresh {
    pub refreshed_at: i64,
    pub teams: usize,
}

pub fn replace_provider_account_teams(
    connection: &mut SqliteConnection,
    provider_account_id: &RecordId,
    teams: &ViewerTeams,
    refreshed_at: i64,
) -> Result<()> {
    if refreshed_at == UNAVAILABLE_TEAM_REFRESH_TIMESTAMP {
        return Err(Error::Validation { reason: RESERVED_TEAM_REFRESH_TIMESTAMP.to_string() });
    }
    let rows: Vec<DbProviderAccountTeam> = teams
        .iter()
        .map(|team| DbProviderAccountTeam {
            provider_account_id: provider_account_id.clone(),
            organization_login: team.organization_login().to_string(),
            team_slug: team.team_slug().to_string(),
        })
        .collect();
    let refresh = DbProviderAccountTeamRefresh {
        provider_account_id: provider_account_id.clone(),
        refreshed_at,
    };
    unwrap_transaction(
        REPLACE_PROVIDER_ACCOUNT_TEAMS_OPERATION,
        PROVIDER_ACCOUNT_TEAM_TABLE,
        connection.transaction::<(), SqlTransactionError, _>(|conn| {
            let backend = |table: &'static str| {
                move |error: diesel::result::Error| {
                    map_backend_error(REPLACE_PROVIDER_ACCOUNT_TEAMS_OPERATION, table, error)
                }
            };
            diesel::delete(
                team_dsl::provider_account_team
                    .filter(team_dsl::provider_account_id.eq(provider_account_id)),
            )
            .execute(conn)
            .map_err(backend(PROVIDER_ACCOUNT_TEAM_TABLE))?;
            if !rows.is_empty() {
                diesel::insert_into(team_dsl::provider_account_team)
                    .values(&rows)
                    .execute(conn)
                    .map_err(backend(PROVIDER_ACCOUNT_TEAM_TABLE))?;
            }
            diesel::delete(
                refresh_dsl::provider_account_team_refresh
                    .filter(refresh_dsl::provider_account_id.eq(provider_account_id)),
            )
            .execute(conn)
            .map_err(backend(PROVIDER_ACCOUNT_TEAM_REFRESH_TABLE))?;
            diesel::insert_into(refresh_dsl::provider_account_team_refresh)
                .values(&refresh)
                .execute(conn)
                .map_err(backend(PROVIDER_ACCOUNT_TEAM_REFRESH_TABLE))?;
            Ok(())
        }),
    )
}

pub fn replace_provider_account_teams_if_newer(
    connection: &mut SqliteConnection,
    provider_account_id: &RecordId,
    teams: &ViewerTeams,
    refreshed_at: i64,
) -> Result<bool> {
    unwrap_transaction(
        REPLACE_PROVIDER_ACCOUNT_TEAMS_IF_NEWER_OPERATION,
        PROVIDER_ACCOUNT_TEAM_REFRESH_TABLE,
        connection.transaction::<bool, SqlTransactionError, _>(|conn| {
            let current: Option<i64> = refresh_dsl::provider_account_team_refresh
                .filter(refresh_dsl::provider_account_id.eq(provider_account_id))
                .select(refresh_dsl::refreshed_at)
                .first(conn)
                .optional()
                .map_err(|error| {
                    map_backend_error(
                        REPLACE_PROVIDER_ACCOUNT_TEAMS_IF_NEWER_OPERATION,
                        PROVIDER_ACCOUNT_TEAM_REFRESH_TABLE,
                        error,
                    )
                })?;
            if current.is_some_and(|current| {
                current != UNAVAILABLE_TEAM_REFRESH_TIMESTAMP && current >= refreshed_at
            }) {
                return Ok(false);
            }
            replace_provider_account_teams(conn, provider_account_id, teams, refreshed_at)?;
            Ok(true)
        }),
    )
}

pub fn clear_provider_account_teams_if_refresh_matches(
    connection: &mut SqliteConnection,
    provider_account_id: &RecordId,
    refreshed_at: i64,
) -> Result<()> {
    unwrap_transaction(
        CLEAR_PROVIDER_ACCOUNT_TEAMS_IF_REFRESH_MATCHES_OPERATION,
        PROVIDER_ACCOUNT_TEAM_TABLE,
        connection.transaction::<(), SqlTransactionError, _>(|conn| {
            let current: Option<i64> = refresh_dsl::provider_account_team_refresh
                .filter(refresh_dsl::provider_account_id.eq(provider_account_id))
                .select(refresh_dsl::refreshed_at)
                .first(conn)
                .optional()
                .map_err(|error| {
                    map_backend_error(
                        CLEAR_PROVIDER_ACCOUNT_TEAMS_IF_REFRESH_MATCHES_OPERATION,
                        PROVIDER_ACCOUNT_TEAM_REFRESH_TABLE,
                        error,
                    )
                })?;
            if current == Some(refreshed_at) {
                diesel::delete(
                    team_dsl::provider_account_team
                        .filter(team_dsl::provider_account_id.eq(provider_account_id)),
                )
                .execute(conn)
                .map_err(|error| {
                    map_backend_error(
                        CLEAR_PROVIDER_ACCOUNT_TEAMS_IF_REFRESH_MATCHES_OPERATION,
                        PROVIDER_ACCOUNT_TEAM_TABLE,
                        error,
                    )
                })?;
                diesel::update(
                    refresh_dsl::provider_account_team_refresh
                        .filter(refresh_dsl::provider_account_id.eq(provider_account_id)),
                )
                .set(refresh_dsl::refreshed_at.eq(UNAVAILABLE_TEAM_REFRESH_TIMESTAMP))
                .execute(conn)
                .map_err(|error| {
                    map_backend_error(
                        CLEAR_PROVIDER_ACCOUNT_TEAMS_IF_REFRESH_MATCHES_OPERATION,
                        PROVIDER_ACCOUNT_TEAM_REFRESH_TABLE,
                        error,
                    )
                })?;
            }
            Ok(())
        }),
    )
}

pub fn find_provider_account_team_refresh(
    connection: &mut SqliteConnection,
    provider_account_id: &RecordId,
) -> Result<Option<ProviderAccountTeamRefresh>> {
    let backend = |table: &'static str, error: diesel::result::Error| {
        map_backend_error(FIND_PROVIDER_ACCOUNT_TEAM_REFRESH_OPERATION, table, error)
    };
    let refreshed_at: Option<i64> = refresh_dsl::provider_account_team_refresh
        .filter(refresh_dsl::provider_account_id.eq(provider_account_id))
        .select(refresh_dsl::refreshed_at)
        .first(connection)
        .optional()
        .map_err(|error| backend(PROVIDER_ACCOUNT_TEAM_REFRESH_TABLE, error))?;
    let Some(refreshed_at) = refreshed_at else {
        return Ok(None);
    };
    let stored: i64 = team_dsl::provider_account_team
        .filter(team_dsl::provider_account_id.eq(provider_account_id))
        .select(count_star())
        .get_result(connection)
        .map_err(|error| backend(PROVIDER_ACCOUNT_TEAM_TABLE, error))?;
    let teams = usize::try_from(stored)
        .map_err(|_| Error::Validation { reason: TEAM_COUNT_UNREPRESENTABLE.to_string() })?;
    Ok(Some(ProviderAccountTeamRefresh { refreshed_at, teams }))
}
