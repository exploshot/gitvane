ALTER TABLE pull_request ADD COLUMN created_at INTEGER CHECK (created_at IS NULL OR created_at >= 0);
ALTER TABLE pull_request ADD COLUMN closed_at INTEGER CHECK (closed_at IS NULL OR closed_at >= 0);
ALTER TABLE pull_request ADD COLUMN first_review_at INTEGER CHECK (first_review_at IS NULL OR first_review_at >= 0);
ALTER TABLE pull_request ADD COLUMN review_rounds INTEGER CHECK (review_rounds IS NULL OR review_rounds >= 0);
