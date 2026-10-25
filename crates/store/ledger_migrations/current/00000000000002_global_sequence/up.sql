CREATE TABLE job_sequence_high_water (
    singleton INTEGER NOT NULL PRIMARY KEY CHECK (singleton = 1),
    sequence INTEGER NOT NULL
);
INSERT INTO job_sequence_high_water (singleton, sequence)
SELECT 1, COALESCE(MAX(sequence), 0) FROM job_sequences;
DROP TABLE job_sequences;
