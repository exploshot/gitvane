// see NGG-369

use std::sync::Barrier;

use shared_errors::{Error, StackRejection};
use store::engine::Engine;
use store::{
    StackGroup, StackImportApplication, StackImportWrite, StackOperationRecord,
    StackOperationStateRecord, StackProvenanceRecord, StackProviderBindingDetails,
    StoredProviderKind, StoredProviderRequestState, StoredStackOperationKind,
    StoredStackStepAction, StoredStackStepState,
};

use crate::sql_support::{
    BASE_TIMESTAMP, STACK_OTHER_REPOSITORY_IDENTITY, STACK_REPOSITORY_IDENTITY, open_stack_engine,
    scratch, seeded_id, seeded_oid, stack, stack_edge, stack_import_record,
    stack_native_chain_override, stack_node, stack_operation_id, stack_step,
};

const STACK_ID: &str = "stack-dag";
const SOURCE_REPOSITORY_ID: &str = "fork-1";
const STACK_TIMESTAMP_INCREMENT: i64 = 1;
const DISPLAY_NAME: &str = "Phase 4 delivery";
const RACING_STACK_ID: &str = "stack-racing";
const REMOVED_STACK_ID: &str = "stack-removed";
const RACING_CREATE_COUNT: usize = 2;

#[test]
fn simultaneous_named_stack_creates_reject_duplicate_branch_membership() {
    let directory = scratch();
    let engine = open_stack_engine(directory.path());
    let mut first = stack(
        STACK_ID,
        STACK_REPOSITORY_IDENTITY,
        vec![stack_node("feature", "02")],
        vec![stack_edge("feature", "main", true)],
    );
    first.display_name = Some(DISPLAY_NAME.to_string());
    let mut second = stack(
        RACING_STACK_ID,
        STACK_REPOSITORY_IDENTITY,
        vec![stack_node("feature", "02")],
        vec![stack_edge("feature", "main", true)],
    );
    second.display_name = Some(DISPLAY_NAME.to_string());
    let barrier = Barrier::new(RACING_CREATE_COUNT);
    let outcomes = std::thread::scope(|scope| {
        let first_worker = scope.spawn(|| {
            barrier.wait();
            StackGroup::new(&engine).create_stack(&first, None)
        });
        let second_worker = scope.spawn(|| {
            barrier.wait();
            StackGroup::new(&engine).create_stack(&second, None)
        });
        [
            first_worker.join().expect("first create completed"),
            second_worker.join().expect("second create completed"),
        ]
    });
    assert_eq!(outcomes.len(), RACING_CREATE_COUNT);
    assert_eq!(outcomes.iter().filter(|outcome| matches!(outcome, Ok(true))).count(), 1);
    assert_eq!(
        outcomes
            .iter()
            .filter(|outcome| matches!(
                outcome,
                Err(Error::Stack { reason: StackRejection::BranchInTwoStacks { .. } })
            ))
            .count(),
        1,
    );
    let listed = StackGroup::new(&engine)
        .list_stacks_for_repository(STACK_REPOSITORY_IDENTITY)
        .expect("reload stacks");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].nodes.len(), 1);
    assert_eq!(listed[0].nodes[0].branch_name, "feature");
}

