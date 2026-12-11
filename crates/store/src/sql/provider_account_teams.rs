// see NGG-359
use shared_errors::{Error, Result};
use shared_types::{ViewerTeam, ViewerTeams};

use crate::durable_engine::DurableEngine;
use crate::engine::{
    PROVIDER_ACCOUNT_TEAM_REFRESHES, PROVIDER_ACCOUNT_TEAMS, RecordKey, Snapshot, WriteSet,
};
use crate::sql::repositories::provider_account;
use crate::sql::subjects::PROVIDER_ACCOUNT_TABLE;
use crate::sql::types::RecordId;

const FULL_PATH_SEPARATOR: char = '/';
const INVALID_TEAM_KEY: &str = "stored viewer team key is malformed";
const ACCOUNT_NOT_RECORDED: &str = "provider account for viewer teams is not recorded";

const RESERVED_TEAM_REFRESH_TIMESTAMP: &str = "viewer team refresh timestamp is reserved";
pub const UNAVAILABLE_TEAM_REFRESH_TIMESTAMP: i64 = i64::MAX;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProviderAccountTeamRefresh {
    pub refreshed_at: i64,
    pub teams: usize,
}

fn account_key(provider_account_id: &RecordId) -> RecordKey {
    RecordKey::new().text(provider_account_id.as_str())
}

fn team_key(
    provider_account_id: &RecordId,
    organization_login: &str,
    team_slug: &str,
) -> RecordKey {
    account_key(provider_account_id).text(organization_login).text(team_slug)
}

fn stage_replace(
    snapshot: &Snapshot,
    writes: &mut WriteSet,
    provider_account_id: &RecordId,
    teams: &ViewerTeams,
    refreshed_at: i64,
) -> Result<()> {
    if provider_account::find(snapshot, provider_account_id)?.is_none() {
        return Err(Error::RecordNotFound {
            table: PROVIDER_ACCOUNT_TABLE,
            detail: ACCOUNT_NOT_RECORDED.to_owned(),
        });
    }
    writes.delete_prefix(&PROVIDER_ACCOUNT_TEAMS, &account_key(provider_account_id))?;
    for team in teams.iter() {
        writes.put(
            &PROVIDER_ACCOUNT_TEAMS,
            &team_key(provider_account_id, team.organization_login(), team.team_slug()),
            &team.team_slug().to_owned(),
        )?;
    }
    writes.put(&PROVIDER_ACCOUNT_TEAM_REFRESHES, &account_key(provider_account_id), &refreshed_at)
}

pub fn team_organizations(full_path: &str) -> Vec<String> {
    let lowered_path = full_path.to_ascii_lowercase();
    lowered_path
        .match_indices(FULL_PATH_SEPARATOR)
        .map(|(position, _)| lowered_path[..position].to_owned())
        .collect()
}

pub(crate) fn has_team(
    snapshot: &Snapshot,
    provider_account_id: &RecordId,
    organization_login: &str,
    team_slug: &str,
) -> Result<bool> {
    Ok(snapshot
        .get(
            &PROVIDER_ACCOUNT_TEAMS,
            &team_key(provider_account_id, organization_login, team_slug),
        )?
        .is_some())
}

fn current_refresh(snapshot: &Snapshot, provider_account_id: &RecordId) -> Result<Option<i64>> {
    Ok(snapshot
        .get(&PROVIDER_ACCOUNT_TEAM_REFRESHES, &account_key(provider_account_id))?
        .map(|record| record.value))
}

pub(crate) fn replace_provider_account_teams(
    engine: &DurableEngine,
    provider_account_id: &RecordId,
    teams: &ViewerTeams,
    refreshed_at: i64,
) -> Result<()> {
    if refreshed_at == UNAVAILABLE_TEAM_REFRESH_TIMESTAMP {
        return Err(Error::Validation { reason: RESERVED_TEAM_REFRESH_TIMESTAMP.to_string() });
    }
    engine.commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        stage_replace(snapshot, &mut writes, provider_account_id, teams, refreshed_at)?;
        Ok((writes, ()))
    })
}

pub(crate) fn replace_provider_account_teams_if_newer(
    engine: &DurableEngine,
    provider_account_id: &RecordId,
    teams: &ViewerTeams,
    refreshed_at: i64,
) -> Result<bool> {
    engine.commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        if current_refresh(snapshot, provider_account_id)?.is_some_and(|current| {
            current != UNAVAILABLE_TEAM_REFRESH_TIMESTAMP && current >= refreshed_at
        }) {
            return Ok((writes, false));
        }
        if refreshed_at == UNAVAILABLE_TEAM_REFRESH_TIMESTAMP {
            return Err(Error::Validation { reason: RESERVED_TEAM_REFRESH_TIMESTAMP.to_string() });
        }
        stage_replace(snapshot, &mut writes, provider_account_id, teams, refreshed_at)?;
        Ok((writes, true))
    })
}

pub fn clear_provider_account_teams_if_refresh_matches(
    engine: &DurableEngine,
    provider_account_id: &RecordId,
    refreshed_at: i64,
) -> Result<()> {
    engine.commit_optimistic(|snapshot| {
        let mut writes = WriteSet::new();
        if current_refresh(snapshot, provider_account_id)? == Some(refreshed_at) {
            writes.delete_prefix(&PROVIDER_ACCOUNT_TEAMS, &account_key(provider_account_id))?;
            writes.put(
                &PROVIDER_ACCOUNT_TEAM_REFRESHES,
                &account_key(provider_account_id),
                &UNAVAILABLE_TEAM_REFRESH_TIMESTAMP,
            )?;
        }
        Ok((writes, ()))
    })
}

fn find_provider_account_teams(
    snapshot: &Snapshot,
    provider_account_id: &RecordId,
) -> Result<Option<ViewerTeams>> {
    let Some(refreshed_at) = current_refresh(snapshot, provider_account_id)? else {
        return Ok(None);
    };
    if refreshed_at == UNAVAILABLE_TEAM_REFRESH_TIMESTAMP {
        return Ok(None);
    }
    let teams = snapshot
        .scan_prefix(&PROVIDER_ACCOUNT_TEAMS, &account_key(provider_account_id))?
        .into_iter()
        .map(|(key, _)| {
            let texts = key.texts()?;
            let [_, organization_login, team_slug] = <[String; 3]>::try_from(texts)
                .map_err(|_| Error::Validation { reason: INVALID_TEAM_KEY.to_owned() })?;
            ViewerTeam::new(&organization_login, &team_slug)
        })
        .collect::<Result<Vec<_>>>()?;
    ViewerTeams::new(teams).map(Some)
}

pub fn find_provider_accounts_teams(
    snapshot: &Snapshot,
    provider_account_ids: &[RecordId],
) -> Result<Vec<Option<ViewerTeams>>> {
    provider_account_ids
        .iter()
        .map(|provider_account_id| find_provider_account_teams(snapshot, provider_account_id))
        .collect()
}

pub fn find_provider_account_team_refresh(
    snapshot: &Snapshot,
    provider_account_id: &RecordId,
) -> Result<Option<ProviderAccountTeamRefresh>> {
    let Some(refreshed_at) = current_refresh(snapshot, provider_account_id)? else {
        return Ok(None);
    };
    let stored =
        snapshot.scan_prefix(&PROVIDER_ACCOUNT_TEAMS, &account_key(provider_account_id))?.len();
    Ok(Some(ProviderAccountTeamRefresh { refreshed_at, teams: stored }))
}
