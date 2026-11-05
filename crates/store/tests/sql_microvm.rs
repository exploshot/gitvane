use diesel::prelude::*;
use diesel::sql_types::Text;
use diesel_migrations::MigrationHarness;
use shared_errors::microvm::ResidueKind;
use shared_errors::{Error, MicroVmRefusal, MicroVmStage, TeardownResidue};
use shared_types::agent_runtime::{
    AgentRun, AgentRunId, IsolationClass, RunAttempt, RunGroupId, RunKind, RunState,
    WorktreeDisposition,
};
use shared_types::microvm::{GuestArchitecture, MicroVmState, SessionDescription};
use shared_types::user_guest_layer::UserLayerAttachment;
use store::{
    AgentRunRecord, AgentRunRepository, MIGRATIONS, MicroVmRepository, NewMicroVmRecord,
    open_migrated, sql_database_path, sql_schema,
};

use crate::sql_support::{open_in, revert_after, scratch, user_table_names};

const GUEST_DIGEST: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SIDECAR_DIGEST: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const EXPECTED_UNSETTLED: usize = 2;
const DETAIL_LIMIT: u32 = 1;
const OLD_USER_LAYER_DIGEST: &str =
    "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
const NEW_USER_LAYER_DIGEST: &str =
    "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";
const MULTI_SESSION_SEED: u8 = 23;
const EARLIER_SESSION_MS: i64 = 1;
const EXPECTED_COLUMNS: usize = 14;
const MICROVM_MIGRATION_VERSION: &str = "00000000000063";
const OAUTH_MIGRATION_VERSION: &str = "00000000000064";
const SOURCE_WORKTREE_MIGRATION_VERSION: &str = "00000000000075";
const SOURCE_WORKTREE: &str = "/scratch/source-worktree";
const SET_SOURCE_WORKTREE: &str = "UPDATE agent_runs SET source_worktree_path = ? WHERE run_id = ?";
const EXPECTED_UPDATED_RUNS: usize = 1;
const SESSION_COLUMNS: &str = "SELECT name FROM pragma_table_info('microvm_sessions') ORDER BY cid";
const RESIDUE_COLUMNS: &str = "SELECT name FROM pragma_table_info('microvm_residue') ORDER BY cid";
const ROLLED_BACK_RUN: &str = "SELECT task_ref FROM agent_runs WHERE run_id = ?";
const MICROVM_TABLES: [&str; 2] = ["microvm_sessions", "microvm_residue"];

#[derive(QueryableByName)]
struct ColumnName {
    #[diesel(sql_type = Text)]
    name: String,
}

#[derive(QueryableByName)]
struct RolledBackRun {
    #[diesel(sql_type = Text)]
    task_ref: String,
}

fn agent_run(seed: u8) -> AgentRunRecord {
    AgentRunRecord {
        run: AgentRun {
            run_id: AgentRunId::from_bytes([seed; 16]),
            run_group_id: RunGroupId::new("microvm-tests".to_owned()).expect("run group"),
            repository_id: "repository:microvm".to_owned(),
            display_name: None,
            provider: None,
            ticket_ref: None,
            worktree_id: None,
            worktree_path: None,
            kind: RunKind::LocalTask,
            state: RunState::Queued,
            required_isolation: IsolationClass::MicroVm,
            actual_isolation: None,
            attempt: RunAttempt::new(0),
            revision: 0,
            disposition: WorktreeDisposition::None,
            failure: None,
            waiting_reset_at_ms: None,
            created_at_ms: 1,
            updated_at_ms: 1,
        },
        resume_session_id: None,
        source_worktree_path: None,
        task_ref: format!("microvm-{seed}"),
        input: None,
        worktree_admin_identity: None,
        lease_id: None,
        lease_fence: None,
        owner_instance_id: None,
        ended_at_ms: None,
    }
}

fn record(connection: &mut SqliteConnection, seed: u8) -> NewMicroVmRecord {
    let run = agent_run(seed);
    AgentRunRepository::insert(connection, &run).expect("agent run inserted");
    NewMicroVmRecord {
        session: SessionDescription::new(
            run.run.run_id,
            IsolationClass::MicroVm,
            GuestArchitecture::X86_64,
            GUEST_DIGEST.to_owned(),
        )
        .expect("session description"),
        run_fence: u64::from(seed),
        sidecar_digest: Some(SIDECAR_DIGEST.to_owned()),
        process_identity: format!("process-{seed}"),
        scratch_path: format!("/scratch/{seed}"),
        worktree_identity: format!("worktree-{seed}"),
        user_layer: None,
    }
}

