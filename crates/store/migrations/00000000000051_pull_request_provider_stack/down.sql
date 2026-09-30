DROP INDEX pull_request_stack_parent_idx;
ALTER TABLE pull_request DROP COLUMN provider_is_stacked;
