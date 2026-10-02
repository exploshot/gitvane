CREATE TABLE saved_pr_view_unscoped (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL UNIQUE,
    validated_filter_json TEXT NOT NULL,
    sort_order INTEGER NOT NULL,
    updated_at INTEGER NOT NULL
) STRICT;

INSERT INTO saved_pr_view_unscoped (id, name, validated_filter_json, sort_order, updated_at)
SELECT id, name, validated_filter_json, sort_order, updated_at
FROM (
    SELECT id, name, validated_filter_json, sort_order, updated_at,
           ROW_NUMBER() OVER (PARTITION BY name ORDER BY updated_at DESC, id ASC) AS rank
    FROM saved_pr_view
)
WHERE rank = 1;

DROP TABLE saved_pr_view;

ALTER TABLE saved_pr_view_unscoped RENAME TO saved_pr_view;
