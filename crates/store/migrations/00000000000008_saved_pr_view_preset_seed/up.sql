CREATE TABLE saved_pr_view_preset_seed (
    provider_account_id TEXT PRIMARY KEY NOT NULL REFERENCES provider_account(id) ON DELETE CASCADE,
    seeded_at INTEGER NOT NULL CHECK (seeded_at >= 0),
    CHECK (length(provider_account_id) = 32)
) STRICT;

INSERT INTO saved_pr_view_preset_seed (provider_account_id, seeded_at)
SELECT DISTINCT provider_account_id, 0
FROM saved_pr_view
WHERE provider_account_id IS NOT NULL;