#[test]
fn microvm_session_requires_persisted_agent_run() {
    const RUN_SEED: u8 = 24;

    let directory = scratch();
    let mut connection = open_in(directory.path());
    let run = agent_run(RUN_SEED);
    let session = NewMicroVmRecord {
        session: SessionDescription::new(
            run.run.run_id,
            IsolationClass::MicroVm,
            GuestArchitecture::X86_64,
            GUEST_DIGEST.to_owned(),
        )
        .expect("session description"),
        run_fence: u64::from(RUN_SEED),
        sidecar_digest: Some(SIDECAR_DIGEST.to_owned()),
        process_identity: "process-parent-check".to_owned(),
        scratch_path: "/scratch/parent-check".to_owned(),
        worktree_identity: "worktree-parent-check".to_owned(),
        user_layer: None,
    };
    assert!(matches!(
        MicroVmRepository::record_microvm_preparing(&mut connection, &session),
        Err(Error::Store { operation: "microvm_insert", table, .. }) if table == "microvm_sessions"
    ));
    AgentRunRepository::insert(&mut connection, &run).expect("persist parent run");
    MicroVmRepository::record_microvm_preparing(&mut connection, &session)
        .expect("persist child session");
    let rows = MicroVmRepository::list_unsettled_microvms(&mut connection).expect("sessions");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].session.run_id, run.run.run_id);
}

#[test]
fn migration_down_and_up_preserves_existing_agent_runs() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let full_tables = user_table_names(&mut connection);
    assert!(!full_tables.is_empty());
    revert_after(&mut connection, OAUTH_MIGRATION_VERSION);
    let run = agent_run(8);
    crate::sql_agent_runs::seed_run_without_source_worktree(&mut connection, &run);
    let new = NewMicroVmRecord {
        session: SessionDescription::new(
            run.run.run_id,
            IsolationClass::MicroVm,
            GuestArchitecture::X86_64,
            GUEST_DIGEST.to_owned(),
        )
        .expect("session description"),
        run_fence: 8,
        sidecar_digest: None,
        process_identity: "process-8".to_owned(),
        scratch_path: "/scratch/8".to_owned(),
        worktree_identity: "worktree-8".to_owned(),
        user_layer: None,
    };
    MicroVmRepository::record_microvm_preparing(&mut connection, &new)
        .expect("record before rollback");
    MicroVmRepository::record_microvm_residue(
        &mut connection,
        &new.session.session_id,
        &[TeardownResidue { kind: ResidueKind::Overlay, identifier: "overlay-8".to_owned() }],
    )
    .expect("residue before rollback");
    revert_after(&mut connection, OAUTH_MIGRATION_VERSION);
    let before_tables = user_table_names(&mut connection);
    assert_eq!(
        MICROVM_TABLES
            .iter()
            .filter(|table| before_tables.iter().any(|name| name.as_str() == **table))
            .count(),
        MICROVM_TABLES.len()
    );
    let reverted_oauth =
        connection.revert_last_migration(MIGRATIONS).expect("revert oauth migration");
    assert_eq!(reverted_oauth.to_string(), OAUTH_MIGRATION_VERSION);
    let reverted = connection.revert_last_migration(MIGRATIONS).expect("revert microvm migration");
    assert_eq!(reverted.to_string(), MICROVM_MIGRATION_VERSION);
    let after_tables = user_table_names(&mut connection);
    assert_eq!(before_tables.len(), after_tables.len() + MICROVM_TABLES.len());
    assert!(!after_tables.is_empty());
    assert_eq!(
        MICROVM_TABLES
            .iter()
            .filter(|table| after_tables.iter().any(|name| name.as_str() == **table))
            .count(),
        0
    );
    let surviving: RolledBackRun = diesel::sql_query(ROLLED_BACK_RUN)
        .bind::<Text, _>(run.run.run_id.to_hex())
        .get_result(&mut connection)
        .expect("run survived rollback");
    assert_eq!(surviving.task_ref, run.task_ref);
    let applied = connection.run_next_migration(MIGRATIONS).expect("apply microvm migration");
    assert_eq!(applied.to_string(), MICROVM_MIGRATION_VERSION);
    let applied_oauth = connection.run_next_migration(MIGRATIONS).expect("apply oauth migration");
    assert_eq!(applied_oauth.to_string(), OAUTH_MIGRATION_VERSION);
    loop {
        let applied = connection.run_next_migration(MIGRATIONS).expect("restore later migration");
        if applied.to_string() == SOURCE_WORKTREE_MIGRATION_VERSION {
            break;
        }
    }
    let updated = diesel::sql_query(SET_SOURCE_WORKTREE)
        .bind::<Text, _>(SOURCE_WORKTREE)
        .bind::<Text, _>(run.run.run_id.to_hex())
        .execute(&mut connection)
        .expect("source worktree restored");
    assert_eq!(updated, EXPECTED_UPDATED_RUNS);
    connection.run_pending_migrations(MIGRATIONS).expect("restore later migrations");
    let mut run = run;
    run.source_worktree_path = Some(SOURCE_WORKTREE.to_owned());
    assert_eq!(
        AgentRunRepository::get(&mut connection, run.run.run_id).expect("run after migration"),
        run
    );
    assert_eq!(user_table_names(&mut connection), full_tables);
    assert!(
        MicroVmRepository::list_unsettled_microvms(&mut connection)
            .expect("no restored session")
            .is_empty()
    );
    MicroVmRepository::record_microvm_preparing(&mut connection, &new)
        .expect("record after migration");
}

