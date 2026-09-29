CREATE TABLE review_analysis_file_index (
    review_analysis_id TEXT NOT NULL REFERENCES review_analysis(id) ON DELETE CASCADE,
    file_id TEXT NOT NULL,
    ordinal INTEGER NOT NULL CHECK (ordinal >= 0),
    PRIMARY KEY (review_analysis_id, file_id)
) STRICT;

ALTER TABLE review_analysis ADD COLUMN generation TEXT NOT NULL DEFAULT '';
ALTER TABLE review_analysis ADD COLUMN order_rule_digest TEXT NOT NULL DEFAULT '';

DELETE FROM review_analysis
WHERE NOT json_valid(CAST(payload AS TEXT))
   OR id IN (
       SELECT review_analysis_id FROM review_analysis_chunk
       WHERE NOT json_valid(CAST(payload AS TEXT))
   );

CREATE TEMP TABLE review_analysis_manifest_scalars AS
SELECT analysis.id AS analysis_id,
       json_extract(CAST(analysis.payload AS TEXT), '$.schemaVersion') AS schema_version,
       json_extract(CAST(analysis.payload AS TEXT), '$.scope.providerAccountId') AS account_id,
       json_extract(CAST(analysis.payload AS TEXT), '$.scope.providerRepositoryId') AS repository_id,
       json_extract(CAST(analysis.payload AS TEXT), '$.scope.pullRequestId') AS pull_request_id,
       json_extract(CAST(analysis.payload AS TEXT), '$.scope.baseOid') AS base_oid,
       json_extract(CAST(analysis.payload AS TEXT), '$.scope.headOid') AS head_oid,
       json_extract(CAST(analysis.payload AS TEXT), '$.scope.providerKind') AS provider_kind,
       json_extract(CAST(analysis.payload AS TEXT), '$.generation') AS generation,
       json_array_length(CAST(analysis.payload AS TEXT), '$.stackIds') AS stack_count,
       json_array_length(CAST(analysis.payload AS TEXT), '$.fileIds') AS file_count,
       json_array_length(CAST(analysis.payload AS TEXT), '$.fileTreeStackIds') AS tree_count,
       json_type(CAST(analysis.payload AS TEXT), '$.stackIds') AS stacks_type,
       json_type(CAST(analysis.payload AS TEXT), '$.fileIds') AS files_type,
       json_type(CAST(analysis.payload AS TEXT), '$.fileTreeStackIds') AS trees_type,
       json_type(CAST(analysis.payload AS TEXT), '$.generation') AS generation_type,
       json_type(CAST(analysis.payload AS TEXT), '$.schemaVersion') AS schema_type,
       json_type(CAST(analysis.payload AS TEXT), '$.scope') AS scope_type,
       json_type(CAST(analysis.payload AS TEXT), '$.scope.providerAccountId') AS account_type,
       json_type(CAST(analysis.payload AS TEXT), '$.scope.providerRepositoryId') AS repository_type,
       json_type(CAST(analysis.payload AS TEXT), '$.scope.pullRequestId') AS pull_request_type,
       json_type(CAST(analysis.payload AS TEXT), '$.scope.baseOid') AS base_type,
       json_type(CAST(analysis.payload AS TEXT), '$.scope.headOid') AS head_type,
       json_type(CAST(analysis.payload AS TEXT), '$.scope.providerKind') AS provider_type,
       json_type(CAST(analysis.payload AS TEXT), '$.orderRuleDigest') AS rule_digest_type,
       json_extract(CAST(analysis.payload AS TEXT), '$.orderRuleDigest') AS rule_digest,
       json_type(CAST(analysis.payload AS TEXT), '$.orderRuleVersion') AS rule_version_type,
       json_extract(CAST(analysis.payload AS TEXT), '$.orderRuleVersion') AS rule_version,
       json_type(CAST(analysis.payload AS TEXT), '$.relationsTruncated') AS truncated_type,
       json_type(CAST(analysis.payload AS TEXT), '$.intent') AS intent_type,
       json_type(CAST(analysis.payload AS TEXT), '$.summary') AS summary_type,
       json_extract(CAST(analysis.payload AS TEXT), '$.intent') AS intent,
       json_extract(CAST(analysis.payload AS TEXT), '$.summary') AS summary
