INSERT INTO agent_run_steps (
    run_id, sequence, attempt, revision, run_state, kind, state,
    started_at_ms, finished_at_ms, failure_code
)
SELECT run_id, revision + 2, attempt, revision + 1, '"failed"',
    '"reconcile"', '"failed"', updated_at_ms, updated_at_ms, '"admission"'
FROM agent_runs
WHERE state = '"queued"' AND source_worktree_path IS NULL;

DELETE FROM agent_run_unread_output
WHERE run_id IN (
    SELECT run_id FROM agent_runs
    WHERE state = '"queued"' AND source_worktree_path IS NULL
);

UPDATE agent_runs
SET state = '"failed"',
    failure_code = '"admission"',
    revision = revision + 1,
    ended_at_ms = updated_at_ms
WHERE state = '"queued"' AND source_worktree_path IS NULL;
