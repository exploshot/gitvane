UPDATE flow_executions
SET execution_json = json_set(
    json_remove(execution_json, '$.package.multiplanApproval'),
    '$.package.programmeApproval',
    json_object(
        'programmeId', json_extract(execution_json, '$.package.multiplanApproval.multiplanId'),
        'prId', json_extract(execution_json, '$.package.multiplanApproval.prId'),
        'approvedContentHash',
        json_extract(execution_json, '$.package.multiplanApproval.approvedContentHash')
    )
)
WHERE json_type(execution_json, '$.package.multiplanApproval') = 'object';
UPDATE flow_executions
SET execution_json = json_remove(execution_json, '$.multiplanBuildLocalPrId')
WHERE json_type(execution_json, '$.multiplanBuildLocalPrId') IS NOT NULL;
UPDATE agent_runs
SET task_ref = 'programme-author:' || substr(task_ref, length('multiplan-author:') + 1)
WHERE substr(task_ref, 1, length('multiplan-author:')) = 'multiplan-author:';
ALTER TABLE multiplan RENAME TO programme;
ALTER TABLE multiplan_group RENAME TO programme_group;
ALTER TABLE multiplan_pr RENAME TO programme_pr;
ALTER TABLE multiplan_dependency RENAME TO programme_dependency;
ALTER TABLE multiplan_question RENAME TO programme_question;
ALTER TABLE multiplan_decision RENAME TO programme_decision;
ALTER TABLE multiplan_approval RENAME TO programme_approval;
ALTER TABLE multiplan_read_mark RENAME TO programme_read_mark;
ALTER TABLE multiplan_build_window RENAME TO programme_build_window;
ALTER TABLE programme_group RENAME COLUMN multiplan_id TO programme_id;
ALTER TABLE programme_pr RENAME COLUMN multiplan_id TO programme_id;
ALTER TABLE programme_dependency RENAME COLUMN multiplan_id TO programme_id;
ALTER TABLE programme_question RENAME COLUMN multiplan_id TO programme_id;
ALTER TABLE programme_build_window RENAME COLUMN multiplan_id TO programme_id;
DROP INDEX multiplan_dependency_id_unique;
CREATE UNIQUE INDEX programme_dependency_id_unique ON programme_dependency(id);