#[test]
fn stack_rename_preserves_concurrent_nodes_bindings_and_rejects_a_stale_title() {
    let directory = scratch();
    let connection = open_stack_engine(directory.path());
    let initial = stack(
        STACK_ID,
        STACK_REPOSITORY_IDENTITY,
        vec![stack_node("feature", "02")],
        vec![stack_edge("feature", "main", true)],
    );
    StackGroup::new(&connection).write_stack(&initial).expect("initial stack written");

    let mut newer = initial.clone();
    assert_eq!(newer.nodes.len(), 1);
    newer.nodes[0].tip_oid = seeded_oid("03");
    newer.nodes[0].provider_binding = Some(binding());
    newer.updated_at_unix_ms += STACK_TIMESTAMP_INCREMENT;
    StackGroup::new(&connection).write_stack(&newer).expect("concurrent stack edit written");

    let renamed = StackGroup::new(&connection)
        .rename_stack(
            STACK_ID,
            STACK_REPOSITORY_IDENTITY,
            None,
            DISPLAY_NAME,
            newer.updated_at_unix_ms + STACK_TIMESTAMP_INCREMENT,
        )
        .expect("title-only rename");
    let mut expected = newer.clone();
    expected.display_name = Some(DISPLAY_NAME.to_owned());
    expected.updated_at_unix_ms += STACK_TIMESTAMP_INCREMENT;
    assert_eq!(renamed.stack, expected);
    let persisted = StackGroup::new(&connection)
        .load_stack_with_import(STACK_ID, STACK_REPOSITORY_IDENTITY)
        .expect("renamed stack loaded")
        .expect("renamed stack present");
    assert_eq!(persisted.stack, expected);

    let stale = StackGroup::new(&connection)
        .rename_stack(
            STACK_ID,
            STACK_REPOSITORY_IDENTITY,
            None,
            "Stale title",
            expected.updated_at_unix_ms + STACK_TIMESTAMP_INCREMENT,
        )
        .expect_err("stale title rejected");
    assert!(matches!(stale, Error::Stack { reason: StackRejection::StackSyncStale { .. } }));
}

#[test]
fn submission_creation_records_binding_while_its_write_is_dispatching() {
    let directory = scratch();
    let connection = open_stack_engine(directory.path());
    let initial =
        stack(STACK_ID, STACK_REPOSITORY_IDENTITY, vec![stack_node("feature", "02")], Vec::new());
    StackGroup::new(&connection).write_stack(&initial).expect("stack seeded");
    let mut step = stack_step(0, "feature", StoredStackStepState::Pending);
    step.action = StoredStackStepAction::CreateChangeRequest {
        branch_name: "feature".to_owned(),
        target_branch: "main".to_owned(),
        account_id: "acct-1".to_owned(),
        repository: shared_types::ProviderRepositoryKey {
            provider: shared_types::provider::ProviderKind::GitHub,
            remote_repository_id: "repo-1".to_owned(),
        },
    };
    let operation = StackOperationRecord {
        id: stack_operation_id(),
        stack_id: STACK_ID.to_owned(),
        repository_identity: STACK_REPOSITORY_IDENTITY.to_owned(),
        kind: StoredStackOperationKind::Submit,
        state: StackOperationStateRecord::Planned,
        steps: vec![step],
        merge_base_collapses: Vec::new(),
        created_at_unix_ms: BASE_TIMESTAMP,
        updated_at_unix_ms: BASE_TIMESTAMP,
    };
    StackGroup::new(&connection).begin_stack_operation(&operation).expect("submission begun");
    StackGroup::new(&connection)
        .transition_stack_operation_state(
            &operation.id,
            STACK_REPOSITORY_IDENTITY,
            &StackOperationStateRecord::Running,
            BASE_TIMESTAMP + 1,
        )
        .expect("submission running");
    let mut created = binding();
    created.last_seen_head_oid = seeded_oid("02");
    assert_binding_rejected(
        &connection,
        &operation.id,
        STACK_REPOSITORY_IDENTITY,
        "feature",
        &created,
    );
    StackGroup::new(&connection)
        .set_stack_operation_step_state(
            &operation.id,
            STACK_REPOSITORY_IDENTITY,
            0,
            StoredStackStepState::Dispatching,
            BASE_TIMESTAMP + 2,
        )
        .expect("creation dispatching");
    assert!(StackGroup::new(&connection).write_stack(&initial).is_err());
    let wrong_id = seeded_id("28");
    assert_ne!(wrong_id, operation.id);
    assert_binding_rejected(&connection, &wrong_id, STACK_REPOSITORY_IDENTITY, "feature", &created);
    assert_binding_rejected(
        &connection,
        &operation.id,
        STACK_OTHER_REPOSITORY_IDENTITY,
        "feature",
        &created,
    );
    let mut wrong_account = created.clone();
    wrong_account.account_id = "other-account".to_owned();
    assert_binding_rejected(
        &connection,
        &operation.id,
        STACK_REPOSITORY_IDENTITY,
        "feature",
        &wrong_account,
    );
    let mut wrong_repository = created.clone();
    wrong_repository.remote_repository_id = "other-repository".to_owned();
    assert_binding_rejected(
        &connection,
        &operation.id,
        STACK_REPOSITORY_IDENTITY,
        "feature",
        &wrong_repository,
    );
    assert_binding_rejected(
        &connection,
        &operation.id,
        STACK_REPOSITORY_IDENTITY,
        "other-branch",
        &created,
    );
    let mut wrong_base = created.clone();
    wrong_base.target_branch = "other-base".to_owned();
    assert_binding_rejected(
        &connection,
        &operation.id,
        STACK_REPOSITORY_IDENTITY,
        "feature",
        &wrong_base,
    );
    let mut wrong_head = created.clone();
    wrong_head.last_seen_head_oid = seeded_oid("03");
    assert_binding_rejected(
        &connection,
        &operation.id,
        STACK_REPOSITORY_IDENTITY,
        "feature",
        &wrong_head,
    );
    StackGroup::new(&connection)
        .record_submission_binding(
            &operation.id,
            STACK_REPOSITORY_IDENTITY,
            "feature",
            &created,
            BASE_TIMESTAMP + 3,
        )
        .expect("created request bound during submission");
    let persisted = StackGroup::new(&connection)
        .load_stack(STACK_ID, STACK_REPOSITORY_IDENTITY)
        .expect("stack loaded")
        .expect("stack retained");
    assert_eq!(persisted.nodes.len(), 1);
    assert_eq!(persisted.nodes[0].provider_binding.as_ref(), Some(&created));
    let mut mismatched = created.clone();
    mismatched.target_branch = "other".to_owned();
    assert_binding_rejected(
        &connection,
        &operation.id,
        STACK_REPOSITORY_IDENTITY,
        "feature",
        &mismatched,
    );
    StackGroup::new(&connection)
        .set_stack_operation_step_state(
            &operation.id,
            STACK_REPOSITORY_IDENTITY,
            0,
            StoredStackStepState::Applied,
            BASE_TIMESTAMP + 4,
        )
        .expect("creation applied");
    assert_binding_rejected(
        &connection,
        &operation.id,
        STACK_REPOSITORY_IDENTITY,
        "feature",
        &created,
    );
}

