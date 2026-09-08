use std::path::Path;

use super::read_worktree_view_state;
use crate::error::IpcErrorCode;
use shared_types::{
    RepositoryPaneLayout, RepositorySurfaceTab, WorktreeInspectionComparison, WorktreeViewState,
};

fn view(path: &Path) -> WorktreeViewState {
    WorktreeViewState {
        graph_seed_filter: None,
        worktree_path: path.to_str().unwrap().into(),
        surface: RepositorySurfaceTab::Changes,
        search: "retained search".into(),
        explorer_query: "src/".into(),
        graph_reveal: None,
        selected_sha: None,
        working_comparison: WorktreeInspectionComparison::WorkdirToIndex,
        working_path: Some("ordinary.txt".into()),
        working_row_key: Some("workdir:ordinary.txt".into()),
        inspection: None,
        pinned_ref: None,
        graph_scroll_top: 840,
        diff_scroll_top: 128,
        diff_scroll_left: 24,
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

#[cfg(unix)]
#[test]
fn validated_alias_round_trip_returns_the_requested_spelling_without_rewriting_storage() {
    let directory = tempfile::tempdir().unwrap();
    let canonical = directory.path().join("checkout");
    std::fs::create_dir(&canonical).unwrap();
    let canonical = canonical.canonicalize().unwrap();
    let alias = directory.path().join("checkout-alias");
    std::os::unix::fs::symlink(&canonical, &alias).unwrap();
    assert_ne!(alias, canonical);
    let database_path = directory.path().join("views.redb");
    let database = store::open_or_create(&database_path).unwrap();
    let written = view(&alias);
    store::put_worktree_view_state(&database, &written).unwrap();
    drop(database);
    let database = store::open_or_create(&database_path).unwrap();

    let restored = read_worktree_view_state(alias.to_str().unwrap(), &database).unwrap();
    assert!(restored.recovery.is_none());
    assert_eq!(
        serde_json::to_value(restored.state.unwrap()).unwrap(),
        serde_json::to_value(&written).unwrap()
    );
    let canonical_read = read_worktree_view_state(canonical.to_str().unwrap(), &database).unwrap();
    assert_eq!(canonical_read.state.unwrap().worktree_path, canonical.to_str().unwrap());
    let stored = store::get_worktree_view_state(&database, &alias).unwrap();
    assert_eq!(stored.state.unwrap().worktree_path, canonical.to_str().unwrap());
    let population = store::load_worktree_view_states(&database).unwrap();
    assert_eq!(population.states.len(), 1);
    assert!(population.recoveries.is_empty());
}

#[test]
fn a_foreign_record_cannot_be_rebound_to_the_requested_worktree() {
    let directory = tempfile::tempdir().unwrap();
    let source = directory.path().join("source");
    let destination = directory.path().join("destination");
    std::fs::create_dir(&source).unwrap();
    std::fs::create_dir(&destination).unwrap();
    let database = store::open_or_create(&directory.path().join("views.redb")).unwrap();
    store::put_worktree_view_state(&database, &view(&source)).unwrap();
    let missing = read_worktree_view_state(destination.to_str().unwrap(), &database).unwrap();
    assert!(missing.state.is_none());
    assert!(missing.recovery.is_none());
    let source_key = store::worktree_view_state_key(&source).unwrap();
    let destination_key = store::worktree_view_state_key(&destination).unwrap();
    let transaction = database.begin_write().unwrap();
    {
        let mut table = transaction.open_table(store::WORKTREE_VIEW_STATE_TABLE).unwrap();
        let bytes = table.remove(source_key.as_str()).unwrap().unwrap().value().to_vec();
        table.insert(source_key.as_str(), bytes.as_slice()).unwrap();
        table.insert(destination_key.as_str(), bytes.as_slice()).unwrap();
    }
    transaction.commit().unwrap();

    let refused = read_worktree_view_state(destination.to_str().unwrap(), &database).unwrap();
    assert!(refused.state.is_none());
    assert!(matches!(refused.recovery.unwrap().code, IpcErrorCode::ViewStateRecovery));
    let retained = read_worktree_view_state(source.to_str().unwrap(), &database).unwrap();
    assert_eq!(retained.state.unwrap().search, "retained search");
    let population = store::load_worktree_view_states(&database).unwrap();
    assert_eq!(population.states.len(), 1);
    assert!(population.recoveries.is_empty());
}

#[test]
fn corrupt_view_state_remains_an_explicit_recovery_without_an_alias_state() {
    let directory = tempfile::tempdir().unwrap();
    let database = store::open_or_create(&directory.path().join("views.redb")).unwrap();
    let worktree = directory.path().join("checkout");
    std::fs::create_dir(&worktree).unwrap();
    let key = store::worktree_view_state_key(&worktree).unwrap();
    let transaction = database.begin_write().unwrap();
    {
        let mut table = transaction.open_table(store::WORKTREE_VIEW_STATE_TABLE).unwrap();
        table.insert(key.as_str(), &[255_u8][..]).unwrap();
    }
    transaction.commit().unwrap();
    let read = read_worktree_view_state(worktree.to_str().unwrap(), &database).unwrap();
    assert!(read.state.is_none());
    assert!(matches!(read.recovery.unwrap().code, IpcErrorCode::ViewStateRecovery));
}
