use diesel::prelude::*;
use diesel::sql_types::{Nullable, Text};
use diesel_migrations::MigrationHarness;
use shared_types::preview::{
    PREVIEW_SCHEMA_VERSION, PreviewCapabilities, PreviewCommand, PreviewIdentity,
    PreviewLocalAuthorization, PreviewPhase, PreviewProposal, PreviewProposalLayer,
    PreviewReadiness, PreviewStopReason, resolve_preview_proposal,
};
use shared_types::repository_configuration::{ConfigurationScope, ResolutionContext};
use store::open_app_sql_store;

use crate::sql_support::{
    PROVIDER_REPOSITORY_ID_SEED, PULL_REQUEST_ID_SEED, open_in, pull_request, revert_after,
    scratch, seed_chain, seeded_oid,
};

const REVISION: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const AFTER_REVISION: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const IMAGE: &str = "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SECRET_VALUE: &str = "not-a-persisted-secret";
const REPLACEMENT_SECRET_REF: &str = "keychain:replacement";
const PREVIEW_CONFIGURATION_MIGRATION: &str = "00000000000095";
const PREVIEW_RUNNING_MIGRATION: &str = "00000000000099";
const PREVIEW_RUNNING_REPOSITORY: &str = "preview-running";
const PREVIEW_READY_REPOSITORY: &str = "preview-ready";
const PREVIEW_RUNNING_WORKTREE: &str = "/tmp/preview-running-worktree";
const PREVIEW_PROVIDER_REPOSITORY: &str = "preview-provider";
const PREVIEW_PULL_REQUEST: &str = "preview-pull-request";
const PREVIEW_GENERATION: i64 = 1;
const PREVIEW_CLEANUP_ERROR: i32 = 0;
const VM_SESSION_ID: &str = "0123456789abcdef0123456789abcdef";
const VM_PROVIDER_ID: &str = "11111111111111111111111111111111";
const VM_PULL_ID: &str = "22222222222222222222222222222222";
const LARGE_LAYER_POPULATION: usize = 40;
const LARGE_LAYER_ARGUMENT_BYTES: usize = 2048;

#[derive(QueryableByName)]
struct StoredSettings {
    #[diesel(sql_type = Text)]
    proposal_json: String,
    #[diesel(sql_type = Nullable<Text>)]
    local_authorization_json: Option<String>,
}

fn identity(repository: &str, provider: &str, pull_request: &str) -> PreviewIdentity {
    PreviewIdentity {
        repository_identity: repository.to_owned(),
        provider_repository_id: provider.to_owned(),
        pull_request_id: pull_request.to_owned(),
        revision: REVISION.to_owned(),
    }
}

fn proposal() -> PreviewProposal {
    PreviewProposal {
        schema_version: PREVIEW_SCHEMA_VERSION,
        project_root: "web".to_owned(),
        image: IMAGE.to_owned(),
        toolchain: "node20".to_owned(),
        install: PreviewCommand { executable: "npm".to_owned(), args: vec!["ci".to_owned()] },
        start: PreviewCommand { executable: "npm".to_owned(), args: vec!["run".to_owned()] },
        readiness: PreviewReadiness { port: 3000, route: "/health".to_owned() },
        capabilities: PreviewCapabilities { browser: true, screenshots: true, interaction: false },
        requirements: Vec::new(),
    }
}

fn put_proposal(
    store: &store::SqlStore,
    identity: PreviewIdentity,
    proposal: PreviewProposal,
) -> shared_errors::Result<()> {
    let layers = vec![PreviewProposalLayer {
        scope: ConfigurationScope::Repository,
        proposal: proposal.clone(),
    }];
    store.put_preview_layers(identity, layers, proposal)
}

fn authorization(proposal: &PreviewProposal) -> PreviewLocalAuthorization {
    PreviewLocalAuthorization {
        proposal_sha256: proposal.digest().expect("digest"),
        secret_refs: vec!["keychain:test_preview".to_owned().try_into().expect("reference")],
        allowed_requirements: Vec::new(),
    }
}