#[test]
fn migrated_sqlite_round_trip_preserves_session_fields_and_residue() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let new = record(&mut connection, 1);
    MicroVmRepository::record_microvm_preparing(&mut connection, &new).expect("record preparing");
    let residue =
        TeardownResidue { kind: ResidueKind::Overlay, identifier: "overlay-1".to_owned() };
    MicroVmRepository::record_microvm_residue(
        &mut connection,
        &new.session.session_id,
        std::slice::from_ref(&residue),
    )
    .expect("record residue");
    let rows = MicroVmRepository::list_unsettled_microvms(&mut connection).expect("list rows");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].session, new.session);
    assert_eq!(rows[0].run_fence, new.run_fence);
    assert_eq!(rows[0].sidecar_digest, new.sidecar_digest);
    assert_eq!(rows[0].process_identity, new.process_identity);
    assert_eq!(rows[0].scratch_path, new.scratch_path);
    assert_eq!(rows[0].worktree_identity, new.worktree_identity);
    assert_eq!(rows[0].residue, vec![residue]);
    assert!(rows[0].updated_at_ms >= rows[0].created_at_ms);
}

#[test]
fn run_detail_preserves_the_attached_layer_after_selection_changes() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let mut old = record(&mut connection, 21);
    let mut new = record(&mut connection, 22);
    old.user_layer = Some(UserLayerAttachment {
        name: "old-tools".to_owned(),
        sha256: OLD_USER_LAYER_DIGEST.to_owned(),
    });
    new.user_layer = Some(UserLayerAttachment {
        name: "new-tools".to_owned(),
        sha256: NEW_USER_LAYER_DIGEST.to_owned(),
    });
    MicroVmRepository::record_microvm_preparing(&mut connection, &old).expect("old attachment");
    MicroVmRepository::record_microvm_preparing(&mut connection, &new).expect("new attachment");
    drop(connection);
    let store = store::open_app_sql_store(directory.path()).expect("store");
    let runtime =
        tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime");
    let old_detail = runtime
        .block_on(store.get_agent_run_detail(old.session.run_id, None, None, DETAIL_LIMIT))
        .expect("old detail");
    let new_detail = runtime
        .block_on(store.get_agent_run_detail(new.session.run_id, None, None, DETAIL_LIMIT))
        .expect("new detail");
    assert_eq!(old_detail.user_layer, old.user_layer);
    assert_eq!(new_detail.user_layer, new.user_layer);
}

