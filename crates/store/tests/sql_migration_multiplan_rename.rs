use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel_migrations::MigrationHarness;
use shared_types::flow::{
    FlowExecution, FlowExecutionState, FlowNodeExecution, FlowNodeState, MultiplanFlowApproval,
};
use store::{MIGRATIONS, create_flow, get_flow_execution, sql_schema};

use crate::sql_flows::{definition, execution};
use crate::sql_support::{
    applied_migration_versions, legacy_count, legacy_execute, open_in, revert_after, scratch,
    user_table_names,
};

const RENAME_VERSION: &str = "00000000000132";
const PREVIOUS_VERSION: &str = "00000000000131";
const RENAMED_TABLES: [&str; 9] = [
    "multiplan",
    "multiplan_group",
    "multiplan_pr",
    "multiplan_dependency",
    "multiplan_question",
    "multiplan_decision",
    "multiplan_approval",
    "multiplan_read_mark",
    "multiplan_build_window",
];
const LEGACY_AUTHOR_PREFIX: &str = "programme-author:";
const AUTHOR_PREFIX: &str = "multiplan-author:";
const LEGACY_APPROVAL_KEY: &str = "\"programmeApproval\"";
const LEGACY_MULTIPLAN_KEY: &str = "\"programmeId\"";
const APPROVAL_KEY: &str = "\"multiplanApproval\"";
const MULTIPLAN_KEY: &str = "\"multiplanId\"";
const BUILD_ID_KEY: &str = "\"multiplanBuildLocalPrId\"";
const GATED_EXECUTIONS: i64 = 3;
const RECORDED_EXECUTION: &str = "11111111111111111111111111111111";
const AUTHORED_EXECUTION: &str = "22222222222222222222222222222222";
const FRESH_EXECUTION: &str = "33333333333333333333333333333333";
const PLAIN_EXECUTION: &str = "44444444444444444444444444444444";
const RECORDED_BUILD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const AUTHORED_BUILD: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const APPROVED_HASH: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
const BASE_OID: &str = "dddddddddddddddddddddddddddddddddddddddd";
const AUTHORED_RUN: &str = "0123456789abcdef0123456789abcdef";
const PLAIN_RUN: &str = "fedcba9876543210fedcba9876543210";
const SHA256_HEX_BYTES: usize = 64;
const MULTIPLAN_ID: &str = "plan-1";
const PR_ID: &str = "pr-1";
const SEED_ROWS: &str = r#"
    INSERT INTO multiplan (id, title, revision, content_hash, repository_ids_json, created_at_ms, updated_at_ms)
    VALUES ('plan-1', 'Release', 1, 'plan-hash', '[]', 1, 2);
    INSERT INTO multiplan_group (id, multiplan_id, label, sort_order)
    VALUES ('group-1', 'plan-1', 'Foundation', 0);
    INSERT INTO multiplan_pr (id, multiplan_id, key, local_branch_ref, repository_id, group_id, title, status, ci, content_hash, steps_json, verify_checks_json, size, updated_at_ms)
    VALUES ('pr-1', 'plan-1', 'local-one', 'refs/heads/local-one', 'repository', 'group-1', 'First', 'waits-you', 'unknown', 'first-hash', '[]', '[]', 'S', 2);
"#;

#[test]
fn rename_migration_carries_rows_from_the_old_tables_into_the_new_ones() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, PREVIOUS_VERSION);
    let applied = applied_migration_versions(&mut connection);
    assert_eq!(applied.last().map(String::as_str), Some(PREVIOUS_VERSION));
    let before = user_table_names(&mut connection);
    assert!(RENAMED_TABLES.iter().all(|table| !before.iter().any(|name| name == table)));
    assert_eq!(legacy_count(&mut connection, "multiplan"), 0);

    connection.batch_execute(&crate::sql_support::legacy_sql(SEED_ROWS)).expect("seed old tables");
    assert_eq!(legacy_count(&mut connection, "multiplan_pr"), 1);

    let migrated = connection.run_next_migration(MIGRATIONS).expect("apply rename");
    assert_eq!(migrated.to_string(), RENAME_VERSION);
    let after = user_table_names(&mut connection);
    assert_eq!(after.len(), before.len());
    assert!(RENAMED_TABLES.iter().all(|table| after.iter().any(|name| name == table)));
    let titles: Vec<String> = sql_schema::multiplan::table
        .select(sql_schema::multiplan::title)
        .load(&mut connection)
        .expect("renamed row");
    assert_eq!(titles, ["Release"]);
    let pr_plans: Vec<String> = sql_schema::multiplan_pr::table
        .select(sql_schema::multiplan_pr::multiplan_id)
        .load(&mut connection)
        .expect("renamed column");
    assert_eq!(pr_plans, ["plan-1"]);

    let restored = connection.revert_last_migration(MIGRATIONS).expect("revert rename again");
    assert_eq!(restored.to_string(), RENAME_VERSION);
    assert_eq!(legacy_count(&mut connection, "multiplan_pr"), 1);
    assert_eq!(legacy_execute(&mut connection, "DELETE FROM multiplan"), 1);
}

