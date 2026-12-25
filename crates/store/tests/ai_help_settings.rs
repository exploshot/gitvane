use std::fs;

use shared_types::{AiHelpModelAssignment, AiHelpService, AiHelpSettings, RepositoryIdentity};
use store::{
    ai_help_paid_use_recorded, delete_ai_help_consent, get_ai_help_consent, get_ai_help_settings,
    list_ai_help_consents, open_app_sql_store, record_ai_help_paid_use, set_ai_help_consent,
    set_ai_help_settings,
};

const SET_AT_MS: i64 = 10_000;
const SERVICE_IDENTITY: &str = "http://192.168.1.20:11434/v1";

fn repository(root: &std::path::Path) -> std::path::PathBuf {
    let path = root.join("repo");
    fs::create_dir_all(&path).expect("create repository");
    path
}

fn canonical(path: &std::path::Path) -> String {
    path.to_string_lossy().into_owned()
}

#[test]
fn settings_are_off_by_default_and_round_trip() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = open_app_sql_store(scratch.path()).expect("store");

    assert_eq!(get_ai_help_settings(&store).expect("get"), AiHelpSettings::default());

    let settings = AiHelpSettings {
        service: AiHelpService::Local { address: "http://localhost:11434/v1".to_owned() },
        models: AiHelpModelAssignment::Shared { model: "llama3".to_owned() },
    };
    set_ai_help_settings(&store, &settings).expect("set");

    assert_eq!(get_ai_help_settings(&store).expect("get after set"), settings);
}

#[test]
fn consent_is_scoped_to_repository_and_service() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = open_app_sql_store(scratch.path()).expect("store");
    let repo = repository(scratch.path());
    let identity = RepositoryIdentity::from_directory(&repo).expect("identity");
    let directory = canonical(&repo);

    assert_eq!(
        get_ai_help_consent(&store, &directory, identity.as_str(), SERVICE_IDENTITY).expect("get"),
        None
    );

    set_ai_help_consent(&store, &directory, identity.as_str(), SERVICE_IDENTITY, true, SET_AT_MS)
        .expect("set consent");

    assert_eq!(
        get_ai_help_consent(&store, &directory, identity.as_str(), SERVICE_IDENTITY).expect("get"),
        Some(true)
    );
    assert_eq!(
        get_ai_help_consent(&store, &directory, identity.as_str(), "https://openrouter.ai/api/v1")
            .expect("get other service"),
        None
    );
}

#[test]
fn a_replaced_repository_loses_its_consent() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = open_app_sql_store(scratch.path()).expect("store");
    let repo = repository(scratch.path());
    let directory = canonical(&repo);
    let identity = RepositoryIdentity::from_directory(&repo).expect("identity");

    set_ai_help_consent(&store, &directory, identity.as_str(), SERVICE_IDENTITY, true, SET_AT_MS)
        .expect("set consent");

    fs::rename(&repo, scratch.path().join("moved")).expect("move repository away");
    fs::create_dir_all(&repo).expect("replace repository");
    let replaced_identity = RepositoryIdentity::from_directory(&repo).expect("new identity");
    assert_ne!(replaced_identity, identity);

    assert_eq!(
        get_ai_help_consent(&store, &directory, replaced_identity.as_str(), SERVICE_IDENTITY)
            .expect("get"),
        None
    );
}

#[test]
fn consents_list_and_delete_by_repository_and_service() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = open_app_sql_store(scratch.path()).expect("store");
    let repo = repository(scratch.path());
    let identity = RepositoryIdentity::from_directory(&repo).expect("identity");
    let directory = canonical(&repo);

    assert_eq!(list_ai_help_consents(&store).expect("list before set"), Vec::new());

    set_ai_help_consent(&store, &directory, identity.as_str(), SERVICE_IDENTITY, true, SET_AT_MS)
        .expect("set consent");

    let listed = list_ai_help_consents(&store).expect("list after set");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].0, directory);
    assert!(listed[0].1.granted);
    assert_eq!(listed[0].1.set_at_ms, SET_AT_MS);

    assert!(
        !delete_ai_help_consent(&store, &directory, "https://openrouter.ai/api/v1")
            .expect("delete missing service")
    );
    assert!(delete_ai_help_consent(&store, &directory, SERVICE_IDENTITY).expect("delete present"));
    assert_eq!(list_ai_help_consents(&store).expect("list after delete"), Vec::new());
}

#[test]
fn a_paid_use_belongs_to_one_clone_and_is_forgotten_with_the_consent() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = open_app_sql_store(scratch.path()).expect("store");
    let recorded = |clone: &str, service: &str| {
        ai_help_paid_use_recorded(&store, "/code/project", clone, service).expect("paid use")
    };

    assert!(!recorded("clone", SERVICE_IDENTITY));
    record_ai_help_paid_use(&store, "/code/project", "clone", SERVICE_IDENTITY).expect("record");
    assert!(recorded("clone", SERVICE_IDENTITY));
    assert!(!recorded("other clone", SERVICE_IDENTITY));
    assert!(!recorded("clone", "https://openrouter.ai/api/v1"));

    delete_ai_help_consent(&store, "/code/project", SERVICE_IDENTITY).expect("forget");
    assert!(!recorded("clone", SERVICE_IDENTITY));
}
