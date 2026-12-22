use shared_errors::{Error, TeamDocumentRejection};
use store::SqlStore;
use team_docs::TeamDocumentKind;
use tempfile::TempDir;
use workspace_runtime::repository_scope::{
    GrantSource, RepositoryAdmission, RepositoryScope, repository_identity_from_directory,
};
use workspace_runtime::team_identity::{
    create_graph_document, device_identity, list_changes, revert_change,
};

use crate::memory_key_vault::memory_vault;

const DOCUMENT: &str = "stack-edges";

fn fixture() -> (TempDir, SqlStore, RepositoryAdmission) {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().canonicalize().unwrap().join("repository");
    git2::Repository::init(&path).unwrap();
    let scope = RepositoryScope::default();
    let identity = repository_identity_from_directory(&path).unwrap();
    scope.grant_repository_identity(identity, &path, GrantSource::UserDialog).unwrap();
    let admission = scope.admit(&path).unwrap();
    let store = store::open_app_sql_store(directory.path()).unwrap();
    (directory, store, admission)
}

#[test]
fn the_first_revert_with_a_replaced_device_key_succeeds() {
    let (_directory, store, admission) = fixture();
    let (old, new) = (memory_vault(), memory_vault());
    let created = create_graph_document(&store, old.as_ref(), &admission, DOCUMENT).unwrap();
    let reverted = revert_change(&store, new.as_ref(), DOCUMENT, &created.id, None).unwrap();
    let new_device = device_identity(new.as_ref()).unwrap().device_id;
    assert_ne!(created.device, new_device);
    assert_eq!(reverted.device, new_device);
    let changes = list_changes(&store, DOCUMENT).unwrap();
    let states: Vec<_> = changes.iter().map(|change| (&change.id, change.reverted)).collect();
    assert_eq!(states, [(&created.id, true), (&reverted.id, false)]);
}

#[test]
fn a_graph_document_cannot_take_a_name_that_sync_reads_as_another_format() {
    let (_directory, store, admission) = fixture();
    let vault = memory_vault();
    for kind in TeamDocumentKind::ALL {
        let name = format!("{}-1", kind.document_prefix());
        let refused = create_graph_document(&store, vault.as_ref(), &admission, &name);
        assert!(matches!(
            refused,
            Err(Error::TeamDocument { reason: TeamDocumentRejection::ReservedIdentifier })
        ));
        assert_eq!(store::team_document_repository(&store, &name).unwrap(), None);
    }
}
