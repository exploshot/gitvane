CREATE TABLE local_task_launch_profile (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    version INTEGER NOT NULL CHECK (version = 1),
    payload BLOB NOT NULL
);
