-- see NGG-362
UPDATE provider_account SET login = lower(login) WHERE login IS NOT NULL;

DELETE FROM pull_request_reviewer
WHERE rowid NOT IN (
    SELECT MIN(rowid)
    FROM pull_request_reviewer
    GROUP BY pull_request_id, reviewer_kind, lower(reviewer_login)
);

UPDATE pull_request_reviewer SET reviewer_login = lower(reviewer_login);
