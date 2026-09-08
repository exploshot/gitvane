use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use redb::{Database, ReadableTable, ReadableTableMetadata};
use shared_errors::Error;
use shared_types::{
    CommitNode, GraphRevealTarget, RepositoryPaneLayout, RepositorySurfaceTab, Signature,
    WorktreeInspectionComparison, WorktreeInspectionState, WorktreeViewState,
};

const VIEW_STATE_ENCODING_VERSION_BYTE: u8 = 1;
const REWRITTEN_PERSISTED_NANOS: u64 = 1;
const PINNED_REF_FIELD: &str = "pinnedRef";
const FIELD_FROM_A_NEWER_BUILD: &str = "revisionRailCollapsed";
const FIXTURE_PINNED_REF: &str = "refs/heads/main";

struct FixtureDirectory(PathBuf);

impl FixtureDirectory {
    fn new() -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let timestamp =
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let path = std::env::temp_dir().join(format!(
            "ngg-36-{}-{timestamp}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn worktree(&self, name: &str) -> PathBuf {
        let path = self.0.join(name);
        std::fs::create_dir_all(&path).unwrap();
        path
    }
}

impl Drop for FixtureDirectory {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

fn view_state(worktree_path: &Path) -> WorktreeViewState {
    WorktreeViewState {
        graph_seed_filter: None,
        working_comparison: WorktreeInspectionComparison::WorkdirToIndex,
        graph_scroll_top: 840,
        diff_scroll_top: 128,
        diff_scroll_left: 0,
        worktree_path: worktree_path.to_string_lossy().into_owned(),
        surface: RepositorySurfaceTab::Changes,
        search: "fix".into(),
        explorer_query: "src/".into(),
        graph_reveal: Some(GraphRevealTarget::Commit { sha: "abc123".into() }),
        selected_sha: Some("abc123".into()),
        working_path: Some("src/lib.rs".into()),
        working_row_key: Some("workdir:src/lib.rs".into()),
        inspection: Some(WorktreeInspectionState {
            path: "src/lib.rs".into(),
            comparison: WorktreeInspectionComparison::IndexToHead,
            selected_path: Some("src/lib.rs".into()),
        }),
        pinned_ref: Some(FIXTURE_PINNED_REF.into()),
        layout: RepositoryPaneLayout {
            explorer_width: 280,
            inspector_width: 360,
            diff_height: 420,
            explorer_collapsed: false,
            inspector_collapsed: true,
            diff_closed: false,
        },
    }
}

fn graph() -> Vec<CommitNode> {
    let signature = Signature {
        name: "fixture".into(),
        email: "fixture@example.test".into(),
        timestamp: 1,
        offset_minutes: 0,
    };
    vec![CommitNode {
        sha: "abc123".into(),
        parents: vec![],
        author: signature.clone(),
        committer: signature,
        summary: "fixture".into(),
        body: None,
    }]
}

fn saved_row(worktree: &Path) -> (String, serde_json::Value) {
    let key = store::worktree_view_state_key(worktree).unwrap();
    let mut canonical = view_state(worktree);
    canonical.worktree_path =
        std::fs::canonicalize(worktree).unwrap().to_str().unwrap().to_string();
    let row = serde_json::to_value((key.clone(), canonical)).unwrap();
    (key, row)
}

fn framed(body: &serde_json::Value) -> Vec<u8> {
    let mut encoded = vec![VIEW_STATE_ENCODING_VERSION_BYTE];
    encoded.extend_from_slice(&REWRITTEN_PERSISTED_NANOS.to_be_bytes());
    encoded.extend_from_slice(&serde_json::to_vec(body).unwrap());
    encoded
}

fn insert_raw(database: &Database, key: &str, value: &[u8]) {
    let write_txn = database.begin_write().unwrap();
    {
        let mut table = write_txn.open_table(store::WORKTREE_VIEW_STATE_TABLE).unwrap();
        table.insert(key, value).unwrap();
    }
    write_txn.commit().unwrap();
}

fn row_population(database: &Database) -> u64 {
    let read_txn = database.begin_read().unwrap();
    let table = read_txn.open_table(store::WORKTREE_VIEW_STATE_TABLE).unwrap();
    table.len().unwrap()
}

#[test]
fn round_trip_restores_every_persisted_field() {
    let directory = FixtureDirectory::new();
    let database = store::open_or_create(&directory.path().join("state.redb")).unwrap();
    let worktree = directory.worktree("repository");
    let written = view_state(&worktree);

    store::put_worktree_view_state(&database, &written).unwrap();
    let read = store::get_worktree_view_state(&database, &worktree).unwrap();

    assert!(read.recovery.is_none());
    let restored = read.state.unwrap();
    assert_eq!(restored.worktree_path, std::fs::canonicalize(&worktree).unwrap().to_str().unwrap());
    assert_eq!(restored.surface, written.surface);
    assert_eq!(restored.search, written.search);
    assert_eq!(restored.explorer_query, written.explorer_query);
    assert_eq!(restored.graph_reveal, written.graph_reveal);
    assert_eq!(restored.selected_sha, written.selected_sha);
    assert_eq!(restored.working_path, written.working_path);
    assert_eq!(restored.working_row_key, written.working_row_key);
    let inspection = restored.inspection.unwrap();
    let expected_inspection = written.inspection.unwrap();
    assert_eq!(inspection.path, expected_inspection.path);
    assert_eq!(inspection.comparison, expected_inspection.comparison);
    assert_eq!(inspection.selected_path, expected_inspection.selected_path);
    assert_eq!(restored.layout.explorer_width, written.layout.explorer_width);
    assert_eq!(restored.layout.inspector_width, written.layout.inspector_width);
    assert_eq!(restored.layout.diff_height, written.layout.diff_height);
    assert_eq!(restored.layout.explorer_collapsed, written.layout.explorer_collapsed);
    assert_eq!(restored.layout.inspector_collapsed, written.layout.inspector_collapsed);
    assert_eq!(restored.layout.diff_closed, written.layout.diff_closed);
    assert_eq!(restored.pinned_ref, written.pinned_ref);
    assert_eq!(row_population(&database), 1);
}

#[test]
fn sibling_worktrees_of_one_repository_never_share_a_row() {
    let directory = FixtureDirectory::new();
    let database = store::open_or_create(&directory.path().join("state.redb")).unwrap();
    let primary = directory.worktree("repository");
    let linked = directory.worktree("repository-review");

    let mut primary_state = view_state(&primary);
    primary_state.search = "primary".into();
    let mut linked_state = view_state(&linked);
    linked_state.search = "linked".into();
    store::put_worktree_view_state(&database, &primary_state).unwrap();
    store::put_worktree_view_state(&database, &linked_state).unwrap();

    let keys = [
        store::worktree_view_state_key(&primary).unwrap(),
        store::worktree_view_state_key(&linked).unwrap(),
    ];
    assert_ne!(keys[0], keys[1]);
    assert_eq!(row_population(&database), keys.len() as u64);

    let restored_primary = store::get_worktree_view_state(&database, &primary).unwrap();
    let restored_linked = store::get_worktree_view_state(&database, &linked).unwrap();
    assert_eq!(restored_primary.state.unwrap().search, "primary");
    assert_eq!(restored_linked.state.unwrap().search, "linked");
}

#[test]
fn equivalent_spellings_of_one_worktree_resolve_to_one_row() {
    let directory = FixtureDirectory::new();
    let database = store::open_or_create(&directory.path().join("state.redb")).unwrap();
    let worktree = directory.worktree("repository");
    let mut spellings = vec![
        worktree.clone(),
        worktree.join("."),
        worktree.join("..").join("repository"),
        PathBuf::from(format!("{}/", worktree.display())),
    ];
    #[cfg(unix)]
    {
        let link = directory.path().join("repository-link");
        std::os::unix::fs::symlink(&worktree, &link).unwrap();
        spellings.push(link);
    }
    assert!(spellings.len() > 1);

    for spelling in &spellings {
        let mut state = view_state(spelling);
        state.search = spelling.to_string_lossy().into_owned();
        store::put_worktree_view_state(&database, &state).unwrap();
    }

    let keys: std::collections::BTreeSet<String> =
        spellings.iter().map(|path| store::worktree_view_state_key(path).unwrap()).collect();
    assert_eq!(keys.len(), 1);
    assert_eq!(row_population(&database), keys.len() as u64);
}

#[test]
fn schema_two_store_migrates_and_rebuilds_only_disposable_graph_cache() {
    let directory = FixtureDirectory::new();
    let path = directory.path().join("state.redb");
    let prior_version = 2;
    let cache_key = store::commit_graph_cache_key("repository", &[("HEAD", "abc123")]);
    let cached = graph();

    let database = Database::create(&path).unwrap();
    let write_txn = database.begin_write().unwrap();
    {
        let mut meta = write_txn.open_table(store::META_TABLE).unwrap();
        meta.insert(store::SCHEMA_VERSION_KEY, prior_version).unwrap();
        let mut encoded = vec![1u8];
        encoded.extend(bincode::serialize(&cached).unwrap());
        write_txn
            .open_table(store::COMMIT_GRAPH_CACHE_TABLE)
            .unwrap()
            .insert(cache_key.as_slice(), encoded.as_slice())
            .unwrap();
    }
    write_txn.commit().unwrap();
    assert_eq!(
        store::get_commit_graph(&database, &cache_key).unwrap().unwrap().len(),
        cached.len()
    );
    drop(database);

    let migrated = store::open_or_create(&path).unwrap();
    let read_txn = migrated.begin_read().unwrap();
    let meta = read_txn.open_table(store::META_TABLE).unwrap();
    let recorded = meta.get(store::SCHEMA_VERSION_KEY).unwrap().unwrap().value();
    assert_ne!(recorded, prior_version);
    assert_eq!(recorded, store::SCHEMA_VERSION);
    drop(meta);
    drop(read_txn);

    assert!(store::get_commit_graph(&migrated, &cache_key).unwrap().is_none());
    store::put_commit_graph(&migrated, &cache_key, &cached).unwrap();
    assert_eq!(
        store::get_commit_graph(&migrated, &cache_key).unwrap().unwrap().len(),
        cached.len()
    );
    assert_eq!(row_population(&migrated), 0);

    let worktree = directory.worktree("repository");
    store::put_worktree_view_state(&migrated, &view_state(&worktree)).unwrap();
    assert!(store::get_worktree_view_state(&migrated, &worktree).unwrap().state.is_some());
}

#[test]
fn undecodable_rows_are_dropped_and_surfaced_without_failing_the_open() {
    let directory = FixtureDirectory::new();
    let path = directory.path().join("state.redb");
    let database = store::open_or_create(&path).unwrap();
    let readable: Vec<PathBuf> =
        ["readable-one", "readable-two"].iter().map(|name| directory.worktree(name)).collect();
    let damaged: Vec<PathBuf> =
        ["damaged-one", "damaged-two"].iter().map(|name| directory.worktree(name)).collect();
    for worktree in readable.iter().chain(damaged.iter()) {
        store::put_worktree_view_state(&database, &view_state(worktree)).unwrap();
    }
    let population = row_population(&database);
    assert_eq!(population, (readable.len() + damaged.len()) as u64);

    let write_txn = database.begin_write().unwrap();
    {
        let mut table = write_txn.open_table(store::WORKTREE_VIEW_STATE_TABLE).unwrap();
        for worktree in &damaged {
            let key = store::worktree_view_state_key(worktree).unwrap();
            table.insert(key.as_str(), b"\x01truncated".as_slice()).unwrap();
        }
    }
    write_txn.commit().unwrap();
    assert_eq!(row_population(&database), population);
    drop(database);

    let reopened = store::open_or_create(&path).unwrap();
    let load = store::load_worktree_view_states(&reopened).unwrap();
    assert_eq!(load.states.len() + load.recoveries.len(), population as usize);
    assert_eq!(load.recoveries.len(), damaged.len());
    assert_eq!(load.states.len(), readable.len());
    let recovered_paths: std::collections::BTreeSet<PathBuf> = load
        .recoveries
        .iter()
        .map(|error| match error {
            Error::ViewStateRecovery { worktree_path, .. } => worktree_path.clone(),
            other => panic!("expected Error::ViewStateRecovery, got {other:?}"),
        })
        .collect();
    let expected_paths: std::collections::BTreeSet<PathBuf> = damaged
        .iter()
        .map(|worktree| PathBuf::from(store::worktree_view_state_key(worktree).unwrap()))
        .collect();
    assert_eq!(recovered_paths, expected_paths);

    assert_eq!(row_population(&reopened), readable.len() as u64);
    let second = store::load_worktree_view_states(&reopened).unwrap();
    assert!(second.recoveries.is_empty());
    assert_eq!(second.states.len(), readable.len());
}

#[test]
fn single_undecodable_row_recovers_through_get() {
    let directory = FixtureDirectory::new();
    let database = store::open_or_create(&directory.path().join("state.redb")).unwrap();
    let worktree = directory.worktree("repository");
    store::put_worktree_view_state(&database, &view_state(&worktree)).unwrap();
    let key = store::worktree_view_state_key(&worktree).unwrap();

    let write_txn = database.begin_write().unwrap();
    {
        let mut table = write_txn.open_table(store::WORKTREE_VIEW_STATE_TABLE).unwrap();
        table.insert(key.as_str(), b"\xff".as_slice()).unwrap();
    }
    write_txn.commit().unwrap();
    assert_eq!(row_population(&database), 1);

    let read = store::get_worktree_view_state(&database, &worktree).unwrap();
    assert!(read.state.is_none());
    match read.recovery.unwrap() {
        Error::ViewStateRecovery { worktree_path, .. } => {
            assert_eq!(worktree_path, std::fs::canonicalize(&worktree).unwrap());
        }
        other => panic!("expected Error::ViewStateRecovery, got {other:?}"),
    }
    assert_eq!(row_population(&database), 0);
}

#[test]
fn row_limit_evicts_the_least_recently_persisted_worktree() {
    let directory = FixtureDirectory::new();
    let database = store::open_or_create(&directory.path().join("state.redb")).unwrap();
    let created: Vec<PathBuf> = (0..store::WORKTREE_VIEW_STATE_ROW_LIMIT + 1)
        .map(|index| directory.worktree(&format!("worktree-{index:04}")))
        .collect();
    assert!(created.len() > store::WORKTREE_VIEW_STATE_ROW_LIMIT);
    let (filling, overflow) = created.split_at(store::WORKTREE_VIEW_STATE_ROW_LIMIT);

    for worktree in filling {
        store::put_worktree_view_state(&database, &view_state(worktree)).unwrap();
    }
    assert_eq!(row_population(&database), filling.len() as u64);

    store::put_worktree_view_state(&database, &view_state(&created[0])).unwrap();
    assert_eq!(row_population(&database), filling.len() as u64);

    for worktree in overflow {
        store::put_worktree_view_state(&database, &view_state(worktree)).unwrap();
    }
    assert_eq!(row_population(&database), store::WORKTREE_VIEW_STATE_ROW_LIMIT as u64);

    let mut survivors = Vec::new();
    let mut evicted = Vec::new();
    for worktree in &created {
        let read = store::get_worktree_view_state(&database, worktree).unwrap();
        assert!(read.recovery.is_none());
        if read.state.is_some() {
            survivors.push(worktree.clone());
        } else {
            evicted.push(worktree.clone());
        }
    }
    assert_eq!(survivors.len() + evicted.len(), created.len());
    assert_eq!(survivors.len(), store::WORKTREE_VIEW_STATE_ROW_LIMIT);
    assert_eq!(evicted, vec![created[1].clone()]);
    assert!(survivors.contains(&created[0]));
    assert!(survivors.contains(&created[created.len() - 1]));
}

#[test]
fn graph_reveal_variants_and_absence_round_trip() {
    let directory = FixtureDirectory::new();
    let database = store::open_or_create(&directory.path().join("state.redb")).unwrap();
    let worktree = directory.worktree("repository");
    let targets = [
        None,
        Some(GraphRevealTarget::Worktree { path: worktree.to_str().unwrap().into() }),
        Some(GraphRevealTarget::Commit { sha: "abc123".into() }),
    ];
    for target in targets {
        let mut state = view_state(&worktree);
        state.graph_reveal = target.clone();
        store::put_worktree_view_state(&database, &state).unwrap();
        let restored = store::get_worktree_view_state(&database, &worktree).unwrap();
        assert!(restored.recovery.is_none());
        assert_eq!(restored.state.unwrap().graph_reveal, target);
    }
}

#[test]
fn a_value_copied_to_another_worktrees_key_is_recovered() {
    let directory = FixtureDirectory::new();
    let database = store::open_or_create(&directory.path().join("state.redb")).unwrap();
    let source = directory.worktree("source");
    let destination = directory.worktree("destination");
    store::put_worktree_view_state(&database, &view_state(&source)).unwrap();
    let source_key = store::worktree_view_state_key(&source).unwrap();
    let destination_key = store::worktree_view_state_key(&destination).unwrap();
    let txn = database.begin_write().unwrap();
    {
        let mut table = txn.open_table(store::WORKTREE_VIEW_STATE_TABLE).unwrap();
        let source_bytes = table.get(source_key.as_str()).unwrap().unwrap().value().to_vec();
        table.insert(destination_key.as_str(), source_bytes.as_slice()).unwrap();
    }
    txn.commit().unwrap();
    assert_eq!(row_population(&database), 2);
    let read = store::get_worktree_view_state(&database, &destination).unwrap();
    assert!(read.state.is_none());
    assert!(matches!(read.recovery, Some(Error::ViewStateRecovery { .. })));
    assert_eq!(row_population(&database), 1);
    assert!(store::get_worktree_view_state(&database, &source).unwrap().state.is_some());
}

#[test]
fn oversized_value_is_rejected_without_replacing_saved_state() {
    let directory = FixtureDirectory::new();
    let database = store::open_or_create(&directory.path().join("state.redb")).unwrap();
    let worktree = directory.worktree("repository");
    let mut state = view_state(&worktree);
    store::put_worktree_view_state(&database, &state).unwrap();
    state.search = "x".repeat(store::WORKTREE_VIEW_STATE_VALUE_BUDGET_BYTES);
    assert!(store::put_worktree_view_state(&database, &state).is_err());
    assert_eq!(row_population(&database), 1);
    let restored = store::get_worktree_view_state(&database, &worktree).unwrap();
    assert_eq!(restored.state.unwrap().search, "fix");
}

#[test]
fn case_aliases_share_identity_when_the_filesystem_is_case_insensitive() {
    let directory = FixtureDirectory::new();
    let lowercase = directory.worktree("repository");
    let uppercase = directory.path().join("REPOSITORY");
    if uppercase.exists() {
        assert_eq!(
            store::worktree_view_state_key(&lowercase).unwrap(),
            store::worktree_view_state_key(&uppercase).unwrap()
        );
    } else {
        std::fs::create_dir(&uppercase).unwrap();
        assert_ne!(
            store::worktree_view_state_key(&lowercase).unwrap(),
            store::worktree_view_state_key(&uppercase).unwrap()
        );
    }
}

#[test]
fn missing_worktrees_are_retained_during_load() {
    let directory = FixtureDirectory::new();
    let database = store::open_or_create(&directory.path().join("state.redb")).unwrap();
    let worktree = directory.worktree("repository");
    store::put_worktree_view_state(&database, &view_state(&worktree)).unwrap();
    assert_eq!(row_population(&database), 1);
    std::fs::remove_dir(&worktree).unwrap();
    let loaded = store::load_worktree_view_states(&database).unwrap();
    assert_eq!(loaded.states.len() + loaded.recoveries.len(), 1);
    assert!(loaded.states.is_empty());
    assert_eq!(loaded.recoveries.len(), 1);
    assert_eq!(row_population(&database), 1);
}

#[test]
fn unavailable_worktree_restores_its_saved_view_after_reconnection() {
    let directory = FixtureDirectory::new();
    let database_path = directory.path().join("state.redb");
    let database = store::open_or_create(&database_path).unwrap();
    let worktree = directory.worktree("repository");
    let detached = directory.path().join("detached-repository");
    let original_key = store::worktree_view_state_key(&worktree).unwrap();
    let canonical_worktree = std::fs::canonicalize(&worktree).unwrap();
    let state = view_state(&worktree);
    store::put_worktree_view_state(&database, &state).unwrap();
    std::fs::rename(&worktree, &detached).unwrap();
    drop(database);

    let reopened = store::open_or_create(&database_path).unwrap();
    for _ in 0..2 {
        let unavailable = store::load_worktree_view_states(&reopened).unwrap();
        assert!(unavailable.states.is_empty());
        assert_eq!(unavailable.recoveries.len(), 1);
        match &unavailable.recoveries[0] {
            Error::ViewStateRecovery { worktree_path, detail } => {
                assert_eq!(worktree_path, &canonical_worktree);
                assert!(detail.contains("retained"));
            }
            other => panic!("expected recovery notice, got {other:?}"),
        }
        assert_eq!(row_population(&reopened), 1);
    }

    std::fs::rename(&detached, &worktree).unwrap();
    assert_eq!(store::worktree_view_state_key(&worktree).unwrap(), original_key);
    let restored = store::load_worktree_view_states(&reopened).unwrap();
    assert!(restored.recoveries.is_empty());
    assert_eq!(restored.states.len(), 1);
    assert_eq!(restored.states[0].search, state.search);
    let read = store::get_worktree_view_state(&reopened, &worktree).unwrap();
    assert!(read.recovery.is_none());
    assert_eq!(read.state.unwrap().graph_reveal, state.graph_reveal);
}

#[cfg(unix)]
#[test]
fn positively_replaced_worktree_identity_is_pruned_during_load() {
    let directory = FixtureDirectory::new();
    let database = store::open_or_create(&directory.path().join("state.redb")).unwrap();
    let worktree = directory.worktree("repository");
    let detached = directory.path().join("detached-repository");
    store::put_worktree_view_state(&database, &view_state(&worktree)).unwrap();
    std::fs::rename(&worktree, &detached).unwrap();
    std::fs::create_dir(&worktree).unwrap();
    assert_ne!(
        store::worktree_view_state_key(&worktree).unwrap(),
        store::worktree_view_state_key(&detached).unwrap()
    );
    let loaded = store::load_worktree_view_states(&database).unwrap();
    assert!(loaded.states.is_empty());
    assert_eq!(loaded.recoveries.len(), 1);
    assert_eq!(row_population(&database), 0);
}

#[test]
fn a_view_saved_before_pinned_ref_existed_decodes_with_no_pin() {
    let directory = FixtureDirectory::new();
    let database = store::open_or_create(&directory.path().join("state.redb")).unwrap();
    let worktree = directory.worktree("repository");
    let (key, mut row) = saved_row(&worktree);

    let fields = row.get_mut(1).unwrap().as_object_mut().unwrap();
    let field_count_with_pin = fields.len();
    assert!(field_count_with_pin > 1);
    assert!(fields.remove(PINNED_REF_FIELD).is_some());
    assert_eq!(fields.len(), field_count_with_pin - 1);
    assert!(!fields.contains_key(PINNED_REF_FIELD));

    insert_raw(&database, &key, framed(&row).as_slice());
    assert_eq!(row_population(&database), 1);

    let read = store::get_worktree_view_state(&database, &worktree).unwrap();
    assert!(read.recovery.is_none());
    let restored = read.state.unwrap();
    assert_eq!(restored.pinned_ref, None);
    assert_eq!(restored.search, view_state(&worktree).search);
    assert_eq!(restored.graph_scroll_top, view_state(&worktree).graph_scroll_top);
    assert_eq!(restored.layout.diff_height, view_state(&worktree).layout.diff_height);

    let loaded = store::load_worktree_view_states(&database).unwrap();
    assert!(loaded.recoveries.is_empty());
    assert_eq!(loaded.states.len(), 1);
    assert_eq!(loaded.states[0].pinned_ref, None);
    assert_eq!(row_population(&database), 1);
}

#[test]
fn a_view_saved_by_a_newer_build_still_decodes() {
    let directory = FixtureDirectory::new();
    let database = store::open_or_create(&directory.path().join("state.redb")).unwrap();
    let worktree = directory.worktree("repository");
    let (key, mut row) = saved_row(&worktree);

    let fields = row.get_mut(1).unwrap().as_object_mut().unwrap();
    let field_count_before = fields.len();
    assert!(field_count_before > 1);
    assert!(fields
        .insert(FIELD_FROM_A_NEWER_BUILD.to_string(), serde_json::Value::Bool(true))
        .is_none());
    assert_eq!(fields.len(), field_count_before + 1);

    insert_raw(&database, &key, framed(&row).as_slice());
    assert_eq!(row_population(&database), 1);

    let read = store::get_worktree_view_state(&database, &worktree).unwrap();
    assert!(read.recovery.is_none());
    assert_eq!(read.state.unwrap().pinned_ref, view_state(&worktree).pinned_ref);
    assert_eq!(row_population(&database), 1);
}

#[test]
fn every_pinned_ref_state_round_trips_through_put_and_get() {
    let directory = FixtureDirectory::new();
    let database = store::open_or_create(&directory.path().join("state.redb")).unwrap();
    let worktree = directory.worktree("repository");
    let pins = [
        None,
        Some("refs/heads/main".to_string()),
        Some("refs/remotes/origin/release".to_string()),
        Some("refs/tags/v1.0.0".to_string()),
    ];
    assert!(pins.len() > 1);

    let mut restored = Vec::new();
    for pin in &pins {
        let mut state = view_state(&worktree);
        state.pinned_ref = pin.clone();
        store::put_worktree_view_state(&database, &state).unwrap();
        let read = store::get_worktree_view_state(&database, &worktree).unwrap();
        assert!(read.recovery.is_none());
        restored.push(read.state.unwrap().pinned_ref);
    }

    assert_eq!(restored.len(), pins.len());
    assert_eq!(restored, pins.to_vec());
    assert_eq!(row_population(&database), 1);
}

#[test]
fn graph_seed_filters_survive_reopen_and_old_rows_default_to_unfiltered() {
    let directory = FixtureDirectory::new();
    let path = directory.path().join("state.redb");
    let worktree = directory.worktree("filtered");
    let old_worktree = directory.worktree("old");
    let database = store::open_or_create(&path).unwrap();
    let mut state = view_state(&worktree);
    state.graph_seed_filter = Some(shared_types::GraphSeedFilter {
        hidden_refs: vec!["refs/heads/topic".into()],
        solo_ref: Some("refs/heads/main".into()),
    });
    store::put_worktree_view_state(&database, &state).unwrap();
    let (key, mut row) = saved_row(&old_worktree);
    let fields = row.get_mut(1).unwrap().as_object_mut().unwrap();
    let population = fields.len();
    assert!(population > 1);
    assert!(fields.remove("graphSeedFilter").is_some());
    assert_eq!(fields.len(), population - 1);
    insert_raw(&database, &key, framed(&row).as_slice());
    assert_eq!(row_population(&database), 2);
    drop(database);
    let reopened = store::open_or_create(&path).unwrap();
    let filtered = store::get_worktree_view_state(&reopened, &worktree).unwrap();
    assert_eq!(filtered.state.unwrap().graph_seed_filter, state.graph_seed_filter);
    let old = store::get_worktree_view_state(&reopened, &old_worktree).unwrap();
    assert_eq!(old.state.unwrap().graph_seed_filter, None);
    let loaded = store::load_worktree_view_states(&reopened).unwrap();
    assert_eq!(loaded.states.len(), 2);
    assert!(loaded.recoveries.is_empty());
}
