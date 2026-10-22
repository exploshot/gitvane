CREATE TABLE job_sequences (
    query_key TEXT NOT NULL UNIQUE,
    sequence INTEGER NOT NULL
);
INSERT INTO job_sequences (query_key, sequence)
SELECT 'global', sequence FROM job_sequence_high_water;
DROP TABLE job_sequence_high_water;
