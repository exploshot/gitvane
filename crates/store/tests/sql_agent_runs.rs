use std::sync::{Arc, Barrier};

use diesel::migration::MigrationSource;
use diesel::prelude::*;
use diesel_migrations::MigrationHarness;
use shared_errors::{AgentRunError, Error};
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, AgentRunStep, IsolationClass, RunAttempt, RunGroupId, RunKind, RunState,
    RunStepKind, RunStepState, WorktreeDisposition,
};
use store::{AgentRunRecord, AgentRunRepository, MIGRATIONS, open_migrated, sql_database_path};

use crate::sql_support::{applied_migration_versions, open_in, scratch, user_table_names};

const LATEST_VERSION: &str = "00000000000061";
const PREVIOUS_VERSION: &str = "00000000000060";
const MIGRATION_COUNT: usize = 61;
const EXPECTED_RUNS: usize = 2;
const EXPECTED_STEPS: usize = 5;
const PAGE_FIXTURE_FLOOR: i64 = 3;
const PAGE_SIZE: u32 = 2;
const REPOSITORY: &str = "repository:agent-runs";
const OTHER_REPOSITORY: &str = "repository:other";

fn record(seed: u8, repository_id: &str, created_at_ms: i64) -> AgentRunRecord {
    AgentRunRecord {
        run: AgentRun {
            run_id: AgentRunId::from_bytes([seed; 16]),
            run_group_id: RunGroupId::new("group".to_owned()).expect("valid group"),
            repository_id: repository_id.to_owned(),
            worktree_id: None,
            worktree_path: None,
            kind: RunKind::LocalTask,
            state: RunState::Queued,
            required_isolation: IsolationClass::DirectProcess,
            actual_isolation: None,
            attempt: RunAttempt::new(0),
            revision: 0,
            disposition: WorktreeDisposition::None,
            failure: None,
            created_at_ms,
            updated_at_ms: created_at_ms,
        },
        task_ref: format!("task-{seed}"),
        worktree_admin_identity: None,
        lease_id: None,
        lease_fence: None,
        owner_instance_id: None,
        ended_at_ms: None,
    }
}

fn advance(
    current: &AgentRunRecord,
    state: RunState,
    kind: RunStepKind,
    sequence: u64,
) -> (AgentRunRecord, AgentRunStep) {
    let mut next = current.clone();
    next.run.state = state;
    next.run.revision += 1;
    next.run.updated_at_ms += 1;
    let step = AgentRunStep {
        run_id: next.run.run_id,
        sequence,
        event_sequence: 0,
        attempt: next.run.attempt,
        revision: next.run.revision,
        run_state: state,
        kind,
        state: RunStepState::Succeeded,
        started_at_ms: next.run.updated_at_ms,
        finished_at_ms: Some(next.run.updated_at_ms),
        failure: None,
    };
    (next, step)
}

