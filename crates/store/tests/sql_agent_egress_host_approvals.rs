use store::{agent_egress_hosts_approved, approve_agent_egress_hosts, open_app_sql_store};

const REPOSITORY: &str = "repository-a";
const OTHER_REPOSITORY: &str = "repository-b";
const FIRST_DIGEST: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const CHANGED_DIGEST: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

#[test]
fn egress_host_approval_is_durable_and_scoped_to_repository_and_digest() {
    let root = tempfile::tempdir().expect("temporary root");
    let store = open_app_sql_store(root.path()).expect("store");
    assert!(!agent_egress_hosts_approved(&store, REPOSITORY, FIRST_DIGEST).expect("unapproved"));
    approve_agent_egress_hosts(&store, REPOSITORY, FIRST_DIGEST).expect("approve");
    drop(store);
    let reopened = open_app_sql_store(root.path()).expect("reopened store");
    assert!(agent_egress_hosts_approved(&reopened, REPOSITORY, FIRST_DIGEST).expect("approved"));
    assert!(
        !agent_egress_hosts_approved(&reopened, REPOSITORY, CHANGED_DIGEST).expect("changed set")
    );
    assert!(
        !agent_egress_hosts_approved(&reopened, OTHER_REPOSITORY, FIRST_DIGEST)
            .expect("other repository")
    );
    assert!(approve_agent_egress_hosts(&reopened, REPOSITORY, "not-a-digest").is_err());
}