FROM review_analysis AS analysis;
CREATE UNIQUE INDEX review_analysis_manifest_scalars_id
ON review_analysis_manifest_scalars (analysis_id);

CREATE TEMP TABLE review_analysis_manifest_stack_index AS
SELECT analysis.id AS analysis_id, CAST(stack.key AS INTEGER) AS ordinal,
       stack.value AS stack_id, stack.type AS id_type
FROM review_analysis AS analysis,
     json_each(CAST(analysis.payload AS TEXT), '$.stackIds') AS stack;
CREATE INDEX review_analysis_manifest_stack_index_ordinal
ON review_analysis_manifest_stack_index (analysis_id, ordinal, stack_id);
CREATE INDEX review_analysis_manifest_stack_index_id
ON review_analysis_manifest_stack_index (analysis_id, stack_id);

CREATE TEMP TABLE review_analysis_manifest_file_index AS
SELECT analysis.id AS analysis_id, CAST(file.key AS INTEGER) AS position,
       CASE WHEN file.type = 'text' THEN file.value END AS file_id,
       file.type AS id_type
FROM review_analysis AS analysis,
     json_each(CAST(analysis.payload AS TEXT), '$.fileIds') AS file;
CREATE INDEX review_analysis_manifest_file_index_file
ON review_analysis_manifest_file_index (analysis_id, file_id);

CREATE TEMP TABLE review_analysis_manifest_tree_index AS
SELECT analysis.id AS analysis_id, tree.value AS stack_id, tree.type AS id_type
FROM review_analysis AS analysis,
     json_each(CAST(analysis.payload AS TEXT), '$.fileTreeStackIds') AS tree;
CREATE INDEX review_analysis_manifest_tree_index_id
ON review_analysis_manifest_tree_index (analysis_id, stack_id);

CREATE TEMP TABLE review_analysis_chunk_scalars AS
SELECT chunk.review_analysis_id AS analysis_id, chunk.ordinal, chunk.stack_id,
       json_extract(CAST(chunk.payload AS TEXT), '$.ordinal') AS payload_ordinal,
       json_extract(CAST(chunk.payload AS TEXT), '$.generation') AS generation,
       json_extract(CAST(chunk.payload AS TEXT), '$.stack.id') AS payload_stack_id,
       json_extract(CAST(chunk.payload AS TEXT), '$.fileTree.stackId') AS tree_stack_id,
       json_extract(CAST(chunk.payload AS TEXT), '$.nextOrdinal') AS next_ordinal,
       json_array_length(CAST(chunk.payload AS TEXT), '$.files') AS files_length,
       json_array_length(CAST(chunk.payload AS TEXT), '$.stack.fileIds') AS stack_files_length,
       json_type(CAST(chunk.payload AS TEXT), '$.files') AS files_type,
       json_type(CAST(chunk.payload AS TEXT), '$.stack.fileIds') AS stack_files_type,
       json_type(CAST(chunk.payload AS TEXT), '$.stack') AS stack_type,
       json_type(CAST(chunk.payload AS TEXT), '$.fileTree') AS tree_type,
       json_type(CAST(chunk.payload AS TEXT), '$.ordinal') AS ordinal_type,
       json_type(CAST(chunk.payload AS TEXT), '$.nextOrdinal') AS next_ordinal_type,
       json_type(CAST(chunk.payload AS TEXT), '$.generation') AS generation_type,
       json_type(CAST(chunk.payload AS TEXT), '$.stack.id') AS stack_id_type,
       json_type(CAST(chunk.payload AS TEXT), '$.fileTree.stackId') AS tree_stack_id_type,
       json_type(CAST(chunk.payload AS TEXT), '$.relations') AS relations_type,
       json_type(CAST(chunk.payload AS TEXT), '$.stack.title') AS stack_title_type,
       json_type(CAST(chunk.payload AS TEXT), '$.stack.explanation') AS stack_explanation_type,
       json_extract(CAST(chunk.payload AS TEXT), '$.stack.title') AS stack_title,
       json_extract(CAST(chunk.payload AS TEXT), '$.stack.explanation') AS stack_explanation,
       json_type(CAST(chunk.payload AS TEXT), '$.fileTree.tree') AS file_tree_type,
       json_type(CAST(chunk.payload AS TEXT), '$.fileTree.tree.branches') AS branches_type,
       json_array_length(CAST(chunk.payload AS TEXT), '$.fileTree.tree.branches') AS branch_count
