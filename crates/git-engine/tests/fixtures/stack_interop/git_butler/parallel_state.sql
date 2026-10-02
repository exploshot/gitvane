BEGIN TRANSACTION;
CREATE TABLE __diesel_schema_migrations (
       version VARCHAR(50) PRIMARY KEY NOT NULL,
       run_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP
);
INSERT INTO "__diesel_schema_migrations" VALUES('20250526145725','2026-09-24 18:58:49');
INSERT INTO "__diesel_schema_migrations" VALUES('20250529110746','2026-09-24 18:58:49');
INSERT INTO "__diesel_schema_migrations" VALUES('20250530112246','2026-09-24 18:58:49');
INSERT INTO "__diesel_schema_migrations" VALUES('20250603111503','2026-09-24 18:58:49');
INSERT INTO "__diesel_schema_migrations" VALUES('20250607113323','2026-09-24 18:58:49');
INSERT INTO "__diesel_schema_migrations" VALUES('20250616090656','2026-09-24 18:58:49');
INSERT INTO "__diesel_schema_migrations" VALUES('20250619181700','2026-09-24 18:58:49');
INSERT INTO "__diesel_schema_migrations" VALUES('20250619192246','2026-09-24 18:58:49');
INSERT INTO "__diesel_schema_migrations" VALUES('20250703203544','2026-09-24 18:58:49');
INSERT INTO "__diesel_schema_migrations" VALUES('20250704130757','2026-09-24 18:58:49');
INSERT INTO "__diesel_schema_migrations" VALUES('20250717150441','2026-09-24 18:58:49');
INSERT INTO "__diesel_schema_migrations" VALUES('20250811130145','2026-09-24 18:58:49');
INSERT INTO "__diesel_schema_migrations" VALUES('20250812093543','2026-09-24 18:58:49');
INSERT INTO "__diesel_schema_migrations" VALUES('20250817195624','2026-09-24 18:58:49');
INSERT INTO "__diesel_schema_migrations" VALUES('20250821095340','2026-09-24 18:58:49');
INSERT INTO "__diesel_schema_migrations" VALUES('20250821142109','2026-09-24 18:58:49');
INSERT INTO "__diesel_schema_migrations" VALUES('20251013092749','2026-09-24 18:58:49');
INSERT INTO "__diesel_schema_migrations" VALUES('20251014144801','2026-09-24 18:58:49');
INSERT INTO "__diesel_schema_migrations" VALUES('20251015105125','2026-09-24 18:58:49');
INSERT INTO "__diesel_schema_migrations" VALUES('20251015212443','2026-09-24 18:58:49');
INSERT INTO "__diesel_schema_migrations" VALUES('20251017092314','2026-09-24 18:58:49');
INSERT INTO "__diesel_schema_migrations" VALUES('20251106102333','2026-09-24 18:58:49');
INSERT INTO "__diesel_schema_migrations" VALUES('20251107134016','2026-09-24 18:58:49');
INSERT INTO "__diesel_schema_migrations" VALUES('20251110103940','2026-09-24 18:58:49');
INSERT INTO "__diesel_schema_migrations" VALUES('20260101223932','2026-09-24 18:58:49');
INSERT INTO "__diesel_schema_migrations" VALUES('20260105095934','2026-09-24 18:58:49');
INSERT INTO "__diesel_schema_migrations" VALUES('20260219130000','2026-09-24 18:58:49');
INSERT INTO "__diesel_schema_migrations" VALUES('20260407120000','2026-09-24 18:58:49');
INSERT INTO "__diesel_schema_migrations" VALUES('20260618093000','2026-09-24 18:58:49');
INSERT INTO "__diesel_schema_migrations" VALUES('20260624170000','2026-09-24 18:58:49');
INSERT INTO "__diesel_schema_migrations" VALUES('20260626120000','2026-09-24 18:58:49');
INSERT INTO "__diesel_schema_migrations" VALUES('20260626120100','2026-09-24 18:58:49');
INSERT INTO "__diesel_schema_migrations" VALUES('20260715120000','2026-09-24 18:58:49');
INSERT INTO "__diesel_schema_migrations" VALUES('20260715161258','2026-09-24 18:58:49');
INSERT INTO "__diesel_schema_migrations" VALUES('20260716175500','2026-09-24 18:58:49');
INSERT INTO "__diesel_schema_migrations" VALUES('20260805120000','2026-09-24 18:58:49');
CREATE TABLE `branch_order`(
    `branch_ref_name` TEXT NOT NULL PRIMARY KEY,
    `parent_ref_name` TEXT UNIQUE,
    CHECK (`parent_ref_name` IS NULL OR `branch_ref_name` != `parent_ref_name`)
);
INSERT INTO "branch_order" VALUES('refs/heads/capture-beta-top','refs/heads/capture-beta');
INSERT INTO "branch_order" VALUES('refs/heads/capture-beta',NULL);
INSERT INTO "branch_order" VALUES('refs/heads/capture-alpha-top','refs/heads/capture-alpha');
INSERT INTO "branch_order" VALUES('refs/heads/capture-alpha',NULL);
CREATE TABLE `butler_actions`(
	`id` TEXT NOT NULL PRIMARY KEY,
	`created_at` TIMESTAMP NOT NULL,
	`handler` TEXT NOT NULL,
	`snapshot_before` TEXT NOT NULL,
	`snapshot_after` TEXT NOT NULL,
	`response` TEXT,
	`error` TEXT
, `external_summary` TEXT NOT NULL, `external_prompt` TEXT, `source` TEXT);
CREATE TABLE `ci_checks`(
	`id` BIGINT NOT NULL PRIMARY KEY,
	`name` TEXT NOT NULL,
	`output_summary` TEXT NOT NULL,
	`output_text` TEXT NOT NULL,
	`output_title` TEXT NOT NULL,
	`started_at` TIMESTAMP,
	`status_type` TEXT NOT NULL,
	`status_conclusion` TEXT,
	`status_completed_at` TIMESTAMP,
	`head_sha` TEXT NOT NULL,
	`url` TEXT NOT NULL,
	`html_url` TEXT NOT NULL,
	`details_url` TEXT NOT NULL,
	`pull_requests` TEXT NOT NULL,
	`reference` TEXT NOT NULL,
	`last_sync_at` TIMESTAMP NOT NULL,
	`struct_version` INTEGER NOT NULL
);
CREATE TABLE `claude_messages`(
	`id` TEXT NOT NULL PRIMARY KEY,
	`session_id` TEXT NOT NULL REFERENCES claude_sessions(id),
	`created_at` TIMESTAMP NOT NULL,
	`content_type` TEXT NOT NULL,
	`content` TEXT NOT NULL
);
CREATE TABLE `claude_permission_requests`(
	`id` TEXT NOT NULL PRIMARY KEY,
	`created_at` TIMESTAMP NOT NULL,
	`updated_at` TIMESTAMP NOT NULL,
	`tool_name` TEXT NOT NULL,
	`input` TEXT NOT NULL,
	`decision` TEXT, `use_wildcard` BOOLEAN NOT NULL DEFAULT 0);
