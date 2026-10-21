CREATE TABLE job_sequence_archived_marks (
    query_key TEXT NOT NULL PRIMARY KEY,
    sequence INTEGER NOT NULL
);
UPDATE job_sequence_high_water
SET rejection_floor = MAX(rejection_floor, sequence);
