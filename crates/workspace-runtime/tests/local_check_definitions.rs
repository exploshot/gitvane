use std::path::{Path, PathBuf};

use shared_errors::Error;
use shared_types::{
    ListLocalCheckDefinitionsRequest, LocalCheckDefinition, MAX_LOCAL_CHECK_ARGUMENT_BYTES,
    MAX_LOCAL_CHECK_ARGUMENTS, MAX_LOCAL_CHECK_NAME_BYTES, MAX_LOCAL_CHECK_PROGRAM_BYTES,
    MAX_LOCAL_CHECK_TIMEOUT_SECS, PutLocalCheckDefinitionRequest,
    RemoveLocalCheckDefinitionRequest,
};
use workspace_runtime::local_checks::{
    list_local_check_definitions, put_local_check_definition, remove_local_check_definition,
};

const TIMEOUT_SECS: u64 = 30;
const INVALID_DEFINITION_CASES: usize = 14;

struct Fixture {
    root: tempfile::TempDir,
    repository: PathBuf,
    store: store::SqlStore,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("fixture root");
        let repository = root.path().join("repository");
        git2::Repository::init(&repository).expect("fixture repository");
        let store = store::open_app_sql_store(&root.path().join("data")).expect("fixture store");
        Self { root, repository, store }
    }

    fn request(&self, definition: LocalCheckDefinition) -> PutLocalCheckDefinitionRequest {
        PutLocalCheckDefinitionRequest {
            repository_path: path_string(&self.repository),
            definition,
        }
    }

    async fn list(&self) -> Vec<LocalCheckDefinition> {
        list_local_check_definitions(
            &self.store,
            ListLocalCheckDefinitionsRequest { repository_path: path_string(&self.repository) },
        )
        .await
        .expect("definitions")
    }
}

fn path_string(path: &Path) -> String {
    path.to_str().expect("fixture path").to_owned()
}

fn definition(name: &str) -> LocalCheckDefinition {
    LocalCheckDefinition {
        name: name.to_owned(),
        program: "sh".to_owned(),
        args: vec!["-c".to_owned(), "exit 0".to_owned()],
        timeout_secs: TIMEOUT_SECS,
    }
}

#[tokio::test]
async fn definitions_upsert_by_name_and_list_in_name_order() {
    let fixture = Fixture::new();
    put_local_check_definition(&fixture.store, fixture.request(definition("zeta")))
        .await
        .expect("first definition");
    put_local_check_definition(&fixture.store, fixture.request(definition("alpha")))
        .await
        .expect("second definition");
    let initial = fixture.list().await;
    assert!(initial.len() >= 2);
    assert_eq!(initial, vec![definition("alpha"), definition("zeta")]);

    let replacement = LocalCheckDefinition {
        args: vec!["-c".to_owned(), "cargo test --locked".to_owned()],
        timeout_secs: MAX_LOCAL_CHECK_TIMEOUT_SECS,
        ..definition("alpha")
    };
    put_local_check_definition(&fixture.store, fixture.request(replacement.clone()))
        .await
        .expect("upsert");
    let updated = fixture.list().await;
    assert!(updated.len() >= 2);
    assert_eq!(updated, vec![replacement, definition("zeta")]);
}

#[tokio::test]
async fn linked_worktree_set_list_and_remove_use_common_identity() {
    let fixture = Fixture::new();
    let repository = git2::Repository::open(&fixture.repository).expect("repository");
    let mut index = repository.index().expect("index");
    let tree = repository.find_tree(index.write_tree().expect("tree id")).expect("tree");
    let signature = git2::Signature::now("Fixture", "fixture@example.test").expect("signature");
    repository
        .commit(Some("HEAD"), &signature, &signature, "initial", &tree, &[])
        .expect("initial commit");
    let linked = fixture.root.path().join("linked");
    repository.worktree("linked", &linked, None).expect("linked worktree");
    put_local_check_definition(
        &fixture.store,
        PutLocalCheckDefinitionRequest {
            repository_path: path_string(&linked),
            definition: definition("shared"),
        },
    )
    .await
    .expect("linked definition");
    let main_definitions = fixture.list().await;
    assert!(!main_definitions.is_empty());
    assert_eq!(main_definitions, vec![definition("shared")]);
    let linked_definitions = list_local_check_definitions(
        &fixture.store,
        ListLocalCheckDefinitionsRequest { repository_path: path_string(&linked) },
    )
    .await
    .expect("linked definitions");
    assert!(!linked_definitions.is_empty());
    assert_eq!(linked_definitions, main_definitions);
    assert!(
        remove_local_check_definition(
            &fixture.store,
            RemoveLocalCheckDefinitionRequest {
                repository_path: path_string(&linked),
                name: "shared".to_owned(),
            },
        )
        .await
        .expect("linked removal")
    );
    assert!(fixture.list().await.is_empty());
}

#[tokio::test]
async fn invalid_definitions_return_typed_errors_without_replacing_saved_values() {
    let fixture = Fixture::new();
    put_local_check_definition(&fixture.store, fixture.request(definition("saved")))
        .await
        .expect("saved definition");
    let mut invalid = Vec::new();
    for name in [
        String::new(),
        "\t".to_owned(),
        "a\0b".to_owned(),
        "n".repeat(MAX_LOCAL_CHECK_NAME_BYTES + 1),
    ] {
        invalid.push(LocalCheckDefinition { name, ..definition("saved") });
    }
    for program in [
        String::new(),
        "/bin/sh".to_owned(),
        "bin\\sh".to_owned(),
        "p\0q".to_owned(),
        "p".repeat(MAX_LOCAL_CHECK_PROGRAM_BYTES + 1),
    ] {
        invalid.push(LocalCheckDefinition { program, ..definition("saved") });
    }
    for args in [
        vec!["a\0b".to_owned()],
        vec!["a".repeat(MAX_LOCAL_CHECK_ARGUMENT_BYTES + 1)],
        vec!["arg".to_owned(); MAX_LOCAL_CHECK_ARGUMENTS + 1],
    ] {
        invalid.push(LocalCheckDefinition { args, ..definition("saved") });
    }
    for timeout_secs in [0, MAX_LOCAL_CHECK_TIMEOUT_SECS + 1] {
        invalid.push(LocalCheckDefinition { timeout_secs, ..definition("saved") });
    }
    let mut rejected = 0;
    for definition in invalid {
        let result = put_local_check_definition(&fixture.store, fixture.request(definition)).await;
        assert!(matches!(result, Err(Error::Validation { .. })));
        rejected += 1;
    }
    assert!(rejected >= INVALID_DEFINITION_CASES);
    let saved = fixture.list().await;
    assert!(!saved.is_empty());
    assert_eq!(saved, vec![definition("saved")]);
}
