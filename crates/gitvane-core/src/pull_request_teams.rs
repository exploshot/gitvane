// see NGG-359
use std::future::Future;
use std::pin::Pin;

use shared_errors::Result;
use shared_types::{PrTeamMembershipStatus, ViewerTeams, ViewerTeamsOutcome};
use store::{ProviderAccountTeamRefresh, PullRequestSyncScope, SqlStore};

pub const VIEWER_TEAMS_REFRESH_INTERVAL_SECONDS: i64 = 900;

pub trait TeamMembershipSource: Send + Sync {
    fn viewer_teams(&self)
        -> Pin<Box<dyn Future<Output = Result<ViewerTeamsOutcome>> + Send + '_>>;
}

fn is_current(refresh: &ProviderAccountTeamRefresh, now: i64) -> bool {
    (0..VIEWER_TEAMS_REFRESH_INTERVAL_SECONDS).contains(&(now - refresh.refreshed_at))
}

pub async fn refresh_viewer_teams<T: TeamMembershipSource>(
    store: &SqlStore,
    scope: &PullRequestSyncScope,
    source: &T,
    now: i64,
) -> Result<PrTeamMembershipStatus> {
    let account = scope.provider_account_id.clone();
    if let Some(refresh) = store.find_provider_account_team_refresh(account.clone()).await? {
        if is_current(&refresh, now) {
            return Ok(PrTeamMembershipStatus::Current {
                teams: refresh.teams,
                refreshed_at: refresh.refreshed_at,
            });
        }
    }
    match source.viewer_teams().await {
        Err(error) => Ok(PrTeamMembershipStatus::RefreshFailed { detail: error.to_string() }),
        Ok(ViewerTeamsOutcome::Available(teams)) => {
            let count = teams.len();
            store.replace_provider_account_teams(account, teams, now).await?;
            Ok(PrTeamMembershipStatus::Refreshed { teams: count })
        }
        Ok(ViewerTeamsOutcome::Unavailable(reason)) => {
            store.replace_provider_account_teams(account, ViewerTeams::none(), now).await?;
            Ok(PrTeamMembershipStatus::Unavailable { reason })
        }
    }
}
