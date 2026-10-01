PRAGMA foreign_keys = OFF;
BEGIN;

CREATE TABLE provider_account_old (
    id TEXT PRIMARY KEY NOT NULL,
    provider_kind TEXT NOT NULL CHECK (provider_kind IN ('github', 'gitlab')),
    deployment TEXT NOT NULL CHECK (deployment IN ('cloud', 'self_hosted')),
    host TEXT NOT NULL,
    remote_account_id TEXT NOT NULL,
    credential_reference TEXT NOT NULL,
    login TEXT,
    UNIQUE (provider_kind, host, remote_account_id)
) STRICT;

INSERT INTO provider_account_old (
    id, provider_kind, deployment, host,
    remote_account_id, credential_reference, login
)
SELECT id, provider_kind, deployment, host,
       remote_account_id, credential_reference, login
FROM provider_account;

DROP TABLE provider_account;
ALTER TABLE provider_account_old RENAME TO provider_account;

COMMIT;
PRAGMA foreign_keys = ON;