#[test]
fn running_phase_migration_rollback_preserves_sessions_as_starting() {
    use store::sql_schema::preview_sessions::dsl;

    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, PREVIEW_RUNNING_MIGRATION);
    let reverted = connection
        .revert_last_migration(store::MIGRATIONS)
        .expect("revert running phase migration");
    assert_eq!(reverted.to_string(), PREVIEW_RUNNING_MIGRATION);
    let applied =
        connection.run_next_migration(store::MIGRATIONS).expect("apply running phase migration");
    assert_eq!(applied.to_string(), PREVIEW_RUNNING_MIGRATION);

    let sessions = [
        (PREVIEW_RUNNING_REPOSITORY, "running", Some(PREVIEW_RUNNING_WORKTREE)),
        (PREVIEW_READY_REPOSITORY, "ready", None),
    ];
    for (repository, phase, worktree_path) in sessions {
        let inserted = diesel::insert_into(dsl::preview_sessions)
            .values((
                dsl::repository_identity.eq(repository),
                dsl::provider_repository_id.eq(PREVIEW_PROVIDER_REPOSITORY),
                dsl::pull_request_id.eq(PREVIEW_PULL_REQUEST),
                dsl::revision.eq(REVISION),
                dsl::generation.eq(PREVIEW_GENERATION),
                dsl::phase.eq(phase),
                dsl::connection.eq("connected"),
                dsl::cleanup_error.eq(PREVIEW_CLEANUP_ERROR),
                dsl::worktree_path.eq(worktree_path),
            ))
            .execute(&mut connection)
            .expect("seed preview session");
        assert_eq!(inserted, 1);
    }

    let before: Vec<(String, String, Option<String>)> = dsl::preview_sessions
        .order(dsl::repository_identity.asc())
        .select((dsl::repository_identity, dsl::phase, dsl::worktree_path))
        .load(&mut connection)
        .expect("sessions before rollback");
    assert_eq!(before.len(), sessions.len());

    let reverted =
        connection.revert_last_migration(store::MIGRATIONS).expect("rollback running phase");
    assert_eq!(reverted.to_string(), PREVIEW_RUNNING_MIGRATION);
    let after: Vec<(String, String, Option<String>)> = dsl::preview_sessions
        .order(dsl::repository_identity.asc())
        .select((dsl::repository_identity, dsl::phase, dsl::worktree_path))
        .load(&mut connection)
        .expect("sessions after rollback");
    assert_eq!(after.len(), before.len());
    assert_eq!(
        after,
        [
            (PREVIEW_READY_REPOSITORY.to_owned(), "ready".to_owned(), None),
            (
                PREVIEW_RUNNING_REPOSITORY.to_owned(),
                "starting".to_owned(),
                Some(PREVIEW_RUNNING_WORKTREE.to_owned()),
            ),
        ]
    );
}

#[test]
fn preview_vm_ownership_is_durable_until_reconciled() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let identity = identity("directory:1:2", VM_PROVIDER_ID, VM_PULL_ID);
    let configured = proposal();
    put_proposal(&store, identity.clone(), configured.clone()).expect("proposal");
    store
        .set_preview_authorization(identity.clone(), authorization(&configured))
        .expect("authorization");
    let session = store.begin_preview_session(identity.clone()).expect("session");
    store
        .advance_preview_session(
            identity.clone(),
            session.generation,
            PreviewPhase::Starting,
            None,
            None,
            false,
        )
        .expect("starting");
    let share_path = directory.path().join("gitvane-preview-owned");
    let scratch_path = directory.path().join(VM_SESSION_ID).join("scratch.raw");
    store
        .record_preview_vm(
            identity.clone(),
            session.generation,
            VM_SESSION_ID.to_owned(),
            share_path.to_str().expect("share path").to_owned(),
            scratch_path.to_str().expect("scratch path").to_owned(),
        )
        .expect("record ownership");
    store
        .record_preview_vm_process(
            identity.clone(),
            session.generation,
            VM_SESSION_ID.to_owned(),
            Some("process proof".to_owned()),
        )
        .expect("record process");
    drop(store);
    let reopened = open_app_sql_store(directory.path()).expect("reopen store");
    let records = reopened.list_preview_recovery_vms().expect("ownership");
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].identity, identity);
    assert_eq!(records[0].generation, session.generation);
    assert_eq!(records[0].session_id, VM_SESSION_ID);
    assert_eq!(records[0].share_path, share_path.to_str().expect("share path"));
    assert_eq!(records[0].scratch_path, scratch_path.to_str().expect("scratch path"));
    assert_eq!(records[0].process_identity.as_deref(), Some("process proof"));
    reopened.clear_preview_vm(identity, session.generation).expect("clear ownership");
    let settled = reopened.list_preview_recovery_vms().expect("settled ownership");
    assert_eq!(settled.len(), 0);
}

