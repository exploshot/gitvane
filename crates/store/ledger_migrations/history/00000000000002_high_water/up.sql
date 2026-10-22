CREATE TABLE job_sequence_high_water (
    singleton INTEGER NOT NULL PRIMARY KEY CHECK (singleton = 1),
    sequence INTEGER NOT NULL
);
