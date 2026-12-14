use std::sync::Mutex;

use shared_errors::{Error, Result, TeamDocumentRejection};
use team_docs::{GraphOp, KeyVault, SignedChange};
use workspace_runtime::team_identity::{EdgeEdit, edit_existing_document_edge, local_device_key};

const DOCUMENT: &str = "scoped-document";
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
) -> Result<workspace_runtime::team_identity::ChangeSummary> {
    edit_existing_document_edge(
        store,
        vault,
        repository,
        DOCUMENT,
        NODE_A,
        NODE_B,
        None,
        EdgeEdit::Link,
    )
}

#[test]
fn edge_edits_are_limited_to_the_bound_repository() {
    let directory = tempfile::tempdir().expect("directory");
    let store = store::open_app_sql_store(directory.path()).expect("store");
    let vault = MemoryVault::default();
    let key = local_device_key(&store, &vault).expect("key");
    let seed =
        SignedChange::sign(&key, DOCUMENT, None, vec![GraphOp::AddNode(NODE_A.into())], None)
            .expect("seed");
    let head = store::read_team_log(&store, DOCUMENT).expect("log").head;
    store::append_team_change_after(
        &store,
        DOCUMENT,
        &seed.id().to_hex(),
        &serde_json::to_vec(&seed).expect("encode"),
        head,
    )
    .expect("append");

    assert!(matches!(
        link(&store, &vault, OWN_REPOSITORY),
        Err(Error::TeamDocument { reason: TeamDocumentRejection::OutsideRunScope })
    ));
    store::bind_team_document(&store, DOCUMENT, OWN_REPOSITORY).expect("bind");
    assert!(matches!(
        link(&store, &vault, OTHER_REPOSITORY),
        Err(Error::TeamDocument { reason: TeamDocumentRejection::OutsideRunScope })
    ));
    assert_eq!(link(&store, &vault, OWN_REPOSITORY).expect("in scope").operations, 2);
}
