CREATE TABLE review_analysis_file_index (
    review_analysis_id TEXT NOT NULL REFERENCES review_analysis(id) ON DELETE CASCADE,
    file_id TEXT NOT NULL,
    ordinal INTEGER NOT NULL CHECK (ordinal >= 0),
    PRIMARY KEY (review_analysis_id, file_id)
) STRICT;

ALTER TABLE review_analysis ADD COLUMN generation TEXT NOT NULL DEFAULT '';

DELETE FROM review_analysis AS analysis
WHERE NOT json_valid(CAST(analysis.payload AS TEXT))
   OR EXISTS (
       SELECT 1 FROM review_analysis_chunk AS chunk
       WHERE chunk.review_analysis_id = analysis.id
         AND NOT json_valid(CAST(chunk.payload AS TEXT))
   );

DELETE FROM review_analysis AS analysis
WHERE json_type(CAST(analysis.payload AS TEXT), '$.fileIds') IS NOT 'array'
   OR json_type(CAST(analysis.payload AS TEXT), '$.stackIds') IS NOT 'array'
   OR json_type(CAST(analysis.payload AS TEXT), '$.fileTreeStackIds') IS NOT 'array'
   OR json_type(CAST(analysis.payload AS TEXT), '$.generation') IS NOT 'text'
   OR EXISTS (
       SELECT 1 FROM review_analysis_chunk AS chunk
       WHERE chunk.review_analysis_id = analysis.id
        AND (json_type(CAST(chunk.payload AS TEXT), '$.files') IS NOT 'array'
           OR json_type(CAST(chunk.payload AS TEXT), '$.stack.fileIds') IS NOT 'array'
           OR json_type(CAST(chunk.payload AS TEXT), '$.stack') IS NOT 'object'
           OR json_type(CAST(chunk.payload AS TEXT), '$.fileTree') IS NOT 'object')
   );

CREATE TEMP TABLE review_analysis_file_index_backfill (
    review_analysis_id TEXT NOT NULL,
    file_id TEXT,
    ordinal INTEGER NOT NULL,
    valid_id INTEGER NOT NULL
) STRICT;

INSERT INTO review_analysis_file_index_backfill
SELECT chunk.review_analysis_id,
       CASE WHEN file.type = 'object' THEN json_extract(file.value, '$.id') END,
       chunk.ordinal,
       CASE WHEN file.type = 'object' AND json_type(file.value, '$.id') = 'text'
            THEN 1 ELSE 0 END
FROM review_analysis_chunk AS chunk,
     json_each(CAST(chunk.payload AS TEXT), '$.files') AS file;

CREATE INDEX review_analysis_file_index_backfill_file
ON review_analysis_file_index_backfill (review_analysis_id, file_id);

CREATE INDEX review_analysis_file_index_backfill_page
ON review_analysis_file_index_backfill (review_analysis_id, ordinal, file_id);

CREATE TEMP TABLE review_analysis_manifest_file_index (
    review_analysis_id TEXT NOT NULL,
    file_id TEXT,
    position INTEGER NOT NULL,
    valid_id INTEGER NOT NULL
) STRICT;

INSERT INTO review_analysis_manifest_file_index
SELECT analysis.id,
       CASE WHEN file.type = 'text' THEN file.value END,
       CAST(file.key AS INTEGER),
       CASE WHEN file.type = 'text' THEN 1 ELSE 0 END
FROM review_analysis AS analysis,
     json_each(CAST(analysis.payload AS TEXT), '$.fileIds') AS file;

CREATE INDEX review_analysis_manifest_file_index_file
ON review_analysis_manifest_file_index (review_analysis_id, file_id);

CREATE TEMP TABLE review_analysis_manifest_stack_index (
    review_analysis_id TEXT NOT NULL,
    ordinal INTEGER NOT NULL,
    stack_id ANY,
    valid_id INTEGER NOT NULL
) STRICT;

INSERT INTO review_analysis_manifest_stack_index
SELECT analysis.id,
       CAST(stack.key AS INTEGER),
       stack.value,
       CASE WHEN stack.type = 'text' THEN 1 ELSE 0 END
FROM review_analysis AS analysis,
     json_each(CAST(analysis.payload AS TEXT), '$.stackIds') AS stack;

CREATE INDEX review_analysis_manifest_stack_index_ordinal
ON review_analysis_manifest_stack_index (review_analysis_id, ordinal);

CREATE INDEX review_analysis_manifest_stack_index_id
ON review_analysis_manifest_stack_index (review_analysis_id, stack_id);