fn assert_binding_rejected(
    connection: &Engine,
    operation_id: &store::RecordId,
    repository_identity: &str,
    branch_name: &str,
    binding: &StackProviderBindingDetails,
) {
    let error = StackGroup::new(connection)
        .record_submission_binding(
            operation_id,
            repository_identity,
            branch_name,
            binding,
            BASE_TIMESTAMP + 3,
        )
        .expect_err("binding rejected");
    assert!(matches!(error, Error::Validation { .. }));
}

fn binding() -> StackProviderBindingDetails {
    StackProviderBindingDetails {
        provider: StoredProviderKind::GitHub,
        account_id: "acct-1".to_string(),
        remote_repository_id: "repo-1".to_string(),
        source_repository_id: None,
        change_request_number: 42,
        last_seen_head_oid: seeded_oid("04"),
        target_branch: "main".to_string(),
        state: StoredProviderRequestState::Open,
    }
}

fn assert_stale_source_replacement_preserves_newer_stack(imported: bool) {
    let directory = scratch();
    let connection = open_stack_engine(directory.path());
    let mut bound = stack_node("left", "02");
    bound.provider_binding = Some(binding());
    let mut initial = stack(
        STACK_ID,
        STACK_REPOSITORY_IDENTITY,
        vec![stack_node("base", "01"), bound],
        vec![stack_edge("left", "base", true)],
    );
    let import = imported.then(stack_import_record);
    if let Some(import_record) = &import {
        initial.provenance = StackProvenanceRecord::Imported;
        StackGroup::new(&connection).import_stack(&initial, import_record).expect("initial import");
    } else {
        StackGroup::new(&connection).write_stack(&initial).expect("initial stack");
    }
    let expected = StackGroup::new(&connection)
        .load_stack_with_import(STACK_ID, STACK_REPOSITORY_IDENTITY)
        .expect("initial lookup")
        .expect("initial stack present");

    let mut newer = expected.stack.clone();
    newer.nodes[1].tip_oid = seeded_oid("03");
    newer.updated_at_unix_ms += STACK_TIMESTAMP_INCREMENT;
    if let Some(import_record) = &import {
        StackGroup::new(&connection)
            .import_stack(&newer, import_record)
            .expect("concurrent import");
    } else {
        StackGroup::new(&connection).write_stack(&newer).expect("concurrent update");
    }

    let mut stale_replacement = expected.stack.clone();
    stale_replacement.nodes[1]
        .provider_binding
        .as_mut()
        .expect("bound node")
        .source_repository_id = Some(SOURCE_REPOSITORY_ID.to_string());
    stale_replacement.updated_at_unix_ms += STACK_TIMESTAMP_INCREMENT;
    let error = StackGroup::new(&connection)
        .replace_stack_if_unchanged(&expected, &stale_replacement)
        .expect_err("stale source update refused");
    assert!(matches!(
        error,
        Error::Stack { reason: StackRejection::StackSubmissionPreviewStale { .. } }
    ));
    let persisted = StackGroup::new(&connection)
        .load_stack_with_import(STACK_ID, STACK_REPOSITORY_IDENTITY)
        .expect("latest lookup")
        .expect("latest stack present");
    assert_eq!(persisted.stack, newer);
    assert_eq!(persisted.import, import);
}

