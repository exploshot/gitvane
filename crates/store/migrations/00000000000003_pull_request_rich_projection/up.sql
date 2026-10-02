ALTER TABLE pull_request ADD COLUMN base_oid TEXT;
ALTER TABLE pull_request ADD COLUMN author TEXT;
ALTER TABLE pull_request ADD COLUMN labels_json TEXT;
ALTER TABLE pull_request ADD COLUMN review_decision TEXT CHECK (
    review_decision IS NULL OR review_decision IN ('approved', 'changes_requested', 'review_required')
);
ALTER TABLE pull_request ADD COLUMN provider_updated_at INTEGER CHECK (
    provider_updated_at IS NULL OR provider_updated_at >= 0
);
