use std::path::{Path, PathBuf};

use shared_errors::Error;
use shared_types::{
    BUILTIN_LOCAL_CHECK_RESULTS, ListLocalCheckDefinitionsRequest, LocalCheckDefinition,
    MAX_LOCAL_CHECK_ARGUMENT_BYTES, MAX_LOCAL_CHECK_ARGUMENTS, MAX_LOCAL_CHECK_DEFINITIONS,
    MAX_LOCAL_CHECK_NAME_BYTES, MAX_LOCAL_CHECK_PROGRAM_BYTES, MAX_LOCAL_CHECK_TIMEOUT_SECS,
    PutLocalCheckDefinitionRequest, RemoveLocalCheckDefinitionRequest,
};
use workspace_runtime::local_checks::{
    list_local_check_definitions, put_local_check_definition, remove_local_check_definition,
};

const TIMEOUT_SECS: u64 = 30;
const INVALID_DEFINITION_CASES: usize = 14;
const INVALID_NAME_CASES: usize = 4;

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
async fn removal_reports_presence_and_preserves_other_definitions() {
    let fixture = Fixture::new();
    for name in ["remove-me", "keep-me"] {
        put_local_check_definition(&fixture.store, fixture.request(definition(name)))
            .await
            .expect("seed definition");
    }
    let initial = fixture.list().await;
    assert!(initial.len() >= 2);
    let request = RemoveLocalCheckDefinitionRequest {
        repository_path: path_string(&fixture.repository),
        name: "remove-me".to_owned(),
    };
    assert!(remove_local_check_definition(&fixture.store, request.clone()).await.expect("remove"));
    assert!(!remove_local_check_definition(&fixture.store, request).await.expect("missing"));
    let remaining = fixture.list().await;
    assert!(!remaining.is_empty());
    assert_eq!(remaining, vec![definition("keep-me")]);
}

