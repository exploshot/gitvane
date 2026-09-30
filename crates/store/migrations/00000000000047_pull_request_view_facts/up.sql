ALTER TABLE pull_request ADD COLUMN assignees_json TEXT;
ALTER TABLE pull_request ADD COLUMN ci_status TEXT;
ALTER TABLE pull_request ADD COLUMN has_conflict INTEGER;
ALTER TABLE pull_request ADD COLUMN is_stacked INTEGER;
ALTER TABLE pull_request ADD COLUMN additions INTEGER CHECK (additions IS NULL OR additions >= 0);
ALTER TABLE pull_request ADD COLUMN deletions INTEGER CHECK (deletions IS NULL OR deletions >= 0);
CREATE INDEX pull_request_ci_status_idx ON pull_request(ci_status);
CREATE INDEX pull_request_has_conflict_idx ON pull_request(has_conflict);
CREATE INDEX pull_request_is_stacked_idx ON pull_request(is_stacked);
