// see NGG-359
use std::collections::BTreeSet;

use shared_errors::{Error, Result};
use specta::Type;

pub const MAX_VIEWER_TEAMS: usize = 1_000;
pub const MAX_TEAM_IDENTIFIER_BYTES: usize = 256;

const INVALID_ORGANIZATION_LOGIN: &str = "team organization login is invalid";
const INVALID_TEAM_SLUG: &str = "team slug is invalid";
const TOO_MANY_TEAMS: &str = "viewer team membership count exceeds limit";
const IDENTIFIER_PUNCTUATION: [u8; 3] = *b"-_.";
const DOT: u8 = b'.';

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ViewerTeam {
    organization_login: String,
    team_slug: String,
}

fn folded_identifier(raw: &str, reason: &str) -> Result<String> {
    let well_formed = !raw.is_empty()
        && raw.len() <= MAX_TEAM_IDENTIFIER_BYTES
        && raw
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || IDENTIFIER_PUNCTUATION.contains(&byte))
        && !raw.bytes().all(|byte| byte == DOT);
    if !well_formed {
        return Err(Error::Validation { reason: reason.to_owned() });
    }
    Ok(raw.to_ascii_lowercase())
}

impl ViewerTeam {
    pub fn new(organization_login: &str, team_slug: &str) -> Result<Self> {
        Ok(Self {
            organization_login: folded_identifier(organization_login, INVALID_ORGANIZATION_LOGIN)?,
            team_slug: folded_identifier(team_slug, INVALID_TEAM_SLUG)?,
        })
    }

    pub fn organization_login(&self) -> &str {
        &self.organization_login
    }

    pub fn team_slug(&self) -> &str {
        &self.team_slug
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewerTeams(BTreeSet<ViewerTeam>);

impl ViewerTeams {
    pub fn new(teams: impl IntoIterator<Item = ViewerTeam>) -> Result<Self> {
        let collected: BTreeSet<ViewerTeam> = teams.into_iter().collect();
        if collected.len() > MAX_VIEWER_TEAMS {
            return Err(Error::Validation {
                reason: format!("{TOO_MANY_TEAMS}: {} exceeds {MAX_VIEWER_TEAMS}", collected.len()),
            });
        }
        Ok(Self(collected))
    }

    pub fn none() -> Self {
        Self(BTreeSet::new())
    }

    pub fn iter(&self) -> impl Iterator<Item = &ViewerTeam> {
        self.0.iter()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize, Type)]
#[serde(rename_all = "camelCase")]
pub enum PrTeamMembershipUnavailableReason {
    UnsupportedProvider,
    EndpointUnavailable,
    CredentialNotAuthorized,
    TeamLimitExceeded,
    InvalidTeamResponse,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ViewerTeamsOutcome {
    Available(ViewerTeams),
    Unavailable(PrTeamMembershipUnavailableReason),
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize, Type)]
#[serde(
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    tag = "kind",
    deny_unknown_fields
)]
pub enum PrTeamMembershipStatus {
    Refreshed {
        teams: usize,
    },
    Current {
        teams: usize,
        #[serde(rename = "refreshedAt")]
        refreshed_at: i64,
    },
    Unavailable {
        reason: PrTeamMembershipUnavailableReason,
    },
    RefreshFailed {
        detail: String,
    },
}