FROM review_analysis_chunk AS chunk;
CREATE UNIQUE INDEX review_analysis_chunk_scalars_page
ON review_analysis_chunk_scalars (analysis_id, ordinal);
CREATE INDEX review_analysis_chunk_scalars_analysis
ON review_analysis_chunk_scalars (analysis_id);

CREATE TEMP TABLE review_analysis_chunk_file_index AS
SELECT chunk.review_analysis_id AS analysis_id, chunk.ordinal,
       CASE WHEN file.type = 'object' THEN json_extract(file.value, '$.id') END AS file_id,
       CASE WHEN file.type = 'object' THEN json_type(file.value, '$.id') END AS id_type,
       CASE WHEN file.type = 'object' THEN json_extract(file.value, '$.path') END AS file_path,
       CASE WHEN file.type = 'object' THEN json_type(file.value, '$.path') END AS path_type,
       file.type AS file_type
FROM review_analysis_chunk AS chunk,
     json_each(CAST(chunk.payload AS TEXT), '$.files') AS file;
CREATE INDEX review_analysis_chunk_file_index_file
ON review_analysis_chunk_file_index (analysis_id, file_id);
CREATE INDEX review_analysis_chunk_file_index_page
ON review_analysis_chunk_file_index (analysis_id, ordinal, file_id);

CREATE TEMP TABLE review_analysis_stack_file_index AS
SELECT chunk.review_analysis_id AS analysis_id, chunk.ordinal,
       CASE WHEN file.type = 'text' THEN file.value END AS file_id,
       file.type AS id_type
FROM review_analysis_chunk AS chunk,
     json_each(CAST(chunk.payload AS TEXT), '$.stack.fileIds') AS file;
CREATE INDEX review_analysis_stack_file_index_file
ON review_analysis_stack_file_index (analysis_id, ordinal, file_id);

CREATE TEMP TABLE review_analysis_invalid (analysis_id TEXT PRIMARY KEY) WITHOUT ROWID;

INSERT OR IGNORE INTO review_analysis_invalid
SELECT manifest.analysis_id
FROM review_analysis_manifest_scalars AS manifest
JOIN review_analysis AS analysis ON analysis.id = manifest.analysis_id
LEFT JOIN provider_account AS account ON account.id = analysis.provider_account_id
WHERE manifest.stacks_type IS NOT 'array'
   OR manifest.files_type IS NOT 'array'
   OR manifest.trees_type IS NOT 'array'
   OR manifest.generation_type IS NOT 'text'
   OR manifest.schema_type IS NOT 'text'
   OR manifest.scope_type IS NOT 'object'
   OR manifest.account_type IS NOT 'text'
   OR manifest.repository_type IS NOT 'text'
   OR manifest.pull_request_type IS NOT 'text'
   OR manifest.base_type IS NOT 'text'
   OR manifest.head_type IS NOT 'text'
   OR manifest.provider_type IS NOT 'text'
   OR manifest.rule_digest_type IS NOT 'text'
   OR manifest.rule_version_type IS NOT 'integer'
   OR manifest.rule_version IS NOT 1
   OR (manifest.truncated_type IS NOT 'true'
       AND manifest.truncated_type IS NOT 'false')
   OR manifest.intent_type IS NOT 'text'
   OR manifest.summary_type IS NOT 'text'
   OR manifest.stack_count = 0
   OR manifest.file_count = 0
   OR length(manifest.intent) = 0
   OR length(manifest.summary) = 0
   OR length(manifest.rule_digest) != 64
   OR manifest.rule_digest GLOB '*[^0-9a-fA-F]*'
   OR manifest.schema_version IS NOT analysis.schema_version
   OR analysis.schema_version IS NOT 'pr-review-analysis/v4'
   OR manifest.account_id IS NOT analysis.provider_account_id
   OR manifest.repository_id IS NOT analysis.provider_repository_id
   OR manifest.pull_request_id IS NOT analysis.pull_request_id
   OR manifest.base_oid IS NOT analysis.effective_base_oid
   OR manifest.head_oid IS NOT analysis.head_oid
   OR manifest.provider_kind IS NOT CASE account.provider_kind
       WHEN 'github' THEN 'gitHub' WHEN 'gitlab' THEN 'gitLab' END
   OR length(manifest.generation) NOT BETWEEN 1 AND 64
   OR manifest.generation GLOB '*[^a-z0-9-]*'
   OR manifest.generation GLOB '-*'
   OR manifest.generation GLOB '*-'
   OR manifest.tree_count IS NOT manifest.stack_count;

