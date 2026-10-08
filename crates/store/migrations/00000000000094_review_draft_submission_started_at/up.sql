ALTER TABLE review_draft ADD COLUMN submission_started_at INTEGER CHECK (submission_started_at IS NULL OR typeof(submission_started_at) = 'integer');
