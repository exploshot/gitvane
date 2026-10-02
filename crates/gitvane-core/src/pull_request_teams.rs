// see NGG-359
use std::future::Future;
use std::pin::Pin;

use shared_errors::Result;
use shared_types::{PrTeamMembershipStatus, ViewerTeams, ViewerTeamsOutcome};
use store::{ProviderAccountTeamRefresh, RecordId, SqlStore};

pub const VIEWER_TEAMS_REFRESH_INTERVAL_SECONDS: i64 = 900;
const NEWER_TEAM_REFRESH_MISSING: &str = "team refresh disappeared after a newer refresh won";
const UNAVAILABLE_TEAM_REFRESH_FUTURE_SECONDS: i64 = 1;

pub trait TeamMembershipSource: Send + Sync {
    fn viewer_teams(&self)
    -> Pin<Box<dyn Future<Output = Result<ViewerTeamsOutcome>> + Send + '_>>;
}

fn is_current(refresh: &ProviderAccountTeamRefresh, now: i64) -> bool {
    now.checked_sub(refresh.refreshed_at)
        .is_some_and(|age| (0..VIEWER_TEAMS_REFRESH_INTERVAL_SECONDS).contains(&age))
}

pub async fn refresh_viewer_teams<T: TeamMembershipSource>(
    store: &SqlStore,
    account: &RecordId,
    source: &T,
    now: i64,
) -> Result<PrTeamMembershipStatus> {
    if let Some(refresh) = store.find_provider_account_team_refresh(account.clone()).await?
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
            let Some(unavailable_at) = now.checked_add(UNAVAILABLE_TEAM_REFRESH_FUTURE_SECONDS)
            else {
                return Ok(PrTeamMembershipStatus::Unavailable { reason });
            };
            if store
                .replace_provider_account_teams_if_newer(
                    account.clone(),
                    ViewerTeams::none(),
                    unavailable_at,
                )
                .await?
            {
                Ok(PrTeamMembershipStatus::Unavailable { reason })
            } else {
                let refresh = store
                    .find_provider_account_team_refresh(account.clone())
                    .await?
                    .ok_or_else(|| shared_errors::Error::Validation {
                        reason: NEWER_TEAM_REFRESH_MISSING.to_string(),
                    })?;
                if is_current(&refresh, now) {
                    Ok(PrTeamMembershipStatus::Current {
                        teams: refresh.teams,
                        refreshed_at: refresh.refreshed_at,
                    })
                } else {
                    Ok(PrTeamMembershipStatus::Unavailable { reason })
                }
            }
        }
    }
}
