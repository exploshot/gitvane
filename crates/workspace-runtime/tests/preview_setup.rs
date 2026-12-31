use std::sync::{Arc, Mutex};

use git_fixtures::repository as fixture;
use git_fixtures::{commit_files, signature};
use shared_types::preview::PreviewConfigurationOutcome;
use shared_types::preview_recipe::PreviewRecipe;
use shared_types::preview_services::PreviewServiceRefusal;
use shared_types::recent_repositories::{RecentRepositoryEntry, RecentRepositoryProfile};
use shared_types::repository_configuration::ResolutionContext;
use store::{PREVIEW_SETUP_LIMIT, StoredPreviewSetup, open_app_sql_store};
use workspace_runtime::preview::forget_preview_places;
use workspace_runtime::preview_configuration::preview_configuration;
use workspace_runtime::preview_setup::{
    PreviewSetupChoices, PreviewValueStore, creatable_value, secret_value,
};
use workspace_runtime::repository_scope::repository_identity_from_directory;

const IMAGE: &str = "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const COMPOSE: &str = "services:\n  db:\n    image: postgres:18\n  api:\n    image: shop-local:latest\n    environment:\n      KEY: ${SIGNING_KEY:?set it}\n";
const MAKEFILE: &str = "build:\n\tdocker build -f backend/Dockerfile.local \\\n\t\t-t shop-local:latest backend\nweb:\n\tcd web && API_URL=http://localhost:8081 pnpm dev\n";
const SCRIPT: &str = "docker compose -f docker-compose.local.yml up -d\n";
const FILES: [(&str, &str); 4] = [
    ("web/package.json", r#"{"scripts":{"dev":"vite"}}"#),
    ("backend/docker-compose.local.yml", COMPOSE),
    ("backend/Dockerfile.local", "FROM debian:bookworm\n"),
    ("Makefile", MAKEFILE),
];

fn detected(held: &[&str]) -> PreviewRecipe {
    let held = held.iter().map(|name| (*name).to_owned()).collect();
    proposed(&FILES, PreviewSetupChoices { held, ..PreviewSetupChoices::default() })
}

fn proposed(files: &[(&str, &str)], choices: PreviewSetupChoices) -> PreviewRecipe {
    let (directory, repository) = fixture();
    let revision =
        commit_files(&repository, files, &signature("Preview Fixture", "preview@example.test"));
    let outcome = preview_configuration(
        directory.path().to_str().expect("path"),
        &revision,
        &ResolutionContext::default(),
        &|_| Some(IMAGE.to_owned()),
        true,
        None,
        &choices,
    );
    let PreviewConfigurationOutcome::Draft(draft) = outcome else {
        panic!("expected a detected draft: {outcome:?}");
    };
    draft.proposal.recipe.expect("recipe")
}

#[test]
fn a_local_compose_file_and_its_build_line_are_found_beside_the_frontend() {
    let recipe = detected(&[]);
    let paths: Vec<_> = recipe.files.iter().map(|file| file.path.as_str()).collect();
    for wanted in ["backend/docker-compose.local.yml", "backend/Dockerfile.local", "Makefile"] {
        assert!(paths.contains(&wanted), "{wanted} missing from {paths:?}");
    }
    let api = recipe.services.iter().find(|service| service.name == "api").expect("api");
    assert_eq!(api.build.as_deref(), Some("backend"));
    assert_eq!(api.refusals, [PreviewServiceRefusal::MissingVariable("SIGNING_KEY".to_owned())]);
}

#[test]
fn a_released_value_lets_the_service_start() {
    let recipe = detected(&["SIGNING_KEY"]);
    let api = recipe.services.iter().find(|service| service.name == "api").expect("api");
    assert!(api.refusals.is_empty(), "{:?}", api.refusals);
}

#[test]
fn only_passwords_secrets_and_salts_are_created() {
    let created = ["DB_PASSWORD", "REDIS_PASS", "SESSION_SECRET", "APP_SECRET_KEY", "HASH_SALT"];
    let asked = ["OAUTH_CLIENT_SECRET", "MAIL_API_KEY", "JWT_SIGNING_KEY", "PUBLIC_SALT", "HOST"];
    assert!(created.iter().all(|name| creatable_value(name)));
    assert!(!asked.iter().any(|name| creatable_value(name)));
    let hidden = ["ACCESS_TOKEN", "AWS_ACCESS_KEY", "DB_PASSWD", "GOOGLE_CREDENTIALS_JSON"];
    assert!(created.iter().chain(&hidden).all(|name| secret_value(name)));
    assert!(!["KEYCLOAK_URL", "DB_HOST"].iter().any(|name| secret_value(name)));
}

#[test]
fn a_single_start_script_is_chosen_unless_none_is_kept() {
    let files: Vec<_> = FILES.into_iter().chain([("backend/up.sh", SCRIPT)]).collect();
    let chosen = proposed(&files, PreviewSetupChoices::default());
    assert_eq!(chosen.start_script.as_deref(), Some("backend/up.sh"));
    let none =
        PreviewSetupChoices { start_script: Some(String::new()), ..PreviewSetupChoices::default() };
    assert_eq!(proposed(&files, none).start_script, None);
}

#[derive(Default)]
struct RemovedValues(Mutex<Vec<String>>);

impl PreviewValueStore for RemovedValues {
    fn read(&self, _repository_identity: &str) -> shared_errors::Result<Option<Vec<u8>>> {
        Ok(None)
    }

    fn write(&self, _repository_identity: &str, _values: &[u8]) -> shared_errors::Result<()> {
        Ok(())
    }

    fn remove(&self, repository_identity: &str) -> shared_errors::Result<()> {
        self.0.lock().expect("removed").push(repository_identity.to_owned());
        Ok(())
    }
}

fn kept_setup(repository_path: &str, repository_identity: &str) -> StoredPreviewSetup {
    StoredPreviewSetup {
        repository_path: repository_path.to_owned(),
        repository_identity: repository_identity.to_owned(),
        created_values: ["DB_PASSWORD".to_owned()].into(),
        ..StoredPreviewSetup::default()
    }
}

#[tokio::test]
async fn kept_values_stay_until_the_last_checkout_is_removed() {
    let data = tempfile::tempdir().expect("data");
    let store = Arc::new(open_app_sql_store(data.path()).expect("store"));
    let (directory, repository) = fixture();
    commit_files(&repository, &FILES, &signature("Preview Fixture", "preview@example.test"));
    let linked = data.path().join("linked");
    repository.worktree("linked", &linked, None).expect("worktree");
    let paths = [directory.path(), linked.as_path()].map(|path| path.display().to_string());
    let common = git_engine::repository_identity(&paths[0]).expect("common directory");
    let identity = repository_identity_from_directory(&common).expect("identity");
    store.keep_preview_setup(&kept_setup(&paths[0], identity.as_str())).expect("kept");
    let values = Arc::new(RemovedValues::default());
    let listed = |path: &String| RecentRepositoryEntry {
        path: path.clone(),
        opened_at: 1,
        availability: None,
        remote: None,
    };
    for (removed, left) in [(&paths[0], vec![listed(&paths[1])]), (&paths[1], Vec::new())] {
        let last = left.is_empty();
        store
            .replace_recent_repositories(RecentRepositoryProfile::Release, left)
            .await
            .expect("listed");
        let kept: Arc<dyn PreviewValueStore> = values.clone();
        forget_preview_places(Arc::clone(&store), kept, removed.clone()).await.expect("forgotten");
        assert_eq!(values.0.lock().expect("removed").len(), usize::from(last));
        let setup = store.preview_setup(identity.as_str()).expect("read");
        assert_eq!(setup.map(|held| held.repository_path), (!last).then(|| paths[1].clone()));
    }
}

#[test]
fn a_setup_over_the_limit_is_handed_back() {
    let data = tempfile::tempdir().expect("data");
    let store = open_app_sql_store(data.path()).expect("store");
    let keep = |index: usize| {
        store.keep_preview_setup(&kept_setup("/kept", &index.to_string())).expect("kept")
    };
    assert!((0..PREVIEW_SETUP_LIMIT).all(|index| keep(index).is_empty()));
    assert_eq!(keep(PREVIEW_SETUP_LIMIT), [kept_setup("/kept", "0")]);
}

#[tokio::test]
async fn removing_a_repository_removes_its_kept_values() {
    let data = tempfile::tempdir().expect("data");
    let store = Arc::new(open_app_sql_store(data.path()).expect("store"));
    let setup = kept_setup("/gone", "gone");
    store.keep_preview_setup(&setup).expect("kept");
    let values = Arc::new(RemovedValues::default());
    let kept: Arc<dyn PreviewValueStore> = values.clone();
    forget_preview_places(Arc::clone(&store), kept, "/gone".to_owned()).await.expect("forgotten");
    assert_eq!(*values.0.lock().expect("removed"), ["gone"]);
    assert_eq!(store.preview_setup("gone").expect("read"), None);
}