#[test]
fn stale_source_replacement_preserves_newer_native_stack() {
    assert_stale_source_replacement_preserves_newer_stack(false);
}

#[test]
fn writing_and_loading_a_dag_round_trips_every_field() {
    let directory = scratch();
    let connection = open_stack_engine(directory.path());

    let mut base = stack_node("base", "01");
    base.provider_binding = None;
    let mut left = stack_node("left", "02");
    let mut fork_binding = binding();
    fork_binding.source_repository_id = Some("fork-1".to_string());
    left.provider_binding = Some(fork_binding);
    let right = stack_node("right", "03");

    let mut record = stack(
        STACK_ID,
        STACK_REPOSITORY_IDENTITY,
        vec![base, left, right],
        vec![stack_edge("left", "base", true), stack_edge("right", "base", true)],
    );
    record.native_chain_overrides = vec![stack_native_chain_override("left", "right")];
    record.frozen_branches = vec!["left".to_string()];

    StackGroup::new(&connection).write_stack(&record).expect("stack written");
    let mut loaded = StackGroup::new(&connection)
        .load_stack(STACK_ID, STACK_REPOSITORY_IDENTITY)
        .expect("stack read")
        .expect("stack present");

    loaded.nodes.sort_by(|a, b| a.branch_name.cmp(&b.branch_name));
    let mut expected_nodes = record.nodes.clone();
    expected_nodes.sort_by(|a, b| a.branch_name.cmp(&b.branch_name));
    assert_eq!(loaded.nodes, expected_nodes);

    let edge_key =
        |edge: &store::StackEdgeRecord| (edge.child_branch.clone(), edge.parent_branch.clone());
    loaded.edges.sort_by_key(edge_key);
    let mut expected_edges = record.edges.clone();
    expected_edges.sort_by_key(edge_key);
    assert_eq!(loaded.edges, expected_edges);

    loaded.native_chain_overrides.sort_by(|a, b| a.fork_branch.cmp(&b.fork_branch));
    let mut expected_overrides = record.native_chain_overrides.clone();
    expected_overrides.sort_by(|a, b| a.fork_branch.cmp(&b.fork_branch));
    assert_eq!(loaded.native_chain_overrides, expected_overrides);
    assert_eq!(loaded.frozen_branches, record.frozen_branches);

    assert_eq!(loaded.id, record.id);
    assert_eq!(loaded.repository_identity, record.repository_identity);
    assert_eq!(loaded.trunk_branch, record.trunk_branch);
    assert_eq!(loaded.schema_version, record.schema_version);
    assert_eq!(loaded.provenance, record.provenance);
    assert_eq!(loaded.created_at_unix_ms, record.created_at_unix_ms);
    assert_eq!(loaded.updated_at_unix_ms, record.updated_at_unix_ms);
}