CREATE TABLE `claude_sessions`(
	`id` TEXT NOT NULL PRIMARY KEY,
	`current_id` TEXT NOT NULL UNIQUE,
	`created_at` TIMESTAMP NOT NULL,
	`updated_at` TIMESTAMP NOT NULL
, in_gui BOOLEAN NOT NULL DEFAULT FALSE, session_ids TEXT NOT NULL DEFAULT '[]', approved_permissions TEXT NOT NULL DEFAULT '[]', denied_permissions TEXT NOT NULL DEFAULT '[]');
CREATE TABLE `fetch_status`(
	`singleton` INTEGER NOT NULL PRIMARY KEY CHECK (`singleton` = 1),
	`last_attempted_ms` INTEGER NOT NULL,
	`last_successful_ms` INTEGER,
	`last_error` TEXT
);
CREATE TABLE `file_write_locks`(
	`path` TEXT NOT NULL PRIMARY KEY,
	`created_at` TIMESTAMP NOT NULL,
	`owner` TEXT NOT NULL
);
CREATE TABLE `forge_reviews`(
	`html_url` TEXT NOT NULL,
	`number` BIGINT NOT NULL PRIMARY KEY,
	`title` TEXT NOT NULL,
	`body` TEXT,
	`author` TEXT,
	`labels` TEXT NOT NULL,
	`draft` BOOL NOT NULL,
	`source_branch` TEXT NOT NULL,
	`target_branch` TEXT NOT NULL,
	`sha` TEXT NOT NULL,
	`created_at` TIMESTAMP,
	`modified_at` TIMESTAMP,
	`merged_at` TIMESTAMP,
	`closed_at` TIMESTAMP,
	`repository_ssh_url` TEXT,
	`repository_https_url` TEXT,
	`repo_owner` TEXT,
	`reviewers` TEXT NOT NULL,
	`unit_symbol` TEXT NOT NULL,
	`last_sync_at` TIMESTAMP NOT NULL,
	`struct_version` INTEGER NOT NULL
, `head_repo_is_fork` BOOL NOT NULL DEFAULT FALSE, `integration_commit_shas` TEXT NOT NULL DEFAULT '[]', `auto_merge_enabled` BOOL NOT NULL DEFAULT FALSE);
CREATE TABLE `gerrit_metadata`(
	`change_id` TEXT NOT NULL PRIMARY KEY,
	`commit_id` TEXT NOT NULL,
	`review_url` TEXT NOT NULL,
	`created_at` TIMESTAMP NOT NULL,
	`updated_at` TIMESTAMP NOT NULL
);
CREATE TABLE `hunk_assignments`(
	`hunk_header` TEXT,
	`path` TEXT NOT NULL,
	`path_bytes` BINARY NOT NULL,
	`stack_id` TEXT,
	`id` TEXT, `branch_ref` BINARY,
	PRIMARY KEY(`path`, `hunk_header`)
);
CREATE TABLE `vb_branch_targets`(
	`stack_id` TEXT NOT NULL PRIMARY KEY,
	`remote_name` TEXT NOT NULL,
	`branch_name` TEXT NOT NULL,
	`remote_url` TEXT NOT NULL,
	`sha` TEXT NOT NULL,
	`push_remote_name` TEXT,
	FOREIGN KEY(`stack_id`) REFERENCES `vb_stacks`(`id`) ON DELETE CASCADE
);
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
INSERT INTO "vb_stack_heads" VALUES('b1b35fcc-80b2-4c06-8b5f-140ba30b3062',0,'capture-beta','be678f998f9a728a93415a3812e0bed6042553ea',NULL,0,NULL);
INSERT INTO "vb_stack_heads" VALUES('b1b35fcc-80b2-4c06-8b5f-140ba30b3062',1,'capture-beta-top','a2636753467bcdce7965ed276d420f02450c03a8',NULL,0,NULL);
INSERT INTO "vb_stack_heads" VALUES('f7bd43a9-799f-4cec-b889-bb04b6d40483',0,'capture-alpha','be678f998f9a728a93415a3812e0bed6042553ea',NULL,0,NULL);
INSERT INTO "vb_stack_heads" VALUES('f7bd43a9-799f-4cec-b889-bb04b6d40483',1,'capture-alpha-top','7c41417e4b605a0b419eec1c38259aed8a9f19de',NULL,0,NULL);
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
INSERT INTO "vb_stacks" VALUES('b1b35fcc-80b2-4c06-8b5f-140ba30b3062',NULL,NULL,NULL,0,1,'','','',1,0,'0000000000000000000000000000000000000000','0000000000000000000000000000000000000000','0','0');
INSERT INTO "vb_stacks" VALUES('f7bd43a9-799f-4cec-b889-bb04b6d40483',NULL,NULL,NULL,1,1,'','','',1,0,'0000000000000000000000000000000000000000','0000000000000000000000000000000000000000','0','0');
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
INSERT INTO "vb_state" VALUES(1,1,NULL,NULL,NULL,NULL,NULL,NULL,1790276375657055125,'d7ff79fd8909d3a9837a7dddf60bcb92b4eb4775bf28d68a7bb4e6559bb097b4');
CREATE TABLE `workflows`(
	`id` TEXT NOT NULL PRIMARY KEY,
	`created_at` TIMESTAMP NOT NULL,
	`kind` TEXT NOT NULL,
	`triggered_by` TEXT NOT NULL,
	`status` TEXT NOT NULL,
	`input_commits` TEXT NOT NULL,
	`output_commits` TEXT NOT NULL,
	`summary` TEXT
);
CREATE TABLE `worktree_adoption`(
	`id` INTEGER PRIMARY KEY CHECK (`id` = 1),
	`adopted_at` TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP
);
CREATE TABLE `worktree_meta`(
	`name` BLOB NOT NULL PRIMARY KEY,
	`archived` BOOL NOT NULL DEFAULT FALSE
);
CREATE INDEX `idx_butler_actions_created_at` ON `butler_actions`(`created_at`);
CREATE INDEX index_claude_sessions_on_current_id ON claude_sessions (current_id);
CREATE INDEX index_claude_messages_on_session_id ON claude_messages (session_id);
CREATE INDEX index_claude_messages_on_created_at ON claude_messages (created_at);
CREATE INDEX `idx_ci_checks_reference` ON `ci_checks`(`reference`);
CREATE INDEX `idx_vb_stacks_sort_order` ON `vb_stacks`(`sort_order`);
CREATE INDEX `idx_vb_stacks_in_workspace` ON `vb_stacks`(`in_workspace`);
CREATE INDEX `idx_vb_stack_heads_stack_id` ON `vb_stack_heads`(`stack_id`);
CREATE INDEX `idx_branch_order_parent_ref_name` ON `branch_order`(`parent_ref_name`);
COMMIT;
