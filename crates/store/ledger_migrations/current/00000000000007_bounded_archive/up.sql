CREATE INDEX job_sequence_archived_marks_sequence
ON job_sequence_archived_marks (sequence, query_key);

UPDATE job_sequence_high_water
SET rejection_floor = MAX(rejection_floor, COALESCE((
    SELECT MAX(sequence) FROM (
        SELECT sequence FROM job_sequence_archived_marks
        ORDER BY sequence DESC, query_key DESC
        LIMIT -1 OFFSET 1024
    )
), 0));

DELETE FROM job_sequence_archived_marks
WHERE query_key IN (
    SELECT query_key FROM job_sequence_archived_marks
    ORDER BY sequence DESC, query_key DESC
    LIMIT -1 OFFSET 1024
);