fn gated_execution(id: &str, recorded: Vec<String>) -> FlowExecution {
    let flow = definition();
    let mut seeded = execution(&flow, id.to_owned(), 1, FlowExecutionState::Running);
    seeded.package.multiplan_approval = Some(MultiplanFlowApproval {
        multiplan_id: MULTIPLAN_ID.to_owned(),
        pr_id: PR_ID.to_owned(),
        approved_content_hash: APPROVED_HASH.to_owned(),
    });
    seeded.nodes = vec![FlowNodeExecution {
        node_id: "worker".to_owned(),
        state: FlowNodeState::Running,
        attempts: 1,
        started_at_ms: Some(1),
        finished_at_ms: None,
        agent_run_ids: Vec::new(),
        local_pull_request_ids: recorded,
        review_verdicts: Vec::new(),
        gate_results: Vec::new(),
    }];
    seeded
}

fn legacy_execution_json(seeded: &FlowExecution) -> String {
    serde_json::to_string(seeded)
        .expect("serialize execution")
        .replace(APPROVAL_KEY, LEGACY_APPROVAL_KEY)
        .replace(MULTIPLAN_KEY, LEGACY_MULTIPLAN_KEY)
}

fn insert_legacy_execution(connection: &mut SqliteConnection, seeded: &FlowExecution) {
    use sql_schema::flow_executions::dsl;

    diesel::insert_into(dsl::flow_executions)
        .values((
            dsl::id.eq(&seeded.id),
            dsl::flow_id.eq(&seeded.flow_id),
            dsl::created_at_ms.eq(seeded.created_at_ms),
            dsl::revision.eq(0_i64),
            dsl::execution_json.eq(legacy_execution_json(seeded)),
        ))
        .execute(connection)
        .expect("seed legacy execution");
}

fn seed_runs(connection: &mut SqliteConnection) {
    let runs = [
        (AUTHORED_RUN, format!("{LEGACY_AUTHOR_PREFIX}{AUTHORED_BUILD}:{BASE_OID}:Build")),
        (PLAIN_RUN, format!("author:{BASE_OID}:Plain")),
    ];
    for (run_id, task) in runs {
        connection
            .batch_execute(&format!(
                "INSERT INTO agent_runs (run_id, run_group_id, repository_id, kind, task_ref, state, required_isolation, attempt, revision, disposition, created_at_ms, updated_at_ms) VALUES ('{run_id}', 'group', 'repo', 'local_task', '{task}', 'running', 'micro_vm', 0, 0, 'active', 1, 1)"
            ))
            .expect("seed agent run");
    }
    for (run_id, execution_id) in
        [(AUTHORED_RUN, AUTHORED_EXECUTION), (PLAIN_RUN, RECORDED_EXECUTION)]
    {
        connection
            .batch_execute(&format!(
                "INSERT INTO flow_execution_agent_runs (run_id, execution_id) VALUES ('{run_id}', '{execution_id}')"
            ))
            .expect("seed execution link");
    }
}

fn executions_containing(connection: &mut SqliteConnection, key: &str) -> i64 {
    use sql_schema::flow_executions::dsl;

    dsl::flow_executions
        .filter(dsl::execution_json.like(format!("%{key}%")))
        .count()
        .get_result(connection)
        .expect("count executions")
}

fn task_ref(connection: &mut SqliteConnection, run_id: &str) -> String {
    use sql_schema::agent_runs::dsl;

    dsl::agent_runs
        .filter(dsl::run_id.eq(run_id))
        .select(dsl::task_ref)
        .get_result(connection)
        .expect("task ref")
}