#[test]
fn run_detail_uses_latest_session_attachment_for_same_run() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let mut earlier = record(&mut connection, MULTI_SESSION_SEED);
    earlier.user_layer = Some(UserLayerAttachment {
        name: "old-tools".to_owned(),
        sha256: OLD_USER_LAYER_DIGEST.to_owned(),
    });
    MicroVmRepository::record_microvm_preparing(&mut connection, &earlier)
        .expect("earlier attachment");
    diesel::update(sql_schema::microvm_sessions::table.find(earlier.session.session_id.as_str()))
        .set((
            sql_schema::microvm_sessions::created_at_ms.eq(EARLIER_SESSION_MS),
            sql_schema::microvm_sessions::updated_at_ms.eq(EARLIER_SESSION_MS),
        ))
        .execute(&mut connection)
        .expect("earlier session timestamp");
    let mut later = earlier.clone();
    later.session = SessionDescription::new(
        earlier.session.run_id,
        IsolationClass::MicroVm,
        GuestArchitecture::X86_64,
        GUEST_DIGEST.to_owned(),
    )
    .expect("later session description");
    later.user_layer = Some(UserLayerAttachment {
        name: "new-tools".to_owned(),
        sha256: NEW_USER_LAYER_DIGEST.to_owned(),
    });
    MicroVmRepository::record_microvm_preparing(&mut connection, &later).expect("later attachment");
    drop(connection);
    let store = store::open_app_sql_store(directory.path()).expect("store");
    let runtime =
        tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime");
    let detail = runtime
        .block_on(store.get_agent_run_detail(earlier.session.run_id, None, None, DETAIL_LIMIT))
        .expect("run detail");
    assert_eq!(detail.user_layer, later.user_layer);
}

#[test]
fn state_transition_uses_compare_and_swap_and_refuses_stale_state() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let new = record(&mut connection, 2);
    let id = &new.session.session_id;
    MicroVmRepository::record_microvm_preparing(&mut connection, &new).expect("record preparing");
    MicroVmRepository::transition_microvm_state(
        &mut connection,
        id,
        MicroVmState::Preparing,
        MicroVmState::Booting,
    )
    .expect("transition succeeds");
    let stale = MicroVmRepository::transition_microvm_state(
        &mut connection,
        id,
        MicroVmState::Preparing,
        MicroVmState::Booting,
    );
    assert!(matches!(
        stale,
        Err(Error::MicroVmRefused {
            stage: MicroVmStage::Reconcile,
            reason: MicroVmRefusal::StaleFence
        })
    ));
    let rows = MicroVmRepository::list_unsettled_microvms(&mut connection).expect("list rows");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].session.state, MicroVmState::Booting);
}

#[test]
fn reopen_preserves_unsettled_session_and_residue() {
    let directory = scratch();
    let path = sql_database_path(directory.path());
    let mut connection = open_migrated(&path).expect("open migrated");
    let new = record(&mut connection, 3);
    MicroVmRepository::record_microvm_preparing(&mut connection, &new).expect("record preparing");
    let residue = TeardownResidue { kind: ResidueKind::Socket, identifier: "socket-3".to_owned() };
    MicroVmRepository::record_microvm_residue(
        &mut connection,
        &new.session.session_id,
        std::slice::from_ref(&residue),
    )
    .expect("record residue");
    drop(connection);
    let mut reopened = open_migrated(&path).expect("reopen migrated");
    let rows =
        MicroVmRepository::list_unsettled_microvms(&mut reopened).expect("list after reopen");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].session.session_id, new.session.session_id);
    assert_eq!(rows[0].residue, vec![residue]);
}

#[test]
fn missing_session_id_returns_typed_miss() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let absent = SessionDescription::new(
        AgentRunId::from_bytes([4; 16]),
        IsolationClass::MicroVm,
        GuestArchitecture::Aarch64,
        GUEST_DIGEST.to_owned(),
    )
    .expect("session description");
    let result = MicroVmRepository::transition_microvm_state(
        &mut connection,
        &absent.session_id,
        MicroVmState::Preparing,
        MicroVmState::Booting,
    );
    assert!(matches!(result, Err(Error::RecordNotFound { table: "microvm_sessions", .. })));
    let residue = TeardownResidue { kind: ResidueKind::Record, identifier: "absent".to_owned() };
    let result =
        MicroVmRepository::record_microvm_residue(&mut connection, &absent.session_id, &[residue]);
    assert!(matches!(result, Err(Error::RecordNotFound { table: "microvm_sessions", .. })));
}