INSERT OR IGNORE INTO review_analysis_invalid
SELECT manifest.analysis_id
FROM review_analysis_manifest_scalars AS manifest
LEFT JOIN (
    SELECT analysis_id, COUNT(*) AS entry_count
    FROM review_analysis_chunk_scalars GROUP BY analysis_id
) AS chunks ON chunks.analysis_id = manifest.analysis_id
WHERE COALESCE(chunks.entry_count, 0) != manifest.stack_count;

INSERT OR IGNORE INTO review_analysis_invalid
SELECT manifest.analysis_id
FROM review_analysis_manifest_scalars AS manifest
LEFT JOIN (
    SELECT analysis_id, COUNT(*) AS entry_count
    FROM review_analysis_manifest_stack_index GROUP BY analysis_id
) AS stacks ON stacks.analysis_id = manifest.analysis_id
LEFT JOIN (
    SELECT analysis_id, COUNT(*) AS entry_count
    FROM review_analysis_manifest_file_index GROUP BY analysis_id
) AS files ON files.analysis_id = manifest.analysis_id
LEFT JOIN (
    SELECT analysis_id, COUNT(*) AS entry_count
    FROM review_analysis_manifest_tree_index GROUP BY analysis_id
) AS trees ON trees.analysis_id = manifest.analysis_id
WHERE COALESCE(stacks.entry_count, 0) IS NOT manifest.stack_count
   OR COALESCE(files.entry_count, 0) IS NOT manifest.file_count
   OR COALESCE(trees.entry_count, 0) IS NOT manifest.tree_count;

INSERT OR IGNORE INTO review_analysis_invalid
SELECT analysis_id FROM review_analysis_manifest_stack_index
WHERE id_type != 'text' OR stack_id IS NULL OR stack_id = '' OR ordinal < 0
   OR length(stack_id) > 64 OR stack_id GLOB '*[^a-z0-9-]*'
   OR stack_id GLOB '-*' OR stack_id GLOB '*-';
INSERT OR IGNORE INTO review_analysis_invalid
SELECT analysis_id FROM review_analysis_manifest_stack_index
GROUP BY analysis_id, stack_id HAVING COUNT(*) > 1;
INSERT OR IGNORE INTO review_analysis_invalid
SELECT analysis_id FROM review_analysis_manifest_stack_index
GROUP BY analysis_id, ordinal HAVING COUNT(*) > 1;

INSERT OR IGNORE INTO review_analysis_invalid
SELECT analysis_id FROM review_analysis_manifest_tree_index
WHERE id_type != 'text' OR stack_id IS NULL OR stack_id = ''
   OR length(stack_id) > 64 OR stack_id GLOB '*[^a-z0-9-]*'
   OR stack_id GLOB '-*' OR stack_id GLOB '*-';
