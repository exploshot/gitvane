use shared_errors::{Error, StackRejection};
use store::{
    StackProvenanceRecord, create_stack, delete_stack, load_stack_with_import, stack_revision,
    write_stack, write_stack_at_revision,
};

use crate::sql_support::{
    STACK_OTHER_REPOSITORY_IDENTITY, STACK_REPOSITORY_IDENTITY, open_in, scratch, stack,
    stack_edge, stack_import_record, stack_node,
};

const STACK_ID: &str = "revision-stack";
const INITIAL_REVISION: i64 = 0;
const CREATED_REVISION: i64 = 1;
const UPDATED_REVISION: i64 = 2;
const DELETED_REVISION: i64 = 3;

#[test]
fn peer_connections_observe_stack_create_update_and_delete() {
    let directory = scratch();
    let mut app = open_in(directory.path());
    let mut peer = open_in(directory.path());
    assert_eq!(
        stack_revision(&mut app, STACK_REPOSITORY_IDENTITY).expect("initial revision"),
        INITIAL_REVISION
    );

    let mut record = stack(
        STACK_ID,
        STACK_REPOSITORY_IDENTITY,
        vec![stack_node("feature", "01")],
        vec![stack_edge("feature", "main", true)],
    );
    assert!(create_stack(&mut peer, &record, None).expect("peer create"));
    assert_eq!(
        stack_revision(&mut app, STACK_REPOSITORY_IDENTITY).expect("created revision"),
        CREATED_REVISION
    );

    record.nodes[0].tip_oid = crate::sql_support::seeded_oid("02");
    record.updated_at_unix_ms += 1;
    write_stack(&mut peer, &record).expect("peer update");
    assert_eq!(
        stack_revision(&mut app, STACK_REPOSITORY_IDENTITY).expect("updated revision"),
        UPDATED_REVISION
    );

    assert!(delete_stack(&mut peer, STACK_ID, STACK_REPOSITORY_IDENTITY).expect("peer delete"));
    assert_eq!(
        stack_revision(&mut app, STACK_REPOSITORY_IDENTITY).expect("deleted revision"),
        DELETED_REVISION
    );
}

#[test]
fn stack_revision_is_scoped_to_repository_identity() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let record = stack(
        STACK_ID,
        STACK_REPOSITORY_IDENTITY,
        vec![stack_node("feature", "01")],
        vec![stack_edge("feature", "main", true)],
    );
    assert!(create_stack(&mut connection, &record, None).expect("create stack"));
    assert_eq!(
        stack_revision(&mut connection, STACK_REPOSITORY_IDENTITY).expect("own revision"),
        CREATED_REVISION
    );
    assert_eq!(
        stack_revision(&mut connection, STACK_OTHER_REPOSITORY_IDENTITY).expect("other revision"),
        INITIAL_REVISION
    );
}

#[test]
fn recovery_write_rejects_stale_revision_without_overwriting_peer_update() {
    let directory = scratch();
    let mut app = open_in(directory.path());
    let mut peer = open_in(directory.path());
    let original = stack(
        STACK_ID,
        STACK_REPOSITORY_IDENTITY,
        vec![stack_node("feature", "01")],
        vec![stack_edge("feature", "main", true)],
    );
    assert!(create_stack(&mut app, &original, None).expect("create stack"));
    let preview_revision = stack_revision(&mut app, STACK_REPOSITORY_IDENTITY).expect("preview");
    let mut peer_update = original.clone();
    peer_update.nodes[0].tip_oid = crate::sql_support::seeded_oid("02");
    write_stack(&mut peer, &peer_update).expect("peer update");
    let mut stale_update = original;
    stale_update.nodes[0].tip_oid = crate::sql_support::seeded_oid("03");
    let error = write_stack_at_revision(&mut app, &stale_update, None, preview_revision)
        .expect_err("stale recovery write");
    assert!(matches!(
        error,
        Error::Stack { reason: StackRejection::StackRecoveryPreviewStale { .. } }
    ));
    let stored = load_stack_with_import(&mut app, STACK_ID, STACK_REPOSITORY_IDENTITY)
        .expect("load stack")
        .expect("stack exists");
    assert_eq!(stored.stack.nodes[0].tip_oid, peer_update.nodes[0].tip_oid);
    assert_eq!(
        stack_revision(&mut app, STACK_REPOSITORY_IDENTITY).expect("final revision"),
        preview_revision + 1
    );
}

#[test]
fn recovery_write_accepts_current_revision_and_advances_it() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let original = stack(
        STACK_ID,
        STACK_REPOSITORY_IDENTITY,
        vec![stack_node("feature", "01")],
        vec![stack_edge("feature", "main", true)],
    );
    assert!(create_stack(&mut connection, &original, None).expect("create stack"));
    let revision = stack_revision(&mut connection, STACK_REPOSITORY_IDENTITY).expect("revision");
    let mut updated = original;
    updated.nodes[0].tip_oid = crate::sql_support::seeded_oid("02");
    write_stack_at_revision(&mut connection, &updated, None, revision).expect("recovery write");
    let stored = load_stack_with_import(&mut connection, STACK_ID, STACK_REPOSITORY_IDENTITY)
        .expect("load stack")
        .expect("stack exists");
    assert_eq!(stored.stack.nodes[0].tip_oid, updated.nodes[0].tip_oid);
    assert_eq!(
        stack_revision(&mut connection, STACK_REPOSITORY_IDENTITY).expect("final revision"),
        revision + 1
    );
}

#[test]
fn recovery_write_preserves_import_record_at_current_revision() {
    let directory = scratch();
    let mut connection = open_in(directory.path());
    let mut imported = stack(
        STACK_ID,
        STACK_REPOSITORY_IDENTITY,
        vec![stack_node("feature", "01")],
        vec![stack_edge("feature", "main", true)],
    );
    imported.provenance = StackProvenanceRecord::Imported;
    let import = stack_import_record();
    assert!(create_stack(&mut connection, &imported, Some(&import)).expect("create import"));
    let revision = stack_revision(&mut connection, STACK_REPOSITORY_IDENTITY).expect("revision");
    imported.nodes[0].tip_oid = crate::sql_support::seeded_oid("02");
    write_stack_at_revision(&mut connection, &imported, Some(&import), revision)
        .expect("recovery write");
    let stored = load_stack_with_import(&mut connection, STACK_ID, STACK_REPOSITORY_IDENTITY)
        .expect("load stack")
        .expect("stack exists");
    assert_eq!(stored.stack.nodes[0].tip_oid, imported.nodes[0].tip_oid);
    assert_eq!(stored.import, Some(import));
}
