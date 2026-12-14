use std::sync::Mutex;

use shared_errors::{Error, Result, TeamDocumentRejection};
use team_docs::{GraphOp, KeyVault, SignedChange};
use workspace_runtime::team_identity::{
    DocumentCreation, EdgeEdit, EdgeEditRequest, create_graph_document,
    edit_existing_document_edge, local_device_key,
};

const BOUND_DOCUMENT: &str = "scoped-document";
const UNBOUND_DOCUMENT: &str = "unbound-document";
const OWN_REPOSITORY: &str = "repository-own";
const OTHER_REPOSITORY: &str = "repository-other";
const NODE_A: &str = "a";
const NODE_B: &str = "b";

#[derive(Default)]
struct MemoryVault(Mutex<Option<Vec<u8>>>);

impl KeyVault for MemoryVault {
    fn read(&self) -> Result<Option<Vec<u8>>> {
        Ok(self.0.lock().expect("vault").clone())
    }

    fn write(&self, secret: &[u8]) -> Result<()> {
        *self.0.lock().expect("vault") = Some(secret.to_vec());
        Ok(())
    }
}

fn link(
    store: &store::SqlStore,
    vault: &MemoryVault,
    repository: &str,
    document: &str,
) -> Result<workspace_runtime::team_identity::ChangeSummary> {
    edit_existing_document_edge(
        store,
        vault,
        EdgeEditRequest {
            repository,
            document,
            from: NODE_A,
            to: NODE_B,
            agent: None,
            edit: EdgeEdit::Link,
        },
    )
}

fn outside_scope(result: Result<workspace_runtime::team_identity::ChangeSummary>) -> bool {
    matches!(result, Err(Error::TeamDocument { reason: TeamDocumentRejection::OutsideRunScope }))
}

#[test]
fn edge_edits_are_limited_to_the_creating_repository() {
    let directory = tempfile::tempdir().expect("directory");
    let store = store::open_app_sql_store(directory.path()).expect("store");
    let vault = MemoryVault::default();
    create_graph_document(
        &store,
        &vault,
        DocumentCreation {
            repository: OWN_REPOSITORY,
            document: BOUND_DOCUMENT,
            nodes: &[NODE_A.to_owned()],
        },
    )
    .expect("create");
    let key = local_device_key(&store, &vault).expect("key");
    let seed = SignedChange::sign(
        &key,
        UNBOUND_DOCUMENT,
        None,
        vec![GraphOp::AddNode(NODE_A.into())],
        None,
    )
    .expect("seed");
    let head = store::read_team_log(&store, UNBOUND_DOCUMENT).expect("log").head;
    store::append_team_change_after(
        &store,
        UNBOUND_DOCUMENT,
        &seed.id().to_hex(),
        &serde_json::to_vec(&seed).expect("encode"),
        head,
    )
    .expect("append");

    assert!(outside_scope(link(&store, &vault, OTHER_REPOSITORY, BOUND_DOCUMENT)));
    assert!(outside_scope(link(&store, &vault, OWN_REPOSITORY, UNBOUND_DOCUMENT)));
    assert_eq!(
        link(&store, &vault, OWN_REPOSITORY, BOUND_DOCUMENT).expect("in scope").operations,
        2
    );
}
