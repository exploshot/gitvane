use shared_errors::{Error, StackRejection};
use store::{StackGroup, StackProvenanceRecord};

use crate::sql_support::{
    STACK_OTHER_REPOSITORY_IDENTITY, STACK_REPOSITORY_IDENTITY, open_stack_engine, scratch, stack,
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
    let app = open_stack_engine(directory.path());
    let peer = &app;
    assert_eq!(
        StackGroup::new(&app).stack_revision(STACK_REPOSITORY_IDENTITY).expect("initial revision"),
        INITIAL_REVISION
    );

    let mut record = stack(
        STACK_ID,
        STACK_REPOSITORY_IDENTITY,
        vec![stack_node("feature", "01")],
        vec![stack_edge("feature", "main", true)],
    );
    assert!(StackGroup::new(peer).create_stack(&record, None).expect("peer create"));
    assert_eq!(
        StackGroup::new(&app).stack_revision(STACK_REPOSITORY_IDENTITY).expect("created revision"),
        CREATED_REVISION
    );

    record.nodes[0].tip_oid = crate::sql_support::seeded_oid("02");
    record.updated_at_unix_ms += 1;
    StackGroup::new(peer).write_stack(&record).expect("peer update");
    assert_eq!(
        StackGroup::new(&app).stack_revision(STACK_REPOSITORY_IDENTITY).expect("updated revision"),
        UPDATED_REVISION
    );

    assert!(
        StackGroup::new(peer)
            .delete_stack(STACK_ID, STACK_REPOSITORY_IDENTITY)
            .expect("peer delete")
    );
    assert_eq!(
        StackGroup::new(&app).stack_revision(STACK_REPOSITORY_IDENTITY).expect("deleted revision"),
        DELETED_REVISION
    );
}

#[test]
fn stack_revision_is_scoped_to_repository_identity() {
    let directory = scratch();
    let connection = open_stack_engine(directory.path());
    let record = stack(
        STACK_ID,
        STACK_REPOSITORY_IDENTITY,
        vec![stack_node("feature", "01")],
        vec![stack_edge("feature", "main", true)],
    );
    assert!(StackGroup::new(&connection).create_stack(&record, None).expect("create stack"));
    assert_eq!(
        StackGroup::new(&connection)
            .stack_revision(STACK_REPOSITORY_IDENTITY)
            .expect("own revision"),
        CREATED_REVISION
    );
    assert_eq!(
        StackGroup::new(&connection)
            .stack_revision(STACK_OTHER_REPOSITORY_IDENTITY)
            .expect("other revision"),
        INITIAL_REVISION
    );
}

#[test]
fn recovery_write_rejects_stale_revision_without_overwriting_peer_update() {
    let directory = scratch();
    let app = open_stack_engine(directory.path());
    let peer = &app;
    let original = stack(
        STACK_ID,
        STACK_REPOSITORY_IDENTITY,
        vec![stack_node("feature", "01")],
        vec![stack_edge("feature", "main", true)],
    );
    assert!(StackGroup::new(&app).create_stack(&original, None).expect("create stack"));
    let preview_revision =
        StackGroup::new(&app).stack_revision(STACK_REPOSITORY_IDENTITY).expect("preview");
    let mut peer_update = original.clone();
    peer_update.nodes[0].tip_oid = crate::sql_support::seeded_oid("02");
    StackGroup::new(peer).write_stack(&peer_update).expect("peer update");
    let mut stale_update = original;
    stale_update.nodes[0].tip_oid = crate::sql_support::seeded_oid("03");
    let error = StackGroup::new(&app)
        .write_stack_at_revision(&stale_update, None, preview_revision)
        .expect_err("stale recovery write");
    assert!(matches!(
        error,
        Error::Stack { reason: StackRejection::StackRecoveryPreviewStale { .. } }
    ));
    let stored = StackGroup::new(&app)
        .load_stack_with_import(STACK_ID, STACK_REPOSITORY_IDENTITY)
        .expect("load stack")
        .expect("stack exists");
    assert_eq!(stored.stack.nodes[0].tip_oid, peer_update.nodes[0].tip_oid);
    assert_eq!(
        StackGroup::new(&app).stack_revision(STACK_REPOSITORY_IDENTITY).expect("final revision"),
        preview_revision + 1
    );
}

#[test]
fn recovery_write_accepts_current_revision_and_advances_it() {
    let directory = scratch();
    let connection = open_stack_engine(directory.path());
    let original = stack(
        STACK_ID,
        STACK_REPOSITORY_IDENTITY,
        vec![stack_node("feature", "01")],
        vec![stack_edge("feature", "main", true)],
    );
    assert!(StackGroup::new(&connection).create_stack(&original, None).expect("create stack"));
    let revision =
        StackGroup::new(&connection).stack_revision(STACK_REPOSITORY_IDENTITY).expect("revision");
    let mut updated = original;
    updated.nodes[0].tip_oid = crate::sql_support::seeded_oid("02");
    StackGroup::new(&connection)
        .write_stack_at_revision(&updated, None, revision)
        .expect("recovery write");
    let stored = StackGroup::new(&connection)
        .load_stack_with_import(STACK_ID, STACK_REPOSITORY_IDENTITY)
        .expect("load stack")
        .expect("stack exists");
    assert_eq!(stored.stack.nodes[0].tip_oid, updated.nodes[0].tip_oid);
    assert_eq!(
        StackGroup::new(&connection)
            .stack_revision(STACK_REPOSITORY_IDENTITY)
            .expect("final revision"),
        revision + 1
    );
}

#[test]
fn recovery_write_preserves_import_record_at_current_revision() {
    let directory = scratch();
    let connection = open_stack_engine(directory.path());
    let mut imported = stack(
        STACK_ID,
        STACK_REPOSITORY_IDENTITY,
        vec![stack_node("feature", "01")],
        vec![stack_edge("feature", "main", true)],
    );
    imported.provenance = StackProvenanceRecord::Imported;
    let import = stack_import_record();
    assert!(
        StackGroup::new(&connection).create_stack(&imported, Some(&import)).expect("create import")
    );
    let revision =
        StackGroup::new(&connection).stack_revision(STACK_REPOSITORY_IDENTITY).expect("revision");
    imported.nodes[0].tip_oid = crate::sql_support::seeded_oid("02");
    StackGroup::new(&connection)
        .write_stack_at_revision(&imported, Some(&import), revision)
        .expect("recovery write");
    let stored = StackGroup::new(&connection)
        .load_stack_with_import(STACK_ID, STACK_REPOSITORY_IDENTITY)
        .expect("load stack")
        .expect("stack exists");
    assert_eq!(stored.stack.nodes[0].tip_oid, imported.nodes[0].tip_oid);
    assert_eq!(stored.import, Some(import));
}