CREATE TEMP TABLE review_analysis_manifest_tree_index (
    review_analysis_id TEXT NOT NULL,
    stack_id ANY,
    valid_id INTEGER NOT NULL
) STRICT;

INSERT INTO review_analysis_manifest_tree_index
SELECT analysis.id,
       tree.value,
       CASE WHEN tree.type = 'text' THEN 1 ELSE 0 END
FROM review_analysis AS analysis,
     json_each(CAST(analysis.payload AS TEXT), '$.fileTreeStackIds') AS tree;

CREATE INDEX review_analysis_manifest_tree_index_id
ON review_analysis_manifest_tree_index (review_analysis_id, stack_id);

CREATE TEMP TABLE review_analysis_stack_file_index (
    review_analysis_id TEXT NOT NULL,
    ordinal INTEGER NOT NULL,
    file_id TEXT,
    valid_id INTEGER NOT NULL
) STRICT;

INSERT INTO review_analysis_stack_file_index
SELECT chunk.review_analysis_id,
       chunk.ordinal,
       CASE WHEN file.type = 'text' THEN file.value END,
       CASE WHEN file.type = 'text' THEN 1 ELSE 0 END
FROM review_analysis_chunk AS chunk,
     json_each(CAST(chunk.payload AS TEXT), '$.stack.fileIds') AS file;

CREATE INDEX review_analysis_stack_file_index_file
ON review_analysis_stack_file_index (review_analysis_id, ordinal, file_id);