#[test]
fn scoped_proposals_remain_distinct_for_each_worktree_context() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let identity = identity(
        "directory:1:2",
        "11111111111111111111111111111111",
        "22222222222222222222222222222222",
    );
    let first_context = ResolutionContext {
        branch_name: None,
        worktree_identity: Some("worktree:first".to_owned()),
    };
    let second_context = ResolutionContext {
        branch_name: None,
        worktree_identity: Some("worktree:second".to_owned()),
    };
    let first = proposal();
    let mut second = proposal();
    second.start.args.push("second".to_owned());
    let layers = vec![
        PreviewProposalLayer {
            scope: ConfigurationScope::Worktree { worktree_identity: "worktree:first".to_owned() },
            proposal: first.clone(),
        },
        PreviewProposalLayer {
            scope: ConfigurationScope::Worktree { worktree_identity: "worktree:second".to_owned() },
            proposal: second.clone(),
        },
    ];
    assert_eq!(layers.len(), 2);
    store.put_preview_layers(identity.clone(), layers, first.clone()).expect("save layers");
    store
        .set_preview_authorization(identity.clone(), authorization(&first))
        .expect("authorize first");
    let loaded = store.get_preview_layers(identity).expect("load layers").expect("present");
    assert_eq!(loaded.len(), 2);
    let first_resolved =
        resolve_preview_proposal(&loaded, &first_context).expect("resolve first").expect("first");
    let second_resolved = resolve_preview_proposal(&loaded, &second_context)
        .expect("resolve second")
        .expect("second");
    assert_eq!(first_resolved, first);
    assert_eq!(second_resolved, second);
    assert!(authorization(&first).validate(&second_resolved).is_err());
}

#[test]
fn interrupted_session_keeps_worktree_identity_until_cleanup_is_recorded() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let identity = identity(
        "directory:1:2",
        "11111111111111111111111111111111",
        "22222222222222222222222222222222",
    );
    let proposal = proposal();
    put_proposal(&store, identity.clone(), proposal.clone()).expect("proposal");
    store.set_preview_authorization(identity.clone(), authorization(&proposal)).expect("authorize");
    let session = store.begin_preview_session(identity.clone()).expect("begin");
    store
        .record_preview_workspace(
            identity.clone(),
            session.generation,
            "/tmp/source/.git".to_owned(),
            "check-0123456789abcdef0123456789abcdef".to_owned(),
            "/tmp/gitvane-local-checks-v1/check-0123456789abcdef0123456789abcdef".to_owned(),
        )
        .expect("record workspace");
    let pending = store.list_preview_recovery_workspaces().expect("pending recovery");
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].identity, identity);
    assert_eq!(store.recover_preview_sessions().expect("recover unowned"), 0);
    assert_eq!(
        store.get_preview_session(identity.clone()).expect("load").expect("session").phase,
        PreviewPhase::Preparing
    );
    store.clear_preview_workspace(identity.clone(), session.generation).expect("cleanup recorded");
    assert_eq!(store.recover_preview_sessions().expect("recover"), 1);
    assert_eq!(
        store.get_preview_session(identity).expect("load").expect("session").phase,
        PreviewPhase::Stopped
    );
}

#[test]
fn snapshot_path_survives_restart_until_cleanup_is_recorded() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let identity = identity(
        "directory:1:2",
        "11111111111111111111111111111111",
        "22222222222222222222222222222222",
    );
    let proposal = proposal();
    put_proposal(&store, identity.clone(), proposal.clone()).expect("proposal");
    store.set_preview_authorization(identity.clone(), authorization(&proposal)).expect("authorize");
    let session = store.begin_preview_session(identity.clone()).expect("begin");
    let path = "/tmp/gitvane-preview-snapshots-v1/revision-abcdef";
    store
        .record_preview_snapshot(identity.clone(), session.generation, path.to_owned())
        .expect("record snapshot");
    let pending = store.list_preview_recovery_snapshots().expect("pending");
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].identity, identity);
    assert_eq!(pending[0].path, path);
    assert_eq!(store.recover_preview_sessions().expect("recover unowned"), 0);
    store.clear_preview_snapshot(identity.clone(), session.generation).expect("clear snapshot");
    assert_eq!(store.recover_preview_sessions().expect("recover"), 1);
    assert!(store.list_preview_recovery_snapshots().expect("cleared").is_empty());
}

