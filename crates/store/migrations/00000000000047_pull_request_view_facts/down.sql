DROP INDEX pull_request_is_stacked_idx;
DROP INDEX pull_request_has_conflict_idx;
DROP INDEX pull_request_ci_status_idx;
ALTER TABLE pull_request DROP COLUMN deletions;
ALTER TABLE pull_request DROP COLUMN additions;
ALTER TABLE pull_request DROP COLUMN is_stacked;
ALTER TABLE pull_request DROP COLUMN has_conflict;
ALTER TABLE pull_request DROP COLUMN ci_status;
ALTER TABLE pull_request DROP COLUMN assignees_json;
