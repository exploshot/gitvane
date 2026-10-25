CREATE TABLE IF NOT EXISTS job_sequences (
    query_key TEXT NOT NULL UNIQUE,
    sequence INTEGER NOT NULL
);
