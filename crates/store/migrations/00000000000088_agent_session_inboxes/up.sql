CREATE UNIQUE INDEX bus_principals_current_session
    ON bus_principals(run_id, session_id)
    WHERE kind = 'agent_session' AND retired_at_ms IS NULL;

INSERT INTO bus_mailboxes (principal_id, mode, pending_cap, changed_at_ms)
SELECT p.id, 'accept', 50, r.updated_at_ms
FROM bus_principals p JOIN agent_runs r ON r.run_id = p.run_id
WHERE p.kind = 'agent_run' AND p.retired_at_ms IS NULL
  AND r.state NOT IN ('completed', 'failed', 'cancelled')
ON CONFLICT(principal_id) DO NOTHING;

INSERT INTO bus_principals (id, kind, run_id, session_id, repository_id, owner_instance, owner_fence, created_at_ms)
SELECT 'agent-session-' || lower(hex(randomblob(16))), 'agent_session', run_id,
       resume_session_id, repository_id, owner_instance_id, COALESCE(lease_fence, 0), updated_at_ms
FROM agent_runs
WHERE resume_session_id IS NOT NULL
  AND state NOT IN ('completed', 'failed', 'cancelled')
  AND NOT EXISTS (
      SELECT 1 FROM bus_principals p
      WHERE p.run_id = agent_runs.run_id
        AND p.session_id = agent_runs.resume_session_id
        AND p.kind = 'agent_session'
        AND p.retired_at_ms IS NULL
  );

INSERT INTO bus_mailboxes (principal_id, mode, pending_cap, changed_at_ms)
SELECT id, 'accept', 50, created_at_ms
FROM bus_principals WHERE kind = 'agent_session' AND retired_at_ms IS NULL
ON CONFLICT(principal_id) DO NOTHING;