#[test]
fn migration_preserves_existing_proposal_as_repository_scope() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    revert_after(&mut connection, PREVIEW_CONFIGURATION_MIGRATION);
    let identity = identity(
        "directory:1:2",
        "11111111111111111111111111111111",
        "22222222222222222222222222222222",
    );
    let proposal = proposal();
    diesel::sql_query(
        "INSERT INTO preview_settings (repository_identity, provider_repository_id, pull_request_id, revision, schema_version, proposal_json) VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind::<Text, _>(&identity.repository_identity)
    .bind::<Text, _>(&identity.provider_repository_id)
    .bind::<Text, _>(&identity.pull_request_id)
    .bind::<Text, _>(&identity.revision)
    .bind::<diesel::sql_types::Integer, _>(i32::from(PREVIEW_SCHEMA_VERSION))
    .bind::<Text, _>(serde_json::to_string(&proposal).expect("proposal json"))
    .execute(&mut connection).expect("legacy proposal");
    connection.run_pending_migrations(store::MIGRATIONS).expect("new migration");
    drop(connection);
    let store = open_app_sql_store(directory.path()).expect("store");
    let layers = store.get_preview_layers(identity).expect("layers").expect("present");
    assert_eq!(layers.len(), 1);
    assert_eq!(layers[0].scope, ConfigurationScope::Repository);
    assert_eq!(layers[0].proposal, proposal);
}

#[test]
fn multiple_valid_scoped_layers_can_exceed_single_proposal_json_limit() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let identity = identity(
        "directory:1:2",
        "11111111111111111111111111111111",
        "22222222222222222222222222222222",
    );
    let mut proposal = proposal();
    proposal.start.args = vec!["a".repeat(LARGE_LAYER_ARGUMENT_BYTES)];
    let layers: Vec<PreviewProposalLayer> = (0..LARGE_LAYER_POPULATION)
        .map(|index| PreviewProposalLayer {
            scope: ConfigurationScope::Worktree { worktree_identity: format!("worktree:{index}") },
            proposal: proposal.clone(),
        })
        .collect();
    store.put_preview_layers(identity.clone(), layers, proposal).expect("save layers");
    let loaded = store.get_preview_layers(identity).expect("load layers").expect("present");
    assert_eq!(loaded.len(), LARGE_LAYER_POPULATION);
}

#[test]
fn settings_for_two_repositories_and_pull_requests_never_cross() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let first = identity(
        "directory:1:2",
        "11111111111111111111111111111111",
        "22222222222222222222222222222222",
    );
    let second = identity(
        "directory:3:4",
        "33333333333333333333333333333333",
        "44444444444444444444444444444444",
    );
    let identities = [first.clone(), second.clone()];
    assert_eq!(identities.len(), 2);
    for identity in identities {
        put_proposal(&store, identity.clone(), proposal()).expect("save proposal");
        store
            .set_preview_authorization(identity.clone(), authorization(&proposal()))
            .expect("authorize");
        assert_eq!(
            store.get_preview_settings(identity.clone()).expect("load").expect("present").identity,
            identity
        );
    }
    let mut missing = first;
    missing.pull_request_id = "55555555555555555555555555555555".to_owned();
    assert!(store.get_preview_settings(missing).expect("load missing").is_none());
}

