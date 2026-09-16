-- see NGG-359: the signed-in account's team memberships, replaced on each
-- refresh, and when they were last refreshed for the whole account.
CREATE TABLE provider_account_team (
    provider_account_id TEXT NOT NULL REFERENCES provider_account(id) ON DELETE CASCADE,
    organization_login TEXT NOT NULL CHECK (
        length(organization_login) > 0 AND organization_login = lower(organization_login)
    ),
    team_slug TEXT NOT NULL CHECK (length(team_slug) > 0 AND team_slug = lower(team_slug)),
    PRIMARY KEY (provider_account_id, organization_login, team_slug)
) STRICT;

CREATE INDEX provider_account_team_slug ON provider_account_team(team_slug);

CREATE TABLE provider_account_team_refresh (
    provider_account_id TEXT PRIMARY KEY NOT NULL
        REFERENCES provider_account(id) ON DELETE CASCADE,
    refreshed_at INTEGER NOT NULL CHECK (refreshed_at >= 0)
) STRICT;
