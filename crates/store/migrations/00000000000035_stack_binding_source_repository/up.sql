ALTER TABLE stack_provider_binding
    ADD COLUMN source_repository_id TEXT
    CHECK (source_repository_id IS NULL OR length(source_repository_id) > 0);
