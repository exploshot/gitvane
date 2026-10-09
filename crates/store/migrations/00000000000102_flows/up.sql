CREATE TABLE flow_definitions (
    id TEXT PRIMARY KEY NOT NULL,
    name TEXT NOT NULL,
    archived INTEGER NOT NULL DEFAULT 0 CHECK (archived IN (0, 1)),
    draft_json TEXT NOT NULL,
    latest_version INTEGER NOT NULL DEFAULT 0 CHECK (latest_version >= 0)
);

CREATE TABLE flow_versions (
    flow_id TEXT NOT NULL REFERENCES flow_definitions(id),
    number INTEGER NOT NULL CHECK (number > 0),
    definition_json TEXT NOT NULL,
    PRIMARY KEY (flow_id, number)
);

CREATE TRIGGER flow_versions_immutable_update BEFORE UPDATE ON flow_versions
BEGIN SELECT RAISE(ABORT, 'saved flow versions are immutable'); END;

CREATE TRIGGER flow_versions_immutable_delete BEFORE DELETE ON flow_versions
BEGIN SELECT RAISE(ABORT, 'saved flow versions are immutable'); END;

CREATE TABLE flow_simulations (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    flow_id TEXT NOT NULL REFERENCES flow_definitions(id),
    simulation_json TEXT NOT NULL
);

CREATE INDEX flow_simulations_flow_id ON flow_simulations(flow_id, id);
