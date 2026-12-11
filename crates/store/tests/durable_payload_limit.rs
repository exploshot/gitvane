use shared_types::{WorkspaceSession, WorkspaceTab};
use store::engine::{AUTHORIZED_REPOSITORIES, RecordKey, WORKSPACE_SESSION};
use store::{
    DURABLE_RECORD_BUDGET_BYTES, DURABLE_RECORD_ENCODING_VERSION, DurableGrantee,
    WORKSPACE_SESSION_CURRENT_SLOT, get_raw_durable_blob_for_test, get_workspace_session,
    load_authorized_repositories, open_app_sql_store, put_raw_durable_blob_for_test,
    put_workspace_session,
};

const MULTIBYTE_TEXT: &str = "🦀";
const OVERSIZED_OPERATION: &str = "durable_oversized";
const WORKSPACE_SESSION_SUBJECT: &str = "durable.workspace_session";
const AUTHORIZED_REPOSITORIES_SUBJECT: &str = "durable.authorized_repositories";
const GRANT_KEY: &str = "repository";

fn session_with_title(title: String) -> WorkspaceSession {
    WorkspaceSession {
        tabs: vec![WorkspaceTab {
            id: "repo".into(),
            title,
            repository_path: Some("/repo".into()),
            review: None,
            surface: "history".into(),
        }],
        active_tab_id: Some("repo".into()),
    }
}

fn encoded(session: &WorkspaceSession) -> Vec<u8> {
    let mut payload = vec![DURABLE_RECORD_ENCODING_VERSION];
    payload.extend(serde_json::to_vec(session).unwrap());
    payload
}

fn session_key() -> RecordKey {
    RecordKey::new().text(WORKSPACE_SESSION_CURRENT_SLOT)
}

fn grant_key() -> RecordKey {
    RecordKey::new().text("gui").text(GRANT_KEY)
}

fn assert_oversized<T: std::fmt::Debug>(result: shared_errors::Result<T>, subject: &str) {
    assert!(matches!(
        result,
        Err(shared_errors::Error::Store { operation: OVERSIZED_OPERATION, table, .. })
            if table == subject
    ));
}

fn restore_oversized(payload: &[u8]) -> (tempfile::TempDir, store::SqlStore) {
    let root = tempfile::tempdir().unwrap();
    let store = open_app_sql_store(root.path()).unwrap();
    put_raw_durable_blob_for_test(
        &store,
        &WORKSPACE_SESSION,
        &session_key(),
        WORKSPACE_SESSION_CURRENT_SLOT,
        payload,
    )
    .unwrap();
    put_raw_durable_blob_for_test(
        &store,
        &AUTHORIZED_REPOSITORIES,
        &grant_key(),
        GRANT_KEY,
        payload,
    )
    .unwrap();
    (root, store)
}

#[test]
fn restored_oversized_records_are_refused_on_single_and_list_reads() {
    let payload = encoded(&session_with_title("x".repeat(DURABLE_RECORD_BUDGET_BYTES)));
    assert!(payload.len() > DURABLE_RECORD_BUDGET_BYTES);
    let (_root, store) = restore_oversized(&payload);

    assert_oversized(get_workspace_session(&store), WORKSPACE_SESSION_SUBJECT);
    assert_oversized(
        load_authorized_repositories(&store, DurableGrantee::Gui),
        AUTHORIZED_REPOSITORIES_SUBJECT,
    );
    let preserved = get_raw_durable_blob_for_test(&store, &WORKSPACE_SESSION, &session_key())
        .unwrap()
        .expect("oversized record preserved");
    assert_eq!(preserved.payload, payload);
}

#[test]
fn restored_multibyte_text_reads_are_limited_by_bytes() {
    let payload = MULTIBYTE_TEXT.repeat(DURABLE_RECORD_BUDGET_BYTES + 1).into_bytes();
    assert_eq!(payload.len(), (DURABLE_RECORD_BUDGET_BYTES + 1) * MULTIBYTE_TEXT.len());
    let (_root, store) = restore_oversized(&payload);

    assert_oversized(get_workspace_session(&store), WORKSPACE_SESSION_SUBJECT);
    assert_oversized(
        load_authorized_repositories(&store, DurableGrantee::Gui),
        AUTHORIZED_REPOSITORIES_SUBJECT,
    );
}

#[test]
fn durable_writes_accept_the_budget_and_reject_one_byte_beyond_it() {
    let root = tempfile::tempdir().unwrap();
    let store = open_app_sql_store(root.path()).unwrap();
    let base = encoded(&session_with_title(String::new())).len();
    let within = session_with_title("x".repeat(DURABLE_RECORD_BUDGET_BYTES - base));
    let beyond = session_with_title("x".repeat(DURABLE_RECORD_BUDGET_BYTES - base + 1));
    assert_eq!(encoded(&within).len(), DURABLE_RECORD_BUDGET_BYTES);
    assert_eq!(encoded(&beyond).len(), DURABLE_RECORD_BUDGET_BYTES + 1);

    put_workspace_session(&store, &within).unwrap();
    assert_oversized(put_workspace_session(&store, &beyond), WORKSPACE_SESSION_SUBJECT);
    assert_eq!(get_workspace_session(&store).unwrap(), Some(within));
}

#[test]
fn durable_writes_measure_multibyte_text_in_bytes() {
    let root = tempfile::tempdir().unwrap();
    let store = open_app_sql_store(root.path()).unwrap();
    let base = encoded(&session_with_title(String::new())).len();
    let characters = (DURABLE_RECORD_BUDGET_BYTES - base) / MULTIBYTE_TEXT.len() + 1;
    let beyond = session_with_title(MULTIBYTE_TEXT.repeat(characters));
    assert!(encoded(&beyond).len() > DURABLE_RECORD_BUDGET_BYTES);
    assert!(characters < DURABLE_RECORD_BUDGET_BYTES);

    assert_oversized(put_workspace_session(&store, &beyond), WORKSPACE_SESSION_SUBJECT);
    assert_eq!(get_workspace_session(&store).unwrap(), None);
}
