CREATE TABLE agent_egress_host_approvals (
    repository_identity TEXT NOT NULL,
    host_set_digest TEXT NOT NULL,
    PRIMARY KEY (repository_identity, host_set_digest)
);