#[test]
fn proposal_update_revokes_local_authorization_and_invalid_input_is_not_saved() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let identity = identity(
        "directory:1:2",
        "11111111111111111111111111111111",
        "22222222222222222222222222222222",
    );
    let original = proposal();
    put_proposal(&store, identity.clone(), original.clone()).expect("proposal");
    store.set_preview_authorization(identity.clone(), authorization(&original)).expect("authorize");
    put_proposal(&store, identity.clone(), original.clone()).expect("unchanged proposal");
    assert!(
        store
            .get_preview_settings(identity.clone())
            .expect("load")
            .expect("present")
            .local_authorization
            .is_some()
    );
    let mut changed = original;
    changed.start.args.push("serve".to_owned());
    put_proposal(&store, identity.clone(), changed).expect("new proposal");
    assert!(
        store
            .get_preview_settings(identity.clone())
            .expect("load")
            .expect("present")
            .local_authorization
            .is_none()
    );
    let mut invalid = proposal();
    invalid.project_root = "../private".to_owned();
    assert!(put_proposal(&store, identity.clone(), invalid).is_err());
    assert!(store.begin_preview_session(identity).is_err());
}

#[test]
fn copied_preview_authorization_can_be_revoked_and_replaced() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let before = identity("directory:1:2", VM_PROVIDER_ID, VM_PULL_ID);
    let mut after = before.clone();
    after.revision = AFTER_REVISION.to_owned();
    let proposal = proposal();
    put_proposal(&store, before.clone(), proposal.clone()).expect("before proposal");
    put_proposal(&store, after.clone(), proposal.clone()).expect("after proposal");
    let original = authorization(&proposal);
    store.set_preview_authorization(before.clone(), original.clone()).expect("authorize before");
    assert!(
        store
            .get_preview_settings(after)
            .expect("load after")
            .expect("after settings")
            .local_authorization
            .is_none()
    );

    put_proposal(&store, before.clone(), proposal.clone()).expect("copy matching proposal");
    assert_eq!(
        store
            .get_preview_settings(before.clone())
            .expect("load before")
            .expect("before settings")
            .local_authorization,
        Some(original.clone())
    );
    store.revoke_preview_authorization(before.clone()).expect("revoke before");
    assert!(
        store
            .get_preview_settings(before.clone())
            .expect("load revoked")
            .expect("revoked settings")
            .local_authorization
            .is_none()
    );
    assert!(store.begin_preview_session(before.clone()).is_err());

    let mut replacement = original.clone();
    replacement.secret_refs =
        vec![REPLACEMENT_SECRET_REF.to_owned().try_into().expect("reference")];
    store.set_preview_authorization(before.clone(), replacement.clone()).expect("replace approval");
    assert_eq!(
        store
            .get_preview_settings(before.clone())
            .expect("load replacement")
            .expect("settings")
            .local_authorization,
        Some(replacement)
    );

    let mut changed = proposal;
    changed.start.args.push("changed".to_owned());
    put_proposal(&store, before.clone(), changed).expect("change proposal");
    assert!(store.set_preview_authorization(before.clone(), original).is_err());
    assert!(
        store
            .get_preview_settings(before)
            .expect("load changed")
            .expect("changed settings")
            .local_authorization
            .is_none()
    );
}

#[test]
fn persisted_preview_rows_contain_references_but_no_secret_or_guest_token() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let identity = identity(
        "directory:1:2",
        "11111111111111111111111111111111",
        "22222222222222222222222222222222",
    );
    let proposal = proposal();
    put_proposal(&store, identity.clone(), proposal.clone()).expect("proposal");
    store.set_preview_authorization(identity.clone(), authorization(&proposal)).expect("authorize");
    let mut rejected = proposal;
    rejected.start.args.push(format!("API_TOKEN={SECRET_VALUE}"));
    assert!(put_proposal(&store, identity, rejected).is_err());
    let mut connection = open_in(directory.path());
    let rows: Vec<StoredSettings> =
        diesel::sql_query("SELECT proposal_json, local_authorization_json FROM preview_settings")
            .load(&mut connection)
            .expect("stored rows");
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert!(
        row.local_authorization_json
            .as_ref()
            .expect("authorization")
            .contains("keychain:test_preview")
    );
    assert!(!row.proposal_json.contains(SECRET_VALUE));
    assert!(!row.local_authorization_json.as_ref().expect("authorization").contains(SECRET_VALUE));
    assert!(!row.proposal_json.contains("guestToken"));
}