#[test]
fn list_returns_only_unsettled_rows() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let first = record(&mut connection, 5);
    let settled = record(&mut connection, 6);
    let failed = record(&mut connection, 7);
    let fixtures = [&first, &settled, &failed];
    for fixture in fixtures {
        MicroVmRepository::record_microvm_preparing(&mut connection, fixture)
            .expect("record preparing");
    }
    let population: i64 = sql_schema::microvm_sessions::table
        .count()
        .get_result(&mut connection)
        .expect("session population");
    assert_eq!(population, 3);
    let settled_id = &settled.session.session_id;
    for (expected, next) in [
        (MicroVmState::Preparing, MicroVmState::Booting),
        (MicroVmState::Booting, MicroVmState::Ready),
        (MicroVmState::Ready, MicroVmState::Stopping),
        (MicroVmState::Stopping, MicroVmState::Failed),
        (MicroVmState::Failed, MicroVmState::Stopping),
        (MicroVmState::Stopping, MicroVmState::Stopped),
    ] {
        MicroVmRepository::transition_microvm_state(&mut connection, settled_id, expected, next)
            .expect("settle session");
    }
    MicroVmRepository::transition_microvm_state(
        &mut connection,
        &failed.session.session_id,
        MicroVmState::Preparing,
        MicroVmState::Failed,
    )
    .expect("record failure");
    let rows = MicroVmRepository::list_unsettled_microvms(&mut connection).expect("list unsettled");
    assert_eq!(rows.len(), EXPECTED_UNSETTLED);
    assert!(rows.iter().any(|row| row.session.session_id == first.session.session_id));
    assert!(rows.iter().any(|row| row.session.session_id == failed.session.session_id));
    assert!(rows.iter().all(|row| row.session.session_id != settled.session.session_id));
}

#[test]
fn residue_blocks_settlement_until_reconciliation_clears_it() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let new = record(&mut connection, 9);
    let id = &new.session.session_id;
    MicroVmRepository::record_microvm_preparing(&mut connection, &new).expect("record preparing");
    let residue =
        TeardownResidue { kind: ResidueKind::VmProcess, identifier: "process-9".to_owned() };
    MicroVmRepository::record_microvm_residue(&mut connection, id, &[residue])
        .expect("record residue");
    for (expected, next) in [
        (MicroVmState::Preparing, MicroVmState::Booting),
        (MicroVmState::Booting, MicroVmState::Ready),
        (MicroVmState::Ready, MicroVmState::Stopping),
    ] {
        MicroVmRepository::transition_microvm_state(&mut connection, id, expected, next)
            .expect("transition");
    }
    let blocked = MicroVmRepository::transition_microvm_state(
        &mut connection,
        id,
        MicroVmState::Stopping,
        MicroVmState::Stopped,
    );
    assert!(matches!(blocked, Err(Error::MicroVmTeardown { .. })));
    MicroVmRepository::record_microvm_residue(&mut connection, id, &[]).expect("clear residue");
    MicroVmRepository::transition_microvm_state(
        &mut connection,
        id,
        MicroVmState::Stopping,
        MicroVmState::Stopped,
    )
    .expect("settle after reconciliation");
    let population: i64 = sql_schema::microvm_sessions::table
        .count()
        .get_result(&mut connection)
        .expect("session population");
    assert_eq!(population, 1);
    let rows = MicroVmRepository::list_unsettled_microvms(&mut connection).expect("list unsettled");
    assert!(rows.is_empty());
}

#[test]
fn schema_has_only_resource_columns_and_no_secret_column() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let session_columns: Vec<ColumnName> =
        diesel::sql_query(SESSION_COLUMNS).load(&mut connection).expect("session columns");
    let residue_columns: Vec<ColumnName> =
        diesel::sql_query(RESIDUE_COLUMNS).load(&mut connection).expect("residue columns");
    assert_eq!(session_columns.len(), EXPECTED_COLUMNS);
    assert_eq!(residue_columns.len(), 4);
    let session_names: Vec<&str> =
        session_columns.iter().map(|column| column.name.as_str()).collect();
    assert_eq!(
        session_names,
        vec![
            "session_id",
            "run_id",
            "run_fence",
            "architecture",
            "isolation_class",
            "state",
            "guest_digest",
            "sidecar_digest",
            "process_identity",
            "scratch_path",
            "worktree_identity",
            "created_at_ms",
            "updated_at_ms",
            "oauth_revoked_at_ms",
        ]
    );
    let residue_names: Vec<&str> =
        residue_columns.iter().map(|column| column.name.as_str()).collect();
    assert_eq!(residue_names, vec!["session_id", "kind", "identifier", "observed_at_ms"]);
}

#[test]
fn profile_revocation_is_durable_without_persisting_payload() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let new = record(&mut connection, 9);
    MicroVmRepository::record_microvm_preparing(&mut connection, &new).expect("preparing");
    MicroVmRepository::record_microvm_profile_revoked(&mut connection, &new.session.session_id)
        .expect("revoked");
    let rows = MicroVmRepository::list_unsettled_microvms(&mut connection).expect("list");
    assert_eq!(rows.len(), 1);
    assert!(rows[0].oauth_revoked_at_ms.is_some());
    assert_eq!(rows[0].process_identity, new.process_identity);
}

