ALTER TABLE programme RENAME TO multiplan;
ALTER TABLE programme_group RENAME TO multiplan_group;
ALTER TABLE programme_pr RENAME TO multiplan_pr;
ALTER TABLE programme_dependency RENAME TO multiplan_dependency;
ALTER TABLE programme_question RENAME TO multiplan_question;
ALTER TABLE programme_decision RENAME TO multiplan_decision;
ALTER TABLE programme_approval RENAME TO multiplan_approval;
ALTER TABLE programme_read_mark RENAME TO multiplan_read_mark;
ALTER TABLE programme_build_window RENAME TO multiplan_build_window;
ALTER TABLE multiplan_group RENAME COLUMN programme_id TO multiplan_id;
ALTER TABLE multiplan_pr RENAME COLUMN programme_id TO multiplan_id;
ALTER TABLE multiplan_dependency RENAME COLUMN programme_id TO multiplan_id;
ALTER TABLE multiplan_question RENAME COLUMN programme_id TO multiplan_id;
ALTER TABLE multiplan_build_window RENAME COLUMN programme_id TO multiplan_id;
DROP INDEX programme_dependency_id_unique;
CREATE UNIQUE INDEX multiplan_dependency_id_unique ON multiplan_dependency(id);
UPDATE agent_runs
SET task_ref = 'multiplan-author:' || substr(task_ref, length('programme-author:') + 1)
WHERE substr(task_ref, 1, length('programme-author:')) = 'programme-author:';
UPDATE flow_executions
SET execution_json = json_set(
    json_remove(execution_json, '$.package.programmeApproval'),
    '$.package.multiplanApproval',
    json_object(
        'multiplanId', json_extract(execution_json, '$.package.programmeApproval.programmeId'),
        'prId', json_extract(execution_json, '$.package.programmeApproval.prId'),
        'approvedContentHash',
        json_extract(execution_json, '$.package.programmeApproval.approvedContentHash')
    ),
    '$.multiplanBuildLocalPrId',
    COALESCE(
        (
            SELECT recorded.value
            FROM json_each(flow_executions.execution_json, '$.nodes') AS node,
                json_each(node.value, '$.localPullRequestIds') AS recorded
            WHERE length(recorded.value) = 64 AND recorded.value NOT GLOB '*[^0-9a-f]*'
            ORDER BY node.key, recorded.key
            LIMIT 1
        ),
        (
            SELECT substr(run.task_ref, length('multiplan-author:') + 1, 64)
            FROM flow_execution_agent_runs AS link
            JOIN agent_runs AS run ON run.run_id = link.run_id
            WHERE link.execution_id = flow_executions.id
                AND substr(run.task_ref, 1, length('multiplan-author:')) = 'multiplan-author:'
                AND substr(run.task_ref, length('multiplan-author:') + 65, 1) = ':'
                AND substr(run.task_ref, length('multiplan-author:') + 1, 64)
                    NOT GLOB '*[^0-9a-f]*'
            ORDER BY run.created_at_ms, run.run_id
            LIMIT 1
        ),
        lower(hex(randomblob(32)))
    )
)
WHERE json_type(execution_json, '$.package.programmeApproval') = 'object';