INSERT OR IGNORE INTO review_analysis_invalid
SELECT analysis_id FROM review_analysis_manifest_tree_index
GROUP BY analysis_id, stack_id HAVING COUNT(*) > 1;
INSERT OR IGNORE INTO review_analysis_invalid
SELECT tree.analysis_id
FROM review_analysis_manifest_tree_index AS tree
LEFT JOIN review_analysis_manifest_stack_index AS stack
  ON stack.analysis_id = tree.analysis_id AND stack.stack_id = tree.stack_id
WHERE stack.analysis_id IS NULL;

INSERT OR IGNORE INTO review_analysis_invalid
SELECT analysis_id FROM review_analysis_manifest_file_index
WHERE id_type != 'text' OR file_id IS NULL OR file_id = ''
   OR length(file_id) > 64 OR file_id GLOB '*[^a-z0-9-]*'
   OR file_id GLOB '-*' OR file_id GLOB '*-';
INSERT OR IGNORE INTO review_analysis_invalid
SELECT analysis_id FROM review_analysis_manifest_file_index
GROUP BY analysis_id, file_id HAVING COUNT(*) > 1;
INSERT OR IGNORE INTO review_analysis_invalid
SELECT analysis_id FROM review_analysis_manifest_file_index
GROUP BY analysis_id, position HAVING COUNT(*) > 1;

INSERT OR IGNORE INTO review_analysis_invalid
SELECT chunk.analysis_id
FROM review_analysis_chunk_scalars AS chunk
JOIN review_analysis_manifest_scalars AS manifest ON manifest.analysis_id = chunk.analysis_id
LEFT JOIN review_analysis_manifest_stack_index AS stack
  ON stack.analysis_id = chunk.analysis_id AND stack.ordinal = chunk.ordinal
WHERE chunk.files_type IS NOT 'array'
   OR chunk.stack_files_type IS NOT 'array'
   OR chunk.stack_type IS NOT 'object'
   OR chunk.tree_type IS NOT 'object'
   OR chunk.ordinal_type IS NOT 'integer'
   OR (chunk.next_ordinal_type IS NOT 'integer'
       AND chunk.next_ordinal_type IS NOT 'null'
       AND chunk.next_ordinal_type IS NOT NULL)
   OR chunk.generation_type IS NOT 'text'
   OR chunk.stack_id_type IS NOT 'text'
   OR chunk.tree_stack_id_type IS NOT 'text'
   OR chunk.relations_type IS NOT 'array'
   OR chunk.stack_title_type IS NOT 'text'
   OR chunk.stack_explanation_type IS NOT 'text'
   OR length(chunk.stack_title) = 0
   OR length(chunk.stack_explanation) = 0
   OR chunk.file_tree_type IS NOT 'object'
   OR chunk.branches_type IS NOT 'array'
   OR chunk.payload_ordinal IS NOT chunk.ordinal
   OR chunk.generation IS NOT manifest.generation
   OR chunk.payload_stack_id IS NOT chunk.stack_id
   OR chunk.tree_stack_id IS NOT chunk.stack_id
   OR chunk.next_ordinal IS NOT CASE
       WHEN chunk.ordinal + 1 < manifest.stack_count THEN chunk.ordinal + 1 ELSE NULL END
   OR stack.stack_id IS NOT chunk.stack_id
   OR chunk.files_length IS NOT chunk.stack_files_length
   OR chunk.branch_count IS NOT chunk.stack_files_length - 1
   OR chunk.files_length = 0;

INSERT OR IGNORE INTO review_analysis_invalid
SELECT chunk.analysis_id
FROM review_analysis_chunk_scalars AS chunk
LEFT JOIN (
    SELECT analysis_id, ordinal, COUNT(*) AS entry_count
    FROM review_analysis_chunk_file_index GROUP BY analysis_id, ordinal
) AS files ON files.analysis_id = chunk.analysis_id AND files.ordinal = chunk.ordinal
LEFT JOIN (
    SELECT analysis_id, ordinal, COUNT(*) AS entry_count
    FROM review_analysis_stack_file_index GROUP BY analysis_id, ordinal
) AS stack_files ON stack_files.analysis_id = chunk.analysis_id
  AND stack_files.ordinal = chunk.ordinal
