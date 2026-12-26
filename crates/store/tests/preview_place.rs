use crate::legacy_records::{RawRecord, legacy_engine, records_with_prefix};
use crate::sql_support::scratch;
use shared_types::preview::PreviewIdentity;
use store::engine::{DEFAULT_COMMIT_LIMITS, Engine, RecordKey, TEAM_SPACES, stored_engine_format};
use store::{
    DURABLE_ENGINE_FILE_NAME, PREVIEW_PLACE_LIMIT, StoredPreviewPlace, open_app_sql_store,
};

const FORMATS_BEFORE: [u32; 2] = [28, 29];
const STORED_VALUE: &[u8] = &[0, 0, 0, 0, 0, 0, 0, 1, 1, 7];

fn identity(repository: &str, pull_request: usize) -> PreviewIdentity {
    PreviewIdentity {
        repository_identity: repository.to_owned(),
        provider_repository_id: "provider".to_owned(),
        pull_request_id: pull_request.to_string(),
        revision: "revision".to_owned(),
    }
}

fn place(repository_path: &str, repository: &str, pull_request: usize) -> StoredPreviewPlace {
    let identity = identity(repository, pull_request);
    StoredPreviewPlace {
        repository_path: repository_path.to_owned(),
        repository_identity: identity.repository_identity,
        pull_request_id: identity.pull_request_id,
        route: format!("/{pull_request}"),
    }
}

#[test]
fn preview_places_survive_reopen_stay_bounded_and_leave_with_their_repository() {
    let directory = scratch();
    let store = open_app_sql_store(directory.path()).expect("store");
    let keep = |path, repository, pull_request| {
        store.keep_preview_place(&place(path, repository, pull_request)).expect("kept");
    };
    keep("/main", "shared", 0);
    for pull_request in 1..=PREVIEW_PLACE_LIMIT {
        keep("/kept", "other", pull_request);
    }
    keep("/worktree", "shared", PREVIEW_PLACE_LIMIT + 1);
    keep("/main", "shared", PREVIEW_PLACE_LIMIT + 2);
    keep("/named", "named", PREVIEW_PLACE_LIMIT + 3);
    drop(store);

    let store = open_app_sql_store(directory.path()).expect("reopened");
    let held = |repository, pull_request| {
        store.preview_place(&identity(repository, pull_request)).expect("read")
    };
    assert_eq!(held("shared", 0), None);
    assert_eq!(held("other", 4).as_deref(), Some("/4"));
    store.forget_preview_places("/worktree", None).expect("forgotten");
    assert_eq!(held("shared", PREVIEW_PLACE_LIMIT + 1), None);
    assert_eq!(held("shared", PREVIEW_PLACE_LIMIT + 2), None);
    assert!(held("named", PREVIEW_PLACE_LIMIT + 3).is_some());
    store.forget_preview_places("/elsewhere", Some("named")).expect("forgotten");
    assert_eq!(held("named", PREVIEW_PLACE_LIMIT + 3), None);
    assert_eq!(held("other", 4).as_deref(), Some("/4"));
}

#[test]
fn a_store_without_preview_places_opens_and_keeps_its_records() {
    for before in FORMATS_BEFORE {
        let directory = scratch();
        let path = directory.path().join(DURABLE_ENGINE_FILE_NAME);
        let key = [TEAM_SPACES.prefix().bytes, RecordKey::new().text("kept").as_bytes()].concat();
        let record: RawRecord = (key.clone(), STORED_VALUE.to_vec());
        legacy_engine(&path, before, std::slice::from_ref(&record));

        Engine::open(&path, DEFAULT_COMMIT_LIMITS).expect("migrate").close().expect("close");

        let format = stored_engine_format(&path).expect("format").expect("stored format");
        assert!(format > before);
        assert_eq!(records_with_prefix(&path, &key), [record]);
    }
}