#[test]
fn agent_run_migration_up_down_preserves_rows() {
    let embedded = MigrationSource::<diesel::sqlite::Sqlite>::migrations(&MIGRATIONS)
        .expect("embedded migrations");
    assert_eq!(embedded.len(), MIGRATION_COUNT);
    let versions: Vec<String> =
        embedded.iter().map(|entry| entry.name().version().to_string()).collect();
    let expected_versions: Vec<String> =
        (1..=MIGRATION_COUNT).map(|version| format!("{version:014}")).collect();
    assert_eq!(versions, expected_versions);
    assert_eq!(versions.last().map(String::as_str), Some(LATEST_VERSION));

    let directory = scratch();
    let mut connection = open_in(directory.path());
    let reverted = connection.revert_last_migration(MIGRATIONS).expect("revert agent runs");
    assert_eq!(reverted.to_string(), LATEST_VERSION);
    let before_versions = applied_migration_versions(&mut connection);
    assert_eq!(before_versions.len(), MIGRATION_COUNT - 1);
    assert_eq!(before_versions.last().map(String::as_str), Some(PREVIOUS_VERSION));
    let before_tables = user_table_names(&mut connection);
    assert!(before_tables.len() > 1);
    diesel::sql_query(
        "INSERT INTO recent_repository (profile, path, opened_at) VALUES ('release', '/prior', 1)",
    )
    .execute(&mut connection)
    .expect("existing row inserted");

    let applied = connection.run_next_migration(MIGRATIONS).expect("apply agent runs");
    assert_eq!(applied.to_string(), LATEST_VERSION);
    let after_tables = user_table_names(&mut connection);
    assert_eq!(after_tables.len(), before_tables.len() + 2);
    assert!(after_tables.iter().any(|table| table == "agent_runs"));
    assert!(after_tables.iter().any(|table| table == "agent_run_steps"));

    let first = record(1, REPOSITORY, 10);
    let second = record(2, REPOSITORY, 20);
    let fixtures = [&first, &second];
    assert_eq!(fixtures.len(), EXPECTED_RUNS);
    for fixture in fixtures {
        AgentRunRepository::insert(&mut connection, fixture).expect("run inserted");
    }
    let (first_preparing, first_step) =
        advance(&first, RunState::Preparing, RunStepKind::Admission, 2);
    AgentRunRepository::transition(
        &mut connection,
        first.run.run_id,
        0,
        &first_preparing,
        &first_step,
    )
    .expect("first transition");
    let (first_running, second_step) =
        advance(&first_preparing, RunState::Running, RunStepKind::RunnerStart, 3);
    AgentRunRepository::transition(
        &mut connection,
        first.run.run_id,
        1,
        &first_running,
        &second_step,
    )
    .expect("second transition");
    let (second_preparing, third_step) =
        advance(&second, RunState::Preparing, RunStepKind::Admission, 2);
    AgentRunRepository::transition(
        &mut connection,
        second.run.run_id,
        0,
        &second_preparing,
        &third_step,
    )
    .expect("third transition");

    let run_rows =
        AgentRunRepository::list(&mut connection, REPOSITORY, None, 10).expect("runs read");
    assert_eq!(run_rows.rows.len(), EXPECTED_RUNS);
    let first_steps = AgentRunRepository::steps_since(&mut connection, first.run.run_id, 0, 10)
        .expect("first steps");
    let second_steps = AgentRunRepository::steps_since(&mut connection, second.run.run_id, 0, 10)
        .expect("second steps");
    assert_eq!(first_steps.len() + second_steps.len(), EXPECTED_STEPS);
    assert_eq!(first_steps[0].run_state, RunState::Queued);
    assert_eq!(first_steps[1].kind, RunStepKind::Admission);
    assert_eq!(first_steps[2].kind, RunStepKind::RunnerStart);
    assert_eq!(second_steps[0].run_state, RunState::Queued);
    assert_eq!(second_steps[1].kind, RunStepKind::Admission);
    assert_eq!(
        AgentRunRepository::get(&mut connection, first.run.run_id).expect("run read"),
        first_running
    );

    let reverted = connection.revert_last_migration(MIGRATIONS).expect("revert agent runs again");
    assert_eq!(reverted.to_string(), LATEST_VERSION);
    assert_eq!(user_table_names(&mut connection), before_tables);
    let retained: String =
        diesel::sql_query("SELECT path FROM recent_repository WHERE path = '/prior'")
            .get_result::<PathRow>(&mut connection)
            .expect("prior row retained")
            .path;
    assert_eq!(retained, "/prior");
}

#[derive(QueryableByName)]
struct PathRow {
    #[diesel(sql_type = diesel::sql_types::Text)]
    path: String,
}

#[test]
fn agent_run_cas_rejects_stale_revision() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let initial = record(3, REPOSITORY, 30);
    AgentRunRepository::insert(&mut connection, &initial).expect("run inserted");
    drop(connection);

    let barrier = Arc::new(Barrier::new(2));
    let path = sql_database_path(directory.path());
    let writers = (0..2)
        .map(|_| {
            let barrier = Arc::clone(&barrier);
            let path = path.clone();
            let initial = initial.clone();
            std::thread::spawn(move || {
                let mut connection = open_migrated(&path).expect("writer opened");
                let (next, step) =
                    advance(&initial, RunState::Preparing, RunStepKind::Admission, 2);
                barrier.wait();
                AgentRunRepository::transition(&mut connection, initial.run.run_id, 0, &next, &step)
            })
        })
        .collect::<Vec<_>>();
    assert_eq!(writers.len(), 2);
    let results = writers
        .into_iter()
        .map(|writer| writer.join().expect("writer completed"))
        .collect::<Vec<_>>();
    assert_eq!(results.len(), 2);
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|result| matches!(
                result,
                Err(Error::AgentRun { reason: AgentRunError::RevisionConflict { .. } })
            ))
            .count(),
        1
    );

    let mut connection = open_migrated(&path).expect("reopened store");
    let current =
        AgentRunRepository::get(&mut connection, initial.run.run_id).expect("current run");
    assert_eq!(current.run.revision, 1);
    let steps = AgentRunRepository::steps_since(&mut connection, initial.run.run_id, 0, 10)
        .expect("committed steps");
    assert_eq!(steps.len(), 2);
    assert_eq!(steps[0].sequence, 1);
    assert_eq!(steps[1].sequence, 2);
}