#[test]
fn session_record_lookup_is_keyed_and_includes_residue() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let new = record(&mut connection, 11);
    let id = &new.session.session_id;
    assert!(MicroVmRepository::get_microvm_record(&mut connection, id).expect("lookup").is_none());
    MicroVmRepository::record_microvm_preparing(&mut connection, &new).expect("preparing");
    let residue =
        TeardownResidue { kind: ResidueKind::Overlay, identifier: id.as_str().to_owned() };
    MicroVmRepository::record_microvm_residue(&mut connection, id, std::slice::from_ref(&residue))
        .expect("residue");
    let stored = MicroVmRepository::get_microvm_record(&mut connection, id)
        .expect("lookup")
        .expect("session record");
    assert_eq!(stored.session.state, MicroVmState::Preparing);
    assert_eq!(stored.scratch_path, new.scratch_path);
    assert_eq!(stored.residue, vec![residue]);
}

#[test]
fn process_identity_is_persisted_before_and_during_boot() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let new = record(&mut connection, 10);
    let id = &new.session.session_id;
    MicroVmRepository::record_microvm_preparing(&mut connection, &new).expect("preparing");
    let preparing_identity = serde_json::json!({
        "session_id": id.as_str(),
        "run_fence": new.run_fence,
        "backend": format!("pid:{}", std::process::id()),
    })
    .to_string();
    MicroVmRepository::record_microvm_process_identity(&mut connection, id, &preparing_identity)
        .expect("prelaunch identity");
    let rows = MicroVmRepository::list_unsettled_microvms(&mut connection).expect("prelaunch rows");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].session.state, MicroVmState::Preparing);
    assert_eq!(rows[0].process_identity, preparing_identity);
    MicroVmRepository::transition_microvm_state(
        &mut connection,
        id,
        MicroVmState::Preparing,
        MicroVmState::Booting,
    )
    .expect("booting");
    let identity = r#"{"vm":{"pid":42,"start_ticks":100},"runtime_directory":"/private/runtime"}"#;
    MicroVmRepository::record_microvm_process_identity(&mut connection, id, identity)
        .expect("identity");
    let rows = MicroVmRepository::list_unsettled_microvms(&mut connection).expect("rows");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].process_identity, identity);
    MicroVmRepository::transition_microvm_state(
        &mut connection,
        id,
        MicroVmState::Booting,
        MicroVmState::Ready,
    )
    .expect("ready");
    assert!(matches!(
        MicroVmRepository::record_microvm_process_identity(&mut connection, id, "replacement"),
        Err(Error::MicroVmRefused { reason: MicroVmRefusal::StaleFence, .. })
    ));
}

#[test]
fn stopped_process_proof_requires_matching_identity_and_stop_state() {
    const SEED: u8 = 25;
    const STOPPED_IDENTITY: &str = "stopped-process-proof";
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let new = record(&mut connection, SEED);
    let id = &new.session.session_id;
    MicroVmRepository::record_microvm_preparing(&mut connection, &new).expect("preparing");
    assert!(matches!(
        MicroVmRepository::record_microvm_process_exited(
            &mut connection,
            id,
            &new.process_identity,
            STOPPED_IDENTITY
        ),
        Err(Error::MicroVmRefused { reason: MicroVmRefusal::StaleFence, .. })
    ));
    MicroVmRepository::transition_microvm_state(
        &mut connection,
        id,
        MicroVmState::Preparing,
        MicroVmState::Failed,
    )
    .expect("failed");
    assert!(matches!(
        MicroVmRepository::record_microvm_process_exited(
            &mut connection,
            id,
            "different-process",
            STOPPED_IDENTITY
        ),
        Err(Error::MicroVmRefused { reason: MicroVmRefusal::StaleFence, .. })
    ));
    MicroVmRepository::record_microvm_process_exited(
        &mut connection,
        id,
        &new.process_identity,
        STOPPED_IDENTITY,
    )
    .expect("persist exit proof");
    drop(connection);
    let mut reopened = open_in(directory.path());
    let rows = MicroVmRepository::list_unsettled_microvms(&mut reopened).expect("persisted rows");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].process_identity, STOPPED_IDENTITY);
}