#[test]
fn import_application_transfers_branch_membership_from_rewritten_and_removed_stacks() {
    let directory = scratch();
    let connection = open_stack_engine(directory.path());
    let original = stack(
        STACK_ID,
        STACK_REPOSITORY_IDENTITY,
        vec![stack_node("base", "01"), stack_node("feature", "02")],
        vec![stack_edge("base", "main", true), stack_edge("feature", "base", true)],
    );
    StackGroup::new(&connection).write_stack(&original).expect("original stack written");
    let removed = stack(
        REMOVED_STACK_ID,
        STACK_REPOSITORY_IDENTITY,
        vec![stack_node("old", "03")],
        vec![stack_edge("old", "main", true)],
    );
    StackGroup::new(&connection).write_stack(&removed).expect("second source stack written");
    let revision = StackGroup::new(&connection)
        .stack_revision(STACK_REPOSITORY_IDENTITY)
        .expect("current stack revision");
    let rewritten = stack(
        STACK_ID,
        STACK_REPOSITORY_IDENTITY,
        vec![stack_node("base", "01")],
        vec![stack_edge("base", "main", true)],
    );
    let mut imported = stack(
        RACING_STACK_ID,
        STACK_REPOSITORY_IDENTITY,
        vec![stack_node("feature", "02"), stack_node("old", "03")],
        vec![stack_edge("feature", "main", true), stack_edge("old", "feature", true)],
    );
    imported.provenance = StackProvenanceRecord::Imported;
    let import = stack_import_record();
    let application = StackImportApplication {
        repository_identity: STACK_REPOSITORY_IDENTITY.to_string(),
        expected_revision: revision,
        imported: vec![StackImportWrite { stack: imported.clone(), import: import.clone() }],
        rewritten: vec![rewritten.clone()],
        removed_stack_ids: vec![REMOVED_STACK_ID.to_string()],
    };
    StackGroup::new(&connection)
        .apply_stack_import(&application)
        .expect("branch membership transferred");

    let original_after = StackGroup::new(&connection)
        .load_stack(STACK_ID, STACK_REPOSITORY_IDENTITY)
        .expect("rewritten stack loaded")
        .expect("rewritten stack persisted");
    assert_eq!(original_after, rewritten);
    assert!(
        StackGroup::new(&connection)
            .load_stack(REMOVED_STACK_ID, STACK_REPOSITORY_IDENTITY)
            .expect("removed stack lookup")
            .is_none()
    );
    let imported_after = StackGroup::new(&connection)
        .load_stack_with_import(RACING_STACK_ID, STACK_REPOSITORY_IDENTITY)
        .expect("imported stack loaded")
        .expect("imported stack persisted");
    assert_eq!(imported_after.stack, imported);
    assert_eq!(imported_after.import, Some(import));
}

#[test]
fn importing_an_invalid_import_row_rolls_back_the_stack_write() {
    let directory = scratch();
    let connection = open_stack_engine(directory.path());

    let mut record =
        stack(STACK_ID, STACK_REPOSITORY_IDENTITY, vec![stack_node("base", "01")], Vec::new());
    record.provenance = StackProvenanceRecord::Imported;
    let mut invalid_import = stack_import_record();
    invalid_import.digest = String::new();

    assert!(StackGroup::new(&connection).import_stack(&record, &invalid_import).is_err());
    assert!(
        StackGroup::new(&connection)
            .load_stack(STACK_ID, STACK_REPOSITORY_IDENTITY)
            .expect("read after rolled-back import")
            .is_none()
    );
}