#[test]
fn agent_run_pages_and_reconcile_reads_have_population() {
    use store::sql_schema::agent_runs;

    let directory = scratch();
    let mut connection = open_in(directory.path());
    for (seed, timestamp) in [(4, 40), (5, 50), (6, 60)] {
        AgentRunRepository::insert(&mut connection, &record(seed, REPOSITORY, timestamp))
            .expect("page row inserted");
    }
    AgentRunRepository::insert(&mut connection, &record(7, OTHER_REPOSITORY, 70))
        .expect("other repository inserted");
    let population: i64 = agent_runs::table
        .filter(agent_runs::repository_id.eq(REPOSITORY))
        .count()
        .get_result(&mut connection)
        .expect("runtime population");
    assert!(population >= PAGE_FIXTURE_FLOOR);

    let first =
        AgentRunRepository::list(&mut connection, REPOSITORY, None, PAGE_SIZE).expect("first page");
    assert_eq!(first.rows.len(), PAGE_SIZE as usize);
    let cursor = first.next_cursor.as_deref().expect("next cursor");
    let second = AgentRunRepository::list(&mut connection, REPOSITORY, Some(cursor), PAGE_SIZE)
        .expect("second page");
    assert_eq!(second.rows.len(), 1);
    assert!(second.next_cursor.is_none());
    let ids = first.rows.iter().chain(second.rows.iter()).map(|run| run.run_id).collect::<Vec<_>>();
    assert_eq!(ids.len() as i64, population);
    assert_eq!(ids, [6, 5, 4].map(|seed| AgentRunId::from_bytes([seed; 16])));

    let current = AgentRunRepository::get(&mut connection, AgentRunId::from_bytes([5; 16]))
        .expect("run for recovery block");
    let (blocked, step) = advance(&current, RunState::RecoveryBlocked, RunStepKind::Reconcile, 2);
    AgentRunRepository::transition(&mut connection, current.run.run_id, 0, &blocked, &step)
        .expect("recovery blocked");
    let paused_id = AgentRunId::from_bytes([4; 16]);
    let mut pausing = AgentRunRepository::get(&mut connection, paused_id).expect("pause candidate");
    for (sequence, state, kind) in [
        (2, RunState::Preparing, RunStepKind::Admission),
        (3, RunState::Running, RunStepKind::RunnerStart),
        (4, RunState::Pausing, RunStepKind::Pause),
        (5, RunState::Paused, RunStepKind::Pause),
    ] {
        let (next, step) = advance(&pausing, state, kind, sequence);
        AgentRunRepository::transition(
            &mut connection,
            paused_id,
            pausing.run.revision,
            &next,
            &step,
        )
        .expect("pause transition");
        pausing = next;
    }
    let terminal_id = AgentRunId::from_bytes([6; 16]);
    let mut cancelling =
        AgentRunRepository::get(&mut connection, terminal_id).expect("cancel candidate");
    for (sequence, state) in [(2, RunState::Cancelling), (3, RunState::Cancelled)] {
        let (next, step) = advance(&cancelling, state, RunStepKind::Stop, sequence);
        AgentRunRepository::transition(
            &mut connection,
            terminal_id,
            cancelling.run.revision,
            &next,
            &step,
        )
        .expect("cancel transition");
        cancelling = next;
    }
    let reconcile = AgentRunRepository::list_reconcile(&mut connection, None, PAGE_SIZE)
        .expect("reconcile page");
    let reconcile_population: i64 = agent_runs::table
        .filter(agent_runs::state.ne("completed"))
        .filter(agent_runs::state.ne("failed"))
        .filter(agent_runs::state.ne("cancelled"))
        .count()
        .get_result(&mut connection)
        .expect("reconcile population");
    assert!(reconcile_population >= PAGE_FIXTURE_FLOOR);
    assert_eq!(reconcile.rows.len(), PAGE_SIZE as usize);
    let cursor = reconcile.next_cursor.as_deref().expect("reconcile cursor");
    let remainder = AgentRunRepository::list_reconcile(&mut connection, Some(cursor), PAGE_SIZE)
        .expect("reconcile remainder");
    assert_eq!(reconcile.rows.len() + remainder.rows.len(), reconcile_population as usize);
    assert!(
        reconcile
            .rows
            .iter()
            .chain(remainder.rows.iter())
            .all(|record| record.task_ref.starts_with("task-"))
    );
    assert!(
        reconcile
            .rows
            .iter()
            .chain(remainder.rows.iter())
            .any(|record| record.run.state == RunState::RecoveryBlocked)
    );
    assert!(
        reconcile
            .rows
            .iter()
            .chain(remainder.rows.iter())
            .any(|record| record.run.state == RunState::Paused)
    );
    assert!(
        reconcile
            .rows
            .iter()
            .chain(remainder.rows.iter())
            .all(|record| record.run.state != RunState::Cancelled)
    );

    let events = AgentRunRepository::events_since(&mut connection, REPOSITORY, 0, PAGE_SIZE)
        .expect("events");
    assert_eq!(events.len(), PAGE_SIZE as usize);
    assert_eq!(events[0].run_id, AgentRunId::from_bytes([4; 16]));
    assert_eq!(events[1].run_id, current.run.run_id);
    assert!(events[0].sequence > 0);
    assert!(events[0].sequence < events[1].sequence);
    let replay = AgentRunRepository::events_since(
        &mut connection,
        REPOSITORY,
        events[1].sequence,
        PAGE_SIZE,
    )
    .expect("event replay");
    assert_eq!(replay.len(), PAGE_SIZE as usize);
    assert!(replay[0].sequence > events[1].sequence);
}
