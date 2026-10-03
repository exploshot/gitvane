use store::{create_stack, delete_stack, stack_revision, write_stack};

use crate::sql_support::{
    STACK_OTHER_REPOSITORY_IDENTITY, STACK_REPOSITORY_IDENTITY, open_in, scratch, stack,
    stack_edge, stack_node,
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
