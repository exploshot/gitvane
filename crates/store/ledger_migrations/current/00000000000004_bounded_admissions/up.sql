ALTER TABLE job_sequence_high_water ADD COLUMN rejection_floor INTEGER NOT NULL DEFAULT 0;
CREATE INDEX job_sequence_marks_sequence ON job_sequence_marks (sequence);
