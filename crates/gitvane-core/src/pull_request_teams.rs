// see NGG-359
use std::future::Future;
use std::pin::Pin;

use shared_errors::Result;
use shared_types::{PrTeamMembershipStatus, ViewerTeams, ViewerTeamsOutcome};
use store::{ProviderAccountTeamRefresh, RecordId, SqlStore, UNAVAILABLE_TEAM_REFRESH_TIMESTAMP};

use crate::provider_environment::ProviderEnvironment;

pub const VIEWER_TEAMS_REFRESH_INTERVAL_SECONDS: i64 = 900;
const NEWER_TEAM_REFRESH_MISSING: &str = "team refresh disappeared after a newer refresh won";

pub trait TeamMembershipSource: Send + Sync {
    fn viewer_teams(&self)
    -> Pin<Box<dyn Future<Output = Result<ViewerTeamsOutcome>> + Send + '_>>;
}

fn is_current(refresh: &ProviderAccountTeamRefresh, now: i64) -> bool {
    refresh.refreshed_at != UNAVAILABLE_TEAM_REFRESH_TIMESTAMP
        && now
            .checked_sub(refresh.refreshed_at)
            .is_some_and(|age| (0..VIEWER_TEAMS_REFRESH_INTERVAL_SECONDS).contains(&age))
}

pub async fn refresh_viewer_teams<T: TeamMembershipSource>(
    store: &SqlStore,
    account: &RecordId,
    source: &T,
    now: i64,
) -> Result<PrTeamMembershipStatus> {
    let stored_refresh = store.find_provider_account_team_refresh(account.clone()).await?;
    if let Some(refresh) = stored_refresh
        && is_current(&refresh, now)
    {
        return Ok(PrTeamMembershipStatus::Current {
            teams: refresh.teams,
            refreshed_at: refresh.refreshed_at,
        });
    }
    match source.viewer_teams().await {
        Err(error) => Ok(PrTeamMembershipStatus::RefreshFailed { detail: error.to_string() }),
        Ok(ViewerTeamsOutcome::Available(teams)) => {
            let count = teams.len();
            if store.replace_provider_account_teams_if_newer(account.clone(), teams, now).await? {
                Ok(PrTeamMembershipStatus::Refreshed { teams: count })
            } else {
                let refresh = store
                    .find_provider_account_team_refresh(account.clone())
                    .await?
                    .ok_or_else(|| shared_errors::Error::Validation {
                        reason: NEWER_TEAM_REFRESH_MISSING.to_string(),
                    })?;
                Ok(PrTeamMembershipStatus::Current {
                    teams: refresh.teams,
                    refreshed_at: refresh.refreshed_at,
                })
            }
        }
        Ok(ViewerTeamsOutcome::Unavailable(reason)) => {
            if let Some(refresh) = stored_refresh
                && refresh.refreshed_at != UNAVAILABLE_TEAM_REFRESH_TIMESTAMP
                && (refresh.teams > 0 || refresh.refreshed_at > now)
            {
                store
                    .clear_provider_account_teams_if_refresh_matches(
                        account.clone(),
                        refresh.refreshed_at,
                    )
                    .await?;
            }
            Ok(PrTeamMembershipStatus::Unavailable { reason })
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoredViewerTeams {
    Known(ViewerTeams),
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionViewerTeams {
    pub connection_id: String,
    pub teams: StoredViewerTeams,
}

pub async fn load_stored_viewer_teams(
    environment: &ProviderEnvironment,
) -> Result<Vec<ConnectionViewerTeams>> {
    let listing = environment.provider().accounts().await?;
    let account_ids = listing
        .accounts
        .iter()
        .map(|account| RecordId::parse(&account.provider_account_id))
        .collect::<Result<Vec<_>>>()?;
    let stored = environment.store().find_provider_accounts_teams(account_ids).await?;
    Ok(listing
        .accounts
        .into_iter()
        .zip(stored)
        .map(|(account, stored)| ConnectionViewerTeams {
            connection_id: account.connection_id,
            teams: match stored {
                Some(teams) => StoredViewerTeams::Known(teams),
                None => StoredViewerTeams::Unknown,
            },
        })
        .collect())
}
