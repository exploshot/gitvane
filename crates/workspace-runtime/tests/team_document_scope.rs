use std::sync::Mutex;

use git2::Repository;
use shared_errors::{Error, Result, TeamDocumentRejection};
use team_docs::{GraphOp, KeyVault, SignedChange};
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryAdmission, RepositoryScope, repository_identity_from_directory,
};
use workspace_runtime::team_identity::{
    ChangeSummary, EdgeEdit, EdgeEditRequest, create_graph_document, edit_existing_document_edge,
    local_device_key,
};

const BOUND_DOCUMENT: &str = "scoped-document";
const UNBOUND_DOCUMENT: &str = "unbound-document";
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

fn admit(root: &std::path::Path, name: &str) -> (RepositoryAdmission, String) {
    let path = root.join(name);
    Repository::init(&path).expect("repository");
    let path = path.canonicalize().expect("canonical");
    let scope = RepositoryScope::default();
    let identity = repository_identity_from_directory(&path).expect("identity");
    scope
        .grant_repository_identity(identity.clone(), &path, GrantSource::UserDialog)
        .expect("grant");
    let admission = scope.admit(&path).expect("admission");
    let bound = repository_identity_from_directory(admission.common()).expect("bound identity");
    (admission, bound.as_str().to_owned())
}

fn link(
    store: &store::SqlStore,
    vault: &MemoryVault,
    repository: &str,
    document: &str,
) -> Result<ChangeSummary> {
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

fn outside_scope(result: Result<ChangeSummary>) -> bool {
    matches!(result, Err(Error::TeamDocument { reason: TeamDocumentRejection::OutsideRunScope }))
}

#[test]
fn edge_edits_are_limited_to_the_creating_repository() {
    let directory = tempfile::tempdir().expect("directory");
    let store = store::open_app_sql_store(directory.path()).expect("store");
    let vault = MemoryVault::default();
    let (own, own_identity) = admit(directory.path(), "own");
    let (_, other_identity) = admit(directory.path(), "other");
    create_graph_document(&store, &vault, &own, BOUND_DOCUMENT).expect("create");
    let key = local_device_key(&store, &vault, &own_identity).expect("key");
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

    assert!(outside_scope(link(&store, &vault, &other_identity, BOUND_DOCUMENT)));
    assert!(outside_scope(link(&store, &vault, &own_identity, UNBOUND_DOCUMENT)));
    assert_eq!(
        link(&store, &vault, &own_identity, BOUND_DOCUMENT).expect("in scope").operations,
        3
    );
}
