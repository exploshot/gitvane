DROP INDEX pull_request_pending_fact_refresh_idx;
ALTER TABLE pull_request DROP COLUMN facts_refreshed_at;
ALTER TABLE pull_request DROP COLUMN head_ref_name;
ALTER TABLE pull_request DROP COLUMN base_ref_name;
ALTER TABLE pull_request DROP COLUMN changes_count;