DELETE FROM review_analysis AS analysis
WHERE json_array_length(CAST(analysis.payload AS TEXT), '$.stackIds') = 0
   OR json_extract(CAST(analysis.payload AS TEXT), '$.schemaVersion') IS NOT analysis.schema_version
   OR json_extract(CAST(analysis.payload AS TEXT), '$.scope.providerAccountId') IS NOT analysis.provider_account_id
   OR json_extract(CAST(analysis.payload AS TEXT), '$.scope.providerRepositoryId') IS NOT analysis.provider_repository_id
   OR json_extract(CAST(analysis.payload AS TEXT), '$.scope.pullRequestId') IS NOT analysis.pull_request_id
   OR json_extract(CAST(analysis.payload AS TEXT), '$.scope.baseOid') IS NOT analysis.effective_base_oid
   OR json_extract(CAST(analysis.payload AS TEXT), '$.scope.headOid') IS NOT analysis.head_oid
   OR json_extract(CAST(analysis.payload AS TEXT), '$.scope.providerKind') IS NOT (
       SELECT CASE account.provider_kind
           WHEN 'github' THEN 'gitHub'
           WHEN 'gitlab' THEN 'gitLab'
       END
       FROM provider_account AS account WHERE account.id = analysis.provider_account_id
   )
   OR length(json_extract(CAST(analysis.payload AS TEXT), '$.generation')) NOT BETWEEN 1 AND 64
   OR json_extract(CAST(analysis.payload AS TEXT), '$.generation') GLOB '*[^a-z0-9-]*'
   OR json_extract(CAST(analysis.payload AS TEXT), '$.generation') GLOB '-*'
   OR json_extract(CAST(analysis.payload AS TEXT), '$.generation') GLOB '*-'
   OR (SELECT COUNT(*) FROM review_analysis_manifest_tree_index AS tree
       WHERE tree.review_analysis_id = analysis.id) !=
      json_array_length(CAST(analysis.payload AS TEXT), '$.stackIds')
   OR (SELECT COUNT(*) FROM review_analysis_chunk AS chunk
       WHERE chunk.review_analysis_id = analysis.id) !=
      json_array_length(CAST(analysis.payload AS TEXT), '$.stackIds')
   OR EXISTS (
       SELECT 1 FROM review_analysis_chunk AS chunk
       WHERE chunk.review_analysis_id = analysis.id
         AND (
             json_extract(CAST(chunk.payload AS TEXT), '$.ordinal') IS NOT chunk.ordinal
             OR json_extract(CAST(chunk.payload AS TEXT), '$.generation') IS NOT
                json_extract(CAST(analysis.payload AS TEXT), '$.generation')
             OR json_extract(CAST(chunk.payload AS TEXT), '$.stack.id') IS NOT chunk.stack_id
             OR json_extract(CAST(chunk.payload AS TEXT), '$.fileTree.stackId') IS NOT chunk.stack_id
             OR json_extract(CAST(chunk.payload AS TEXT), '$.nextOrdinal') IS NOT
                CASE WHEN chunk.ordinal + 1 < json_array_length(CAST(analysis.payload AS TEXT), '$.stackIds')
                     THEN chunk.ordinal + 1 ELSE NULL END
             OR NOT EXISTS (
                 SELECT 1 FROM review_analysis_manifest_stack_index AS manifest_stack
                 WHERE manifest_stack.review_analysis_id = analysis.id
                   AND manifest_stack.ordinal = chunk.ordinal
                   AND manifest_stack.stack_id IS chunk.stack_id
             )
             OR (SELECT COUNT(*) FROM review_analysis_file_index_backfill AS file
                 WHERE file.review_analysis_id = analysis.id AND file.ordinal = chunk.ordinal) !=
                json_array_length(CAST(chunk.payload AS TEXT), '$.stack.fileIds')
             OR EXISTS (
                 SELECT 1 FROM review_analysis_stack_file_index AS stack_file
                 WHERE stack_file.review_analysis_id = analysis.id
                   AND stack_file.ordinal = chunk.ordinal
                   AND (stack_file.valid_id = 0
                    OR NOT EXISTS (
                        SELECT 1 FROM review_analysis_file_index_backfill AS file
                        WHERE file.review_analysis_id = analysis.id
                          AND file.ordinal = chunk.ordinal
                          AND file.file_id = stack_file.file_id
                    ))
             )
         )
   )
   OR EXISTS (
       SELECT stack.stack_id
       FROM review_analysis_manifest_stack_index AS stack
       WHERE stack.review_analysis_id = analysis.id
       GROUP BY stack.stack_id HAVING COUNT(*) > 1
   )
   OR EXISTS (
       SELECT 1 FROM review_analysis_manifest_stack_index AS stack
       WHERE stack.review_analysis_id = analysis.id AND stack.valid_id = 0
   )
   OR EXISTS (
       SELECT tree.stack_id
       FROM review_analysis_manifest_tree_index AS tree
       WHERE tree.review_analysis_id = analysis.id
       GROUP BY tree.stack_id HAVING COUNT(*) > 1
   )
   OR EXISTS (
       SELECT 1 FROM review_analysis_manifest_tree_index AS tree
       WHERE tree.review_analysis_id = analysis.id
         AND (tree.valid_id = 0 OR NOT EXISTS (
             SELECT 1 FROM review_analysis_manifest_stack_index AS stack
             WHERE stack.review_analysis_id = analysis.id AND stack.stack_id = tree.stack_id
         ))
   )
   OR EXISTS (
       SELECT 1 FROM review_analysis_file_index_backfill AS file
       WHERE file.review_analysis_id = analysis.id
         AND (file.valid_id = 0 OR file.file_id IS NULL OR file.file_id = '')
   )
   OR EXISTS (
       SELECT file.file_id
       FROM review_analysis_file_index_backfill AS file
       WHERE file.review_analysis_id = analysis.id
       GROUP BY file.file_id HAVING COUNT(*) > 1
   )
   OR EXISTS (
       SELECT 1 FROM review_analysis_file_index_backfill AS file
       WHERE file.review_analysis_id = analysis.id
         AND NOT EXISTS (
             SELECT 1 FROM review_analysis_manifest_file_index AS manifest_file
             WHERE manifest_file.review_analysis_id = analysis.id
               AND manifest_file.file_id = file.file_id
         )
   )
   OR EXISTS (
       SELECT manifest_file.file_id
       FROM review_analysis_manifest_file_index AS manifest_file
       WHERE manifest_file.review_analysis_id = analysis.id
       GROUP BY manifest_file.file_id HAVING COUNT(*) > 1
   )
   OR EXISTS (
       SELECT 1 FROM review_analysis_manifest_file_index AS manifest_file
       WHERE manifest_file.review_analysis_id = analysis.id
         AND (manifest_file.valid_id = 0
          OR NOT EXISTS (
              SELECT 1 FROM review_analysis_file_index_backfill AS file
              WHERE file.review_analysis_id = analysis.id
                AND file.file_id = manifest_file.file_id
          ))
   );

UPDATE review_analysis
SET generation = json_extract(CAST(payload AS TEXT), '$.generation');

INSERT INTO review_analysis_file_index (review_analysis_id, file_id, ordinal)
SELECT review_analysis_id, file_id, ordinal
FROM review_analysis_file_index_backfill
WHERE review_analysis_id IN (SELECT id FROM review_analysis);

DROP TABLE review_analysis_file_index_backfill;
DROP TABLE review_analysis_manifest_file_index;
DROP TABLE review_analysis_manifest_stack_index;
DROP TABLE review_analysis_manifest_tree_index;
DROP TABLE review_analysis_stack_file_index;
