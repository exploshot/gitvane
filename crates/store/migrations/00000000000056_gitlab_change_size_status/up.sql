ALTER TABLE pull_request ADD COLUMN change_size_status TEXT CHECK (change_size_status IN ('counted', 'too_large'));
