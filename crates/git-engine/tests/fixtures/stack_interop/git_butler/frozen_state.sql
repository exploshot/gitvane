PRAGMA foreign_keys=OFF;
BEGIN TRANSACTION;
CREATE TABLE __diesel_schema_migrations (
       version VARCHAR(50) PRIMARY KEY NOT NULL,
       run_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP
);
INSERT INTO __diesel_schema_migrations VALUES('20250526145725','2026-09-17 15:34:21');
INSERT INTO __diesel_schema_migrations VALUES('20250529110746','2026-09-17 15:34:21');
INSERT INTO __diesel_schema_migrations VALUES('20250530112246','2026-09-17 15:34:21');
INSERT INTO __diesel_schema_migrations VALUES('20250603111503','2026-09-17 15:34:21');
INSERT INTO __diesel_schema_migrations VALUES('20250607113323','2026-09-17 15:34:21');
INSERT INTO __diesel_schema_migrations VALUES('20250616090656','2026-09-17 15:34:21');
INSERT INTO __diesel_schema_migrations VALUES('20250619181700','2026-09-17 15:34:21');
INSERT INTO __diesel_schema_migrations VALUES('20250619192246','2026-09-17 15:34:21');
INSERT INTO __diesel_schema_migrations VALUES('20250703203544','2026-09-17 15:34:21');
INSERT INTO __diesel_schema_migrations VALUES('20250704130757','2026-09-17 15:34:21');
INSERT INTO __diesel_schema_migrations VALUES('20250717150441','2026-09-17 15:34:21');
INSERT INTO __diesel_schema_migrations VALUES('20250811130145','2026-09-17 15:34:21');
INSERT INTO __diesel_schema_migrations VALUES('20250812093543','2026-09-17 15:34:21');
INSERT INTO __diesel_schema_migrations VALUES('20250817195624','2026-09-17 15:34:21');
INSERT INTO __diesel_schema_migrations VALUES('20250821095340','2026-09-17 15:34:21');
INSERT INTO __diesel_schema_migrations VALUES('20250821142109','2026-09-17 15:34:21');
INSERT INTO __diesel_schema_migrations VALUES('20251013092749','2026-09-17 15:34:21');
INSERT INTO __diesel_schema_migrations VALUES('20251014144801','2026-09-17 15:34:21');
INSERT INTO __diesel_schema_migrations VALUES('20251015105125','2026-09-17 15:34:21');
INSERT INTO __diesel_schema_migrations VALUES('20251015212443','2026-09-17 15:34:21');
INSERT INTO __diesel_schema_migrations VALUES('20251017092314','2026-09-17 15:34:21');
INSERT INTO __diesel_schema_migrations VALUES('20251106102333','2026-09-17 15:34:21');
INSERT INTO __diesel_schema_migrations VALUES('20251107134016','2026-09-17 15:34:21');
INSERT INTO __diesel_schema_migrations VALUES('20251110103940','2026-09-17 15:34:21');
INSERT INTO __diesel_schema_migrations VALUES('20260101223932','2026-09-17 15:34:21');
INSERT INTO __diesel_schema_migrations VALUES('20260105095934','2026-09-17 15:34:21');
INSERT INTO __diesel_schema_migrations VALUES('20260219130000','2026-09-17 15:34:21');
INSERT INTO __diesel_schema_migrations VALUES('20260407120000','2026-09-17 15:34:21');
INSERT INTO __diesel_schema_migrations VALUES('20260618093000','2026-09-17 15:34:21');
INSERT INTO __diesel_schema_migrations VALUES('20260624170000','2026-09-17 15:34:21');
INSERT INTO __diesel_schema_migrations VALUES('20260626120000','2026-09-17 15:34:21');
INSERT INTO __diesel_schema_migrations VALUES('20260626120100','2026-09-17 15:34:21');
INSERT INTO __diesel_schema_migrations VALUES('20260715120000','2026-09-17 15:34:21');
INSERT INTO __diesel_schema_migrations VALUES('20260715161258','2026-09-17 15:34:21');
INSERT INTO __diesel_schema_migrations VALUES('20260716175500','2026-09-17 15:34:21');
INSERT INTO __diesel_schema_migrations VALUES('20260805120000','2026-09-17 15:34:21');
CREATE TABLE `vb_state`(
	`id` INTEGER PRIMARY KEY CHECK (`id` = 1),
	`initialized` INTEGER NOT NULL DEFAULT 0,
	`default_target_remote_name` TEXT,
	`default_target_branch_name` TEXT,
	`default_target_remote_url` TEXT,
	`default_target_sha` TEXT,
	`default_target_push_remote_name` TEXT,
	`last_pushed_base_sha` TEXT,
	`toml_last_seen_mtime_ns` INTEGER,
	`toml_last_seen_sha256` TEXT
);
INSERT INTO vb_state VALUES(1,1,NULL,NULL,NULL,NULL,NULL,NULL,1789659956997946869,'a2935dbd749ca1b78e8f95b9cd7fe607a0b55be94ec9cce20fca69060d81d366');
CREATE TABLE `vb_stacks`(
	`id` TEXT NOT NULL PRIMARY KEY,
	`source_refname` TEXT,
	`upstream_remote_name` TEXT,
	`upstream_branch_name` TEXT,
	`sort_order` INTEGER NOT NULL,
	`in_workspace` INTEGER NOT NULL,
	`legacy_name` TEXT NOT NULL DEFAULT '',
	`legacy_notes` TEXT NOT NULL DEFAULT '',
	`legacy_ownership` TEXT NOT NULL DEFAULT '',
	`legacy_allow_rebasing` INTEGER NOT NULL DEFAULT 1,
	`legacy_post_commits` INTEGER NOT NULL DEFAULT 0,
	`legacy_tree_sha` TEXT NOT NULL DEFAULT '0000000000000000000000000000000000000000',
	`legacy_head_sha` TEXT NOT NULL DEFAULT '0000000000000000000000000000000000000000',
	`legacy_created_timestamp_ms` TEXT NOT NULL DEFAULT '0',
	`legacy_updated_timestamp_ms` TEXT NOT NULL DEFAULT '0'
);
INSERT INTO vb_stacks VALUES('ee65939d-f328-4896-9b72-3240b9e4fbda',NULL,NULL,NULL,0,0,'','','',1,0,'0000000000000000000000000000000000000000','0000000000000000000000000000000000000000','0','0');
CREATE TABLE `vb_stack_heads`(
	`stack_id` TEXT NOT NULL,
	`position` INTEGER NOT NULL,
	`name` TEXT NOT NULL,
	`head_sha` TEXT NOT NULL,
	`pr_number` INTEGER,
	`archived` INTEGER NOT NULL DEFAULT 0,
	`review_id` TEXT,
	PRIMARY KEY(`stack_id`, `position`),
	FOREIGN KEY(`stack_id`) REFERENCES `vb_stacks`(`id`) ON DELETE CASCADE
);
INSERT INTO vb_stack_heads VALUES('ee65939d-f328-4896-9b72-3240b9e4fbda',0,'lane-a','b4f8bcd7803fdffecb746059f65a0a38cb9f7809',NULL,0,NULL);
INSERT INTO vb_stack_heads VALUES('ee65939d-f328-4896-9b72-3240b9e4fbda',1,'lane-b','250d44ac583afcf47970f8ab6231f0424d97ac95',NULL,0,NULL);
INSERT INTO vb_stack_heads VALUES('ee65939d-f328-4896-9b72-3240b9e4fbda',2,'lane-c2','5db61fc92388404390e0ce869e9ec35446a6763e',NULL,0,NULL);
CREATE INDEX `idx_vb_stacks_sort_order` ON `vb_stacks`(`sort_order`);
CREATE INDEX `idx_vb_stacks_in_workspace` ON `vb_stacks`(`in_workspace`);
CREATE INDEX `idx_vb_stack_heads_stack_id` ON `vb_stack_heads`(`stack_id`);
COMMIT;