#[test]
fn restarted_session_is_stopped_and_stale_generation_cannot_advance() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let identity = identity(
        "directory:1:2",
        "11111111111111111111111111111111",
        "22222222222222222222222222222222",
    );
    let proposal = proposal();
    put_proposal(&store, identity.clone(), proposal.clone()).expect("proposal");
    store.set_preview_authorization(identity.clone(), authorization(&proposal)).expect("authorize");
    let session = store.begin_preview_session(identity.clone()).expect("begin");
    assert_eq!(session.phase, PreviewPhase::Preparing);
    assert!(
        store
            .advance_preview_session(
                identity.clone(),
                session.generation + 1,
                PreviewPhase::Installing,
                None,
                None,
                false
            )
            .is_err()
    );
    let transitioned = store
        .advance_preview_session(
            identity.clone(),
            session.generation,
            PreviewPhase::Installing,
            None,
            None,
            false,
        )
        .expect("installing");
    assert_eq!(transitioned.phase, PreviewPhase::Installing);
    assert_eq!(store.recover_preview_sessions().expect("recover"), 1);
    let stopped = store.get_preview_session(identity).expect("load").expect("session");
    assert_eq!(stopped.phase, PreviewPhase::Stopped);
    assert_eq!(stopped.stop_reason, Some(PreviewStopReason::Restarted));
    assert!(stopped.cleanup_error);
}

#[test]
fn revised_pull_request_head_refuses_old_preview_revision() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_chain(&mut connection, &seeded_oid("aa"));
    drop(connection);
    let store = open_app_sql_store(directory.path()).expect("store");
    let identity = identity(
        "directory:1:2",
        &PROVIDER_REPOSITORY_ID_SEED
            .repeat(store::RECORD_ID_LENGTH / PROVIDER_REPOSITORY_ID_SEED.len()),
        &PULL_REQUEST_ID_SEED.repeat(store::RECORD_ID_LENGTH / PULL_REQUEST_ID_SEED.len()),
    );
    let proposal = proposal();
    put_proposal(&store, identity.clone(), proposal.clone()).expect("proposal");
    store.set_preview_authorization(identity.clone(), authorization(&proposal)).expect("authorize");
    assert!(
        store
            .begin_preview_session_for_pull_request(identity.clone())
            .expect("head check")
            .is_some()
    );
    let mut connection = open_in(directory.path());
    let mut advanced = pull_request(&seeded_oid("bb"));
    advanced.fetched_at += 1;
    store::upsert_pull_request(&mut connection, &advanced).expect("new head");
    assert!(store.begin_preview_session_for_pull_request(identity).expect("stale check").is_none());
}

#[test]
fn current_base_opens_independently_and_removed_base_is_refused() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    seed_chain(&mut connection, &seeded_oid("aa"));
    let mut pull = pull_request(&seeded_oid("aa"));
    pull.base_oid = Some(seeded_oid("bb"));
    pull.fetched_at += 1;
    store::upsert_pull_request(&mut connection, &pull).expect("base revision");
    drop(connection);
    let store = open_app_sql_store(directory.path()).expect("store");
    let mut base = identity(
        "directory:1:2",
        &PROVIDER_REPOSITORY_ID_SEED
            .repeat(store::RECORD_ID_LENGTH / PROVIDER_REPOSITORY_ID_SEED.len()),
        &PULL_REQUEST_ID_SEED.repeat(store::RECORD_ID_LENGTH / PULL_REQUEST_ID_SEED.len()),
    );
    base.revision = seeded_oid("bb").as_str().to_owned();
    let head = PreviewIdentity { revision: seeded_oid("aa").as_str().to_owned(), ..base.clone() };
    let configuration = proposal();
    put_proposal(&store, base.clone(), configuration.clone()).expect("base proposal");
    store
        .set_preview_authorization(base.clone(), authorization(&configuration))
        .expect("base authorization");
    put_proposal(&store, head.clone(), configuration.clone()).expect("head proposal");
    store
        .set_preview_authorization(head.clone(), authorization(&configuration))
        .expect("head authorization");
    let base_session = store.begin_preview_session_for_pull_request(base.clone()).expect("base");
    let head_session = store.begin_preview_session_for_pull_request(head).expect("head");
    assert!(base_session.is_some());
    assert!(head_session.is_some());
    let mut connection = open_in(directory.path());
    pull.base_oid = None;
    pull.fetched_at += 1;
    store::upsert_pull_request(&mut connection, &pull).expect("removed base");
    drop(connection);
    assert!(store.begin_preview_session_for_pull_request(base).expect("stale base").is_none());
}