#[test]
fn a_stack_scoped_to_one_repository_is_invisible_and_undeletable_from_another() {
    let directory = scratch();
    let connection = open_stack_engine(directory.path());

    let record =
        stack(STACK_ID, STACK_REPOSITORY_IDENTITY, vec![stack_node("base", "01")], Vec::new());
    StackGroup::new(&connection).write_stack(&record).expect("stack written");

    assert!(
        StackGroup::new(&connection)
            .load_stack(STACK_ID, STACK_OTHER_REPOSITORY_IDENTITY)
            .expect("scoped read")
            .is_none()
    );
    assert!(
        !StackGroup::new(&connection)
            .delete_stack(STACK_ID, STACK_OTHER_REPOSITORY_IDENTITY)
            .expect("scoped delete attempt")
    );
    assert!(
        StackGroup::new(&connection)
            .load_stack(STACK_ID, STACK_REPOSITORY_IDENTITY)
            .expect("owner read")
            .is_some()
    );

    let listed_for_other = StackGroup::new(&connection)
        .list_stacks_for_repository(STACK_OTHER_REPOSITORY_IDENTITY)
        .expect("other repository listing");
    assert!(listed_for_other.is_empty());
    let listed_for_owner = StackGroup::new(&connection)
        .list_stacks_for_repository(STACK_REPOSITORY_IDENTITY)
        .expect("owner repository listing");
    assert_eq!(listed_for_owner.len(), 1);

    assert!(
        StackGroup::new(&connection)
            .delete_stack(STACK_ID, STACK_REPOSITORY_IDENTITY)
            .expect("owner delete")
    );
    assert!(
        StackGroup::new(&connection)
            .load_stack(STACK_ID, STACK_REPOSITORY_IDENTITY)
            .expect("post delete read")
            .is_none()
    );
}

#[test]
fn write_import_and_delete_are_blocked_while_an_operation_is_incomplete() {
    let directory = scratch();
    let connection = open_stack_engine(directory.path());

    let record =
        stack(STACK_ID, STACK_REPOSITORY_IDENTITY, vec![stack_node("base", "01")], Vec::new());
    StackGroup::new(&connection).write_stack(&record).expect("initial stack write");

    let operation = StackOperationRecord {
        id: stack_operation_id(),
        stack_id: STACK_ID.to_string(),
        repository_identity: STACK_REPOSITORY_IDENTITY.to_string(),
        kind: StoredStackOperationKind::Restack,
        state: StackOperationStateRecord::Running,
        steps: Vec::new(),
        merge_base_collapses: Vec::new(),
        created_at_unix_ms: BASE_TIMESTAMP,
        updated_at_unix_ms: BASE_TIMESTAMP,
    };
    StackGroup::new(&connection).begin_stack_operation(&operation).expect("operation begun");

    let write_error = StackGroup::new(&connection).write_stack(&record).unwrap_err();
    assert!(matches!(
        write_error,
        Error::Stack { reason: StackRejection::IncompleteOperationsBlockWrite { ref stack_id } }
            if stack_id.as_str() == STACK_ID
    ));

    let mut imported_record = record.clone();
    imported_record.provenance = StackProvenanceRecord::Imported;
    let import = stack_import_record();
    let import_error =
        StackGroup::new(&connection).import_stack(&imported_record, &import).unwrap_err();
    assert!(matches!(
        import_error,
        Error::Stack { reason: StackRejection::IncompleteOperationsBlockWrite { ref stack_id } }
            if stack_id.as_str() == STACK_ID
    ));

    let delete_error =
        StackGroup::new(&connection).delete_stack(STACK_ID, STACK_REPOSITORY_IDENTITY).unwrap_err();
    assert!(matches!(
        delete_error,
        Error::Stack { reason: StackRejection::IncompleteOperationsBlockDelete { ref stack_id } }
            if stack_id.as_str() == STACK_ID
    ));

    assert!(
        StackGroup::new(&connection)
            .load_stack(STACK_ID, STACK_REPOSITORY_IDENTITY)
            .expect("stack survives blocked writes")
            .is_some()
    );
}
