use std::fs;

use redb::{Database, TableDefinition};
use shared_types::{AiHelpModelAssignment, AiHelpService, AiHelpSettings, RepositoryIdentity};
use store::engine::{AI_HELP_CONSENT, RecordKey};
use store::{
    ai_help_paid_use_recorded, durable_engine_path, forget_ai_help_consent, get_ai_help_consent,
    get_ai_help_settings, list_ai_help_consents, open_app_sql_store, record_ai_help_paid_use,
    set_ai_help_consent, set_ai_help_settings,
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
fn consents_are_listed_and_forgotten_by_their_id() {
    let scratch = tempfile::tempdir().expect("scratch");
    let store = open_app_sql_store(scratch.path()).expect("store");
    let repo = repository(scratch.path());
    let identity = RepositoryIdentity::from_directory(&repo).expect("identity");
    let directory = canonical(&repo);

    assert!(list_ai_help_consents(&store).expect("list before set").is_empty());

    set_ai_help_consent(&store, &directory, identity.as_str(), SERVICE_IDENTITY, true, SET_AT_MS)
        .expect("set consent");

    let listed = list_ai_help_consents(&store).expect("list after set");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].repository_directory.as_ref().expect("directory"), &directory);
    let consent = listed[0].consent.as_ref().expect("consent");
    assert!(consent.granted);
    assert_eq!(consent.set_at_ms, SET_AT_MS);

    assert!(!forget_ai_help_consent(&store, "0000000000000000").expect("forget a missing one"));
    assert!(forget_ai_help_consent(&store, &listed[0].id).expect("forget"));
    assert!(list_ai_help_consents(&store).expect("list after forget").is_empty());
}

#[test]
fn unreadable_consents_are_listed_next_to_readable_ones_and_can_be_forgotten() {
    const RAW_RECORDS: TableDefinition<&[u8], &[u8]> = TableDefinition::new("engine_records");
    let scratch = tempfile::tempdir().expect("scratch");
    let store = open_app_sql_store(scratch.path()).expect("store");
    set_ai_help_consent(&store, "/code/kept", "clone", SERVICE_IDENTITY, true, SET_AT_MS)
        .expect("set consent");
    drop(store);
    let newer_value = RecordKey::new().text("/code/newer").text(SERVICE_IDENTITY);
    let database = Database::create(durable_engine_path(scratch.path())).expect("raw open");
    let transaction = database.begin_write().expect("raw write");
    {
        let mut table = transaction.open_table(RAW_RECORDS).expect("raw table");
        for key in [newer_value.as_bytes(), b"/code/cut off".as_slice()] {
            let key = [AI_HELP_CONSENT.prefix().bytes, key].concat();
            table
                .insert(key.as_slice(), [0, 0, 0, 0, 0, 0, 0, 1, u8::MAX].as_slice())
                .expect("raw insert");
        }
    }
    transaction.commit().expect("raw commit");
    drop(database);

    let store = open_app_sql_store(scratch.path()).expect("reopen");
    let (readable, unreadable): (Vec<_>, Vec<_>) = list_ai_help_consents(&store)
        .expect("list")
        .into_iter()
        .partition(|saved| saved.consent.is_ok());
    assert_eq!(readable.len(), 1);
    assert_eq!(readable[0].repository_directory.as_ref().expect("directory"), "/code/kept");
    assert_eq!(unreadable.len(), 2);
    let known = unreadable
        .iter()
        .filter_map(|saved| saved.repository_directory.as_ref().ok())
        .collect::<Vec<_>>();
    assert_eq!(known, ["/code/newer"]);
    assert!(get_ai_help_consent(&store, "/code/newer", "clone", SERVICE_IDENTITY).is_err());

    for saved in &unreadable {
        assert!(forget_ai_help_consent(&store, &saved.id).expect("forget"));
    }
    assert_eq!(list_ai_help_consents(&store).expect("list after forget").len(), 1);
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

    set_ai_help_consent(&store, "/code/project", "clone", SERVICE_IDENTITY, true, SET_AT_MS)
        .expect("set consent");
    let listed = list_ai_help_consents(&store).expect("list");
    assert!(forget_ai_help_consent(&store, &listed[0].id).expect("forget"));
    assert!(!recorded("clone", SERVICE_IDENTITY));
}
