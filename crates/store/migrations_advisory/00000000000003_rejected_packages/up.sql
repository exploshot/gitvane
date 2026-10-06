CREATE TABLE rejected_packages (
    ecosystem TEXT NOT NULL REFERENCES sync_provenance(ecosystem) ON DELETE CASCADE,
    name TEXT NOT NULL,
    identifier TEXT NOT NULL,
    reason_code TEXT NOT NULL CHECK (reason_code = 'advisoryRecordInvalid'),
    PRIMARY KEY (ecosystem, name, identifier)
) STRICT;
