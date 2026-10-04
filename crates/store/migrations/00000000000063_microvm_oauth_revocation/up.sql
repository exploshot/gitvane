ALTER TABLE microvm_sessions ADD COLUMN oauth_revoked_at_ms INTEGER CHECK (oauth_revoked_at_ms IS NULL OR oauth_revoked_at_ms >= created_at_ms);