fn is_sha256_hex(value: &str) -> bool {
    value.len() == SHA256_HEX_BYTES
        && value.bytes().all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

#[test]
fn rename_migration_rewrites_stored_approvals_build_ids_and_author_task_refs() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, PREVIOUS_VERSION);
    let flow = definition();
    create_flow(&mut connection, &flow).expect("create flow");
    insert_legacy_execution(
        &mut connection,
        &gated_execution(RECORDED_EXECUTION, vec![RECORDED_BUILD.to_owned()]),
    );
    insert_legacy_execution(&mut connection, &gated_execution(AUTHORED_EXECUTION, Vec::new()));
    insert_legacy_execution(&mut connection, &gated_execution(FRESH_EXECUTION, Vec::new()));
    insert_legacy_execution(
        &mut connection,
        &execution(&flow, PLAIN_EXECUTION.to_owned(), 1, FlowExecutionState::Running),
    );
    seed_runs(&mut connection);
    assert_eq!(executions_containing(&mut connection, LEGACY_APPROVAL_KEY), GATED_EXECUTIONS);
    assert_eq!(executions_containing(&mut connection, LEGACY_MULTIPLAN_KEY), GATED_EXECUTIONS);
    assert_eq!(executions_containing(&mut connection, APPROVAL_KEY), 0);
    let legacy_task = task_ref(&mut connection, AUTHORED_RUN);
    assert!(legacy_task.starts_with(LEGACY_AUTHOR_PREFIX));
    let plain_task = task_ref(&mut connection, PLAIN_RUN);

    let migrated = connection.run_next_migration(MIGRATIONS).expect("apply rename");
    assert_eq!(migrated.to_string(), RENAME_VERSION);
    assert_eq!(executions_containing(&mut connection, LEGACY_APPROVAL_KEY), 0);
    assert_eq!(executions_containing(&mut connection, APPROVAL_KEY), GATED_EXECUTIONS);
    assert_eq!(executions_containing(&mut connection, BUILD_ID_KEY), GATED_EXECUTIONS);
    let mut builds = Vec::new();
    for id in [RECORDED_EXECUTION, AUTHORED_EXECUTION, FRESH_EXECUTION] {
        let stored = get_flow_execution(&mut connection, id).expect("migrated execution");
        let gate = stored.package.multiplan_approval.expect("migrated gate");
        assert_eq!(gate.multiplan_id, MULTIPLAN_ID);
        assert_eq!(gate.pr_id, PR_ID);
        assert_eq!(gate.approved_content_hash, APPROVED_HASH);
        let build = stored.multiplan_build_local_pr_id.expect("migrated build id");
        assert!(is_sha256_hex(&build));
        builds.push(build);
    }
    assert_eq!(builds.len(), 3);
    assert_eq!(builds[0], RECORDED_BUILD);
    assert_eq!(builds[1], AUTHORED_BUILD);
    assert_ne!(builds[2], RECORDED_BUILD);
    assert_ne!(builds[2], AUTHORED_BUILD);
    let plain = get_flow_execution(&mut connection, PLAIN_EXECUTION).expect("plain execution");
    assert_eq!(plain.package.multiplan_approval, None);
    assert_eq!(plain.multiplan_build_local_pr_id, None);
    let rewritten = task_ref(&mut connection, AUTHORED_RUN);
    assert_eq!(rewritten, format!("{AUTHOR_PREFIX}{AUTHORED_BUILD}:{BASE_OID}:Build"));
    assert_eq!(task_ref(&mut connection, PLAIN_RUN), plain_task);

    let restored = connection.revert_last_migration(MIGRATIONS).expect("revert rename again");
    assert_eq!(restored.to_string(), RENAME_VERSION);
    assert_eq!(executions_containing(&mut connection, LEGACY_APPROVAL_KEY), GATED_EXECUTIONS);
    assert_eq!(executions_containing(&mut connection, LEGACY_MULTIPLAN_KEY), GATED_EXECUTIONS);
    assert_eq!(executions_containing(&mut connection, APPROVAL_KEY), 0);
    assert_eq!(executions_containing(&mut connection, BUILD_ID_KEY), 0);
    assert_eq!(task_ref(&mut connection, AUTHORED_RUN), legacy_task);
    assert_eq!(task_ref(&mut connection, PLAIN_RUN), plain_task);
}
