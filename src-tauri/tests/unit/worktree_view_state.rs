use std::path::Path;

use super::read_worktree_view_state;
use shared_types::{
    RepositoryPaneLayout, RepositorySurfaceTab, WorktreeInspectionComparison, WorktreeViewState,
};

fn view(path: &Path) -> WorktreeViewState {
    WorktreeViewState {
        graph_seed_filter: None,
        worktree_path: path.to_string_lossy().into_owned(),
        surface: RepositorySurfaceTab::Changes,
        search: "retained search".into(),
        explorer_query: "src/".into(),
        graph_reveal: None,
        selected_sha: None,
        working_comparison: WorktreeInspectionComparison::WorkdirToIndex,
        working_path: None,
        working_row_key: None,
        inspection: None,
        pinned_ref: None,
        explorer_sections: [("section:tags".into(), false)].into(),
        graph_scroll_anchor: None,
        diff_scroll_top: 128,
        diff_scroll_left: 24,
        layout: RepositoryPaneLayout {
            explorer_width: 280,
            inspector_width: 360,
            diff_height: 420,
            explorer_collapsed: false,
            inspector_collapsed: false,
            diff_closed: false,
        },
    }
}

#[cfg(unix)]
#[test]
fn validated_alias_round_trip_returns_requested_spelling() {
    let directory = tempfile::tempdir().unwrap();
    let canonical = directory.path().join("checkout");
    std::fs::create_dir(&canonical).unwrap();
    let alias = directory.path().join("checkout-alias");
    std::os::unix::fs::symlink(&canonical, &alias).unwrap();
    let sql_store = store::open_app_sql_store(directory.path()).unwrap();

    store::put_worktree_view_state(&sql_store, &view(&alias)).unwrap();
    let restored = read_worktree_view_state(alias.to_str().unwrap(), &sql_store).unwrap();

    let state = restored.state.unwrap();
    assert_eq!(state.worktree_path, alias.to_string_lossy());
    assert_eq!(state.explorer_sections.get("section:tags"), Some(&false));
}