#[tokio::test]
async fn definitions_are_scoped_to_repository_identity() {
    let fixture = Fixture::new();
    let other = fixture.root.path().join("other");
    git2::Repository::init(&other).expect("other repository");
    put_local_check_definition(&fixture.store, fixture.request(definition("shared-name")))
        .await
        .expect("first repository definition");
    let other_definition = LocalCheckDefinition {
        args: vec!["-c".to_owned(), "cargo test --locked".to_owned()],
        ..definition("shared-name")
    };
    put_local_check_definition(
        &fixture.store,
        PutLocalCheckDefinitionRequest {
            repository_path: path_string(&other),
            definition: other_definition.clone(),
        },
    )
    .await
    .expect("other repository definition");
    let first = fixture.list().await;
    assert!(!first.is_empty());
    assert_eq!(first, vec![definition("shared-name")]);
    assert!(
        remove_local_check_definition(
            &fixture.store,
            RemoveLocalCheckDefinitionRequest {
                repository_path: path_string(&fixture.repository),
                name: "shared-name".to_owned(),
            },
        )
        .await
        .expect("first repository removal")
    );
    let other = list_local_check_definitions(
        &fixture.store,
        ListLocalCheckDefinitionsRequest { repository_path: path_string(&other) },
    )
    .await
    .expect("other definitions");
    assert!(!other.is_empty());
    assert_eq!(other, vec![other_definition]);
    assert!(fixture.list().await.is_empty());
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

#[tokio::test]
async fn builtin_names_are_rejected_without_changing_saved_definitions() {
    let fixture = Fixture::new();
    put_local_check_definition(&fixture.store, fixture.request(definition("saved")))
        .await
        .expect("saved definition");
    let mut rejected = 0;
    for name in ["cargo-dependencies", "npm-dependencies", "cargo-lint", "npm-lint"] {
        let result =
            put_local_check_definition(&fixture.store, fixture.request(definition(name))).await;
        assert!(matches!(result, Err(Error::Validation { .. })));
        rejected += 1;
    }
    assert!(rejected >= BUILTIN_LOCAL_CHECK_RESULTS);
    let saved = fixture.list().await;
    assert!(!saved.is_empty());
    assert_eq!(saved, vec![definition("saved")]);
}

#[tokio::test]
async fn invalid_removal_names_return_typed_errors_and_preserve_definitions() {
    let fixture = Fixture::new();
    put_local_check_definition(&fixture.store, fixture.request(definition("saved")))
        .await
        .expect("saved definition");
    let mut rejected = 0;
    for name in [
        String::new(),
        "\t".to_owned(),
        "a\0b".to_owned(),
        "n".repeat(MAX_LOCAL_CHECK_NAME_BYTES + 1),
    ] {
        let result = remove_local_check_definition(
            &fixture.store,
            RemoveLocalCheckDefinitionRequest {
                repository_path: path_string(&fixture.repository),
                name,
            },
        )
        .await;
        assert!(matches!(result, Err(Error::Validation { .. })));
        rejected += 1;
    }
    assert!(rejected >= INVALID_NAME_CASES);
    let saved = fixture.list().await;
    assert!(!saved.is_empty());
    assert_eq!(saved, vec![definition("saved")]);
}

#[tokio::test]
async fn definition_limit_refuses_insert_but_allows_upsert_and_removal() {
    let fixture = Fixture::new();
    for index in 0..MAX_LOCAL_CHECK_DEFINITIONS {
        put_local_check_definition(
            &fixture.store,
            fixture.request(definition(&format!("check-{index}"))),
        )
        .await
        .expect("definition within limit");
    }
    let initial = fixture.list().await;
    assert!(initial.len() >= MAX_LOCAL_CHECK_DEFINITIONS);
    assert_eq!(initial.len(), MAX_LOCAL_CHECK_DEFINITIONS);
    let result =
        put_local_check_definition(&fixture.store, fixture.request(definition("overflow"))).await;
    assert!(matches!(result, Err(Error::Validation { .. })));
    let replacement = LocalCheckDefinition {
        args: vec!["-c".to_owned(), "cargo test --locked".to_owned()],
        ..definition("check-0")
    };
    put_local_check_definition(&fixture.store, fixture.request(replacement.clone()))
        .await
        .expect("upsert at limit");
    let updated = fixture.list().await;
    assert!(updated.len() >= MAX_LOCAL_CHECK_DEFINITIONS);
    assert_eq!(updated.len(), MAX_LOCAL_CHECK_DEFINITIONS);
    assert!(updated.contains(&replacement));
    assert!(
        remove_local_check_definition(
            &fixture.store,
            RemoveLocalCheckDefinitionRequest {
                repository_path: path_string(&fixture.repository),
                name: "check-0".to_owned(),
            }
        )
        .await
        .expect("remove at limit")
    );
    put_local_check_definition(&fixture.store, fixture.request(definition("replacement")))
        .await
        .expect("insert after removal");
    let restored = fixture.list().await;
    assert!(restored.len() >= MAX_LOCAL_CHECK_DEFINITIONS);
    assert_eq!(restored.len(), MAX_LOCAL_CHECK_DEFINITIONS);
    assert!(restored.contains(&definition("replacement")));
}

#[tokio::test]
async fn operations_refuse_non_repository_paths() {
    let fixture = Fixture::new();
    let non_repository = fixture.root.path().join("not-a-repository");
    std::fs::create_dir(&non_repository).expect("non repository directory");
    let repository_path = path_string(&non_repository);
    assert!(
        put_local_check_definition(
            &fixture.store,
            PutLocalCheckDefinitionRequest {
                repository_path: repository_path.clone(),
                definition: definition("check"),
            }
        )
        .await
        .is_err()
    );
    assert!(
        list_local_check_definitions(
            &fixture.store,
            ListLocalCheckDefinitionsRequest { repository_path: repository_path.clone() }
        )
        .await
        .is_err()
    );
    assert!(
        remove_local_check_definition(
            &fixture.store,
            RemoveLocalCheckDefinitionRequest { repository_path, name: "check".to_owned() }
        )
        .await
        .is_err()
    );
}