WHERE COALESCE(files.entry_count, 0) != chunk.files_length
   OR COALESCE(stack_files.entry_count, 0) != chunk.stack_files_length;

INSERT OR IGNORE INTO review_analysis_invalid
SELECT analysis_id FROM review_analysis_chunk_file_index
WHERE file_type != 'object' OR id_type IS NOT 'text'
   OR file_id IS NULL OR file_id = ''
   OR length(file_id) > 64 OR file_id GLOB '*[^a-z0-9-]*'
   OR file_id GLOB '-*' OR file_id GLOB '*-'
   OR path_type IS NOT 'text' OR file_path IS NULL OR file_path = '';
INSERT OR IGNORE INTO review_analysis_invalid
SELECT analysis_id FROM review_analysis_chunk_file_index
GROUP BY analysis_id, file_id HAVING COUNT(*) > 1;
INSERT OR IGNORE INTO review_analysis_invalid
SELECT analysis_id FROM review_analysis_chunk_file_index
GROUP BY analysis_id, file_path HAVING COUNT(*) > 1;
INSERT OR IGNORE INTO review_analysis_invalid
SELECT file.analysis_id
FROM review_analysis_chunk_file_index AS file
LEFT JOIN review_analysis_manifest_file_index AS manifest_file
  ON manifest_file.analysis_id = file.analysis_id AND manifest_file.file_id = file.file_id
WHERE manifest_file.analysis_id IS NULL;
INSERT OR IGNORE INTO review_analysis_invalid
SELECT manifest_file.analysis_id
FROM review_analysis_manifest_file_index AS manifest_file
LEFT JOIN review_analysis_chunk_file_index AS file
  ON file.analysis_id = manifest_file.analysis_id AND file.file_id = manifest_file.file_id
WHERE file.analysis_id IS NULL;

INSERT OR IGNORE INTO review_analysis_invalid
SELECT analysis_id FROM review_analysis_stack_file_index
WHERE id_type != 'text' OR file_id IS NULL OR file_id = ''
   OR length(file_id) > 64 OR file_id GLOB '*[^a-z0-9-]*'
   OR file_id GLOB '-*' OR file_id GLOB '*-';
INSERT OR IGNORE INTO review_analysis_invalid
SELECT analysis_id FROM review_analysis_stack_file_index
GROUP BY analysis_id, ordinal, file_id HAVING COUNT(*) > 1;
INSERT OR IGNORE INTO review_analysis_invalid
SELECT stack_file.analysis_id
FROM review_analysis_stack_file_index AS stack_file
LEFT JOIN review_analysis_chunk_file_index AS file
  ON file.analysis_id = stack_file.analysis_id AND file.ordinal = stack_file.ordinal
 AND file.file_id = stack_file.file_id
WHERE file.analysis_id IS NULL;

DELETE FROM review_analysis
WHERE id IN (SELECT analysis_id FROM review_analysis_invalid);

UPDATE review_analysis
SET generation = (
    SELECT manifest.generation FROM review_analysis_manifest_scalars AS manifest
    WHERE manifest.analysis_id = review_analysis.id
);

UPDATE review_analysis
SET order_rule_digest = (
    SELECT manifest.rule_digest FROM review_analysis_manifest_scalars AS manifest
    WHERE manifest.analysis_id = review_analysis.id
);

INSERT INTO review_analysis_file_index (review_analysis_id, file_id, ordinal)
SELECT file.analysis_id, file.file_id, file.ordinal
FROM review_analysis_chunk_file_index AS file
JOIN review_analysis AS analysis ON analysis.id = file.analysis_id;

DROP TABLE review_analysis_invalid;
DROP TABLE review_analysis_stack_file_index;
DROP TABLE review_analysis_chunk_file_index;
DROP TABLE review_analysis_chunk_scalars;
DROP TABLE review_analysis_manifest_tree_index;
DROP TABLE review_analysis_manifest_file_index;
DROP TABLE review_analysis_manifest_stack_index;
DROP TABLE review_analysis_manifest_scalars;
