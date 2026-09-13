CREATE TABLE saved_pr_view_scoped (
    id TEXT PRIMARY KEY NOT NULL,
    provider_account_id TEXT REFERENCES provider_account(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    validated_filter_json TEXT NOT NULL,
    sort_order INTEGER NOT NULL,
    updated_at INTEGER NOT NULL,
    CHECK (provider_account_id IS NULL OR length(provider_account_id) = 32),
    UNIQUE (provider_account_id, name)
) STRICT;

INSERT INTO saved_pr_view_scoped (id, provider_account_id, name, validated_filter_json, sort_order, updated_at)
SELECT id, NULL, name, validated_filter_json, sort_order, updated_at
FROM saved_pr_view;

DROP TABLE saved_pr_view;

ALTER TABLE saved_pr_view_scoped RENAME TO saved_pr_view;

CREATE INDEX saved_pr_view_provider_account_id ON saved_pr_view(provider_account_id);
CREATE UNIQUE INDEX saved_pr_view_unscoped_name ON saved_pr_view(name) WHERE provider_account_id IS NULL;
