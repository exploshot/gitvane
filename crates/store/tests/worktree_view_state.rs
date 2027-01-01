use crate::raw_records::write_blob;

use std::path::{Path, PathBuf};

use shared_types::{
    GraphRevealTarget, HistoryScrollAnchor, RepositoryPaneLayout, RepositorySurfaceTab,
    WorktreeInspectionComparison, WorktreeInspectionState, WorktreeViewPatch, WorktreeViewState,
};

const VIEW_STATE_ENCODING_VERSION: u8 = 1;
const PINNED_REF_FIELD: &str = "pinnedRef";
const HISTORY_SEARCH_LIMIT_BYTES: usize = 40 * 1024;
const EXPLORER_FILTER_TEST_BYTES: usize = 16 * 1024;
const OVERSIZED_FIELD_BYTES: usize = store::WORKTREE_VIEW_STATE_VALUE_BUDGET_BYTES + 1;
const EXPLORER_SECTION_RECOVERY_KEY_COUNT: usize = 30;
const EXPLORER_SECTION_RECOVERY_KEY_BYTES: usize = 900;
const EXPLORER_SECTION_RECOVERY_PADDING_BYTES: usize = 11 * 1024;
const SHEDDABLE_FIELDS: [&str; 10] = [
    "search",
    "explorer_query",
    "explorer_sections",
    "graph_seed_filter.hidden_refs",
    "graph_seed_filter.solo_ref",
    "graph_reveal.commit.sha",
    "graph_reveal.worktree.path",
    "inspection.path",
    "pinned_ref",
    "open_summary.branch",
];

fn oversize_field(state: &mut WorktreeViewState, field: &str, oversized: &str) {
    match field {
        "search" => state.search = oversized.into(),
        "explorer_query" => state.explorer_query = oversized.into(),
        "explorer_sections" => {
            state.explorer_sections = (0..EXPLORER_SECTION_RECOVERY_KEY_COUNT)
                .map(|index| {
                    (
                        format!(
                            "section:{index}:{}",
                            "x".repeat(EXPLORER_SECTION_RECOVERY_KEY_BYTES)
                        ),
                        false,
                    )
                })
                .collect();
            let padding = "x".repeat(EXPLORER_SECTION_RECOVERY_PADDING_BYTES);
            state.search = padding.clone();
            state.explorer_query = padding.clone();
            state.inspection.as_mut().unwrap().path = padding.clone();
            state.pinned_ref = Some(padding);
        }
        "graph_seed_filter.hidden_refs" => {
            state.graph_seed_filter = Some(shared_types::GraphSeedFilter {
                hidden_refs: vec![oversized.into()],
                solo_ref: None,
            });
        }
        "graph_seed_filter.solo_ref" => {
            state.graph_seed_filter = Some(shared_types::GraphSeedFilter {
                hidden_refs: Vec::new(),
                solo_ref: Some(oversized.into()),
            });
        }
        "graph_reveal.commit.sha" => {
            state.graph_reveal = Some(GraphRevealTarget::Commit { sha: oversized.into() });
        }
        "graph_reveal.worktree.path" => {
            state.graph_reveal = Some(GraphRevealTarget::Worktree { path: oversized.into() });
        }
        "inspection.path" => state.inspection.as_mut().unwrap().path = oversized.into(),
        "pinned_ref" => state.pinned_ref = Some(oversized.into()),
        "open_summary.branch" => {
            state.open_summary = Some(shared_types::RepositoryOpenSummary {
                branch: Some(oversized.into()),
                changed_files: 1,
            });
        }
        _ => panic!("missing oversized field case: {field}"),
    }
}

fn view_state(path: &Path) -> WorktreeViewState {
    WorktreeViewState {
        graph_seed_filter: None,
        working_comparison: WorktreeInspectionComparison::WorkdirToIndex,
        graph_scroll_anchor: Some(HistoryScrollAnchor { sha: "abc123".into(), offset: 11 }),
        diff_scroll_top: 128,
        diff_scroll_left: 0,
        worktree_path: path.to_string_lossy().into_owned(),
        surface: RepositorySurfaceTab::Changes,
        search: "saved search".into(),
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
        pinned_ref: Some("refs/heads/main".into()),
        open_summary: None,
        explorer_sections: [("section:tags".into(), false), ("local:folder:topic/".into(), true)]
            .into(),
        layout: RepositoryPaneLayout {
            explorer_width: 280,
            inspector_width: 360,
            diff_height: 420,
            explorer_collapsed: false,
            inspector_collapsed: false,
            diff_closed: false,
            commit_height: Some(320),
            commit_folded: true,
        },
    }
}

fn sql_store(root: &Path) -> store::SqlStore {
    store::open_app_sql_store(root).unwrap()
}

fn patch_full_state(sql: &store::SqlStore, state: &WorktreeViewState) {
    store::patch_worktree_view_state(
        sql,
        &WorktreeViewPatch {
            worktree_path: state.worktree_path.clone(),
            changes:
                serde_json::from_value::<std::collections::BTreeMap<String, serde_json::Value>>(
                    serde_json::to_value(state).unwrap(),
                )
                .unwrap()
                .into_iter()
                .filter(|(key, _)| key != "worktreePath")
                .collect(),
        },
    )
    .unwrap();
}

#[test]
fn patch_merges_fields_atomically_and_rejects_invalid_section_keys() {
    let root = tempfile::tempdir().unwrap();
    let worktree = root.path().join("checkout");
    std::fs::create_dir(&worktree).unwrap();
    let sql = sql_store(root.path());
    patch_full_state(&sql, &view_state(&worktree));
    let patch = WorktreeViewPatch {
        worktree_path: worktree.to_string_lossy().into_owned(),
        changes: [
            ("search".into(), serde_json::json!("edited search")),
            ("layout".into(), serde_json::json!({ "inspectorWidth": 410 })),
            ("explorerSections".into(), serde_json::json!({ "section:stashes": false })),
        ]
        .into(),
    };
    store::patch_worktree_view_state(&sql, &patch).unwrap();
    let saved = store::get_worktree_view_state(&sql, &worktree).unwrap().state.unwrap();
    assert_eq!(saved.search, "edited search");
    assert_eq!(saved.explorer_query, "src/");
    assert_eq!(saved.layout.explorer_width, 280);
    assert_eq!(saved.layout.inspector_width, 410);
    assert_eq!(saved.explorer_sections.get("section:tags"), Some(&false));
    assert_eq!(saved.explorer_sections.get("section:stashes"), Some(&false));

    let invalid = WorktreeViewPatch {
        worktree_path: patch.worktree_path,
        changes: [("explorerSections".into(), serde_json::json!({ "": true }))].into(),
    };
    assert!(store::patch_worktree_view_state(&sql, &invalid).is_err());
    let retained = store::get_worktree_view_state(&sql, &worktree).unwrap().state.unwrap();
    assert_eq!(retained.search, "edited search");
    assert_eq!(retained.explorer_sections.get("section:stashes"), Some(&false));

    let new_worktree = root.path().join("new-checkout");
    std::fs::create_dir(&new_worktree).unwrap();
    let initial = WorktreeViewPatch {
        worktree_path: new_worktree.to_string_lossy().into_owned(),
        changes: [("explorerSections".into(), serde_json::json!({ "section:tags": false }))].into(),
    };
    store::patch_worktree_view_state(&sql, &initial).unwrap();
    let created = store::get_worktree_view_state(&sql, &new_worktree).unwrap().state.unwrap();
    assert_eq!(created.explorer_sections.get("section:tags"), Some(&false));
    assert_eq!(created.layout.explorer_width, 220);
}

fn insert_raw(root: &Path, key: &str, payload: &[u8]) {
    let store = sql_store(root);
    write_blob(
        &store,
        &store::engine::WORKTREE_VIEW_STATE,
        &store::engine::RecordKey::new().text(key),
        key,
        payload,
    )
    .unwrap();
}

fn framed(key: &str, state: &WorktreeViewState) -> Vec<u8> {
    let mut bytes = vec![VIEW_STATE_ENCODING_VERSION];
    bytes.extend_from_slice(&1_u64.to_be_bytes());
    bytes.extend(serde_json::to_vec(&(key, state)).unwrap());
    bytes
}

fn framed_value(value: &serde_json::Value) -> Vec<u8> {
    let mut bytes = vec![VIEW_STATE_ENCODING_VERSION];
    bytes.extend_from_slice(&1_u64.to_be_bytes());
    bytes.extend(serde_json::to_vec(value).unwrap());
    bytes
}

#[test]
fn sqlite_round_trip_keeps_the_canonical_worktree_identity() {
    let root = tempfile::tempdir().unwrap();
    let worktree = root.path().join("checkout");
    std::fs::create_dir(&worktree).unwrap();
    let store = sql_store(root.path());
    let saved = view_state(&worktree);
    patch_full_state(&store, &saved);
    let read = store::get_worktree_view_state(&store, &worktree).unwrap();

    assert!(read.recovery.is_none());
    let restored = read.state.unwrap();
    assert_eq!(restored.working_comparison, saved.working_comparison);
    assert_eq!(restored.graph_scroll_anchor, saved.graph_scroll_anchor);
    assert_eq!(restored.diff_scroll_top, saved.diff_scroll_top);
    assert_eq!(restored.diff_scroll_left, saved.diff_scroll_left);
    assert_eq!(restored.surface, saved.surface);
    assert_eq!(restored.search, saved.search);
    assert_eq!(restored.explorer_query, saved.explorer_query);
    assert_eq!(restored.graph_reveal, saved.graph_reveal);
    assert_eq!(restored.selected_sha, saved.selected_sha);
    assert_eq!(restored.working_path, saved.working_path);
    assert_eq!(restored.working_row_key, saved.working_row_key);
    assert_eq!(restored.inspection.as_ref().unwrap().path, saved.inspection.as_ref().unwrap().path);
    assert_eq!(
        restored.inspection.as_ref().unwrap().comparison,
        saved.inspection.as_ref().unwrap().comparison
    );
    assert_eq!(
        restored.inspection.as_ref().unwrap().selected_path,
        saved.inspection.as_ref().unwrap().selected_path
    );
    assert_eq!(restored.pinned_ref, saved.pinned_ref);
    assert_eq!(restored.explorer_sections, saved.explorer_sections);
    assert_eq!(restored.layout.explorer_width, saved.layout.explorer_width);
    assert_eq!(restored.layout.inspector_width, saved.layout.inspector_width);
    assert_eq!(restored.layout.diff_height, saved.layout.diff_height);
    assert_eq!(restored.layout.explorer_collapsed, saved.layout.explorer_collapsed);
    assert_eq!(restored.layout.inspector_collapsed, saved.layout.inspector_collapsed);
    assert_eq!(restored.layout.diff_closed, saved.layout.diff_closed);
    let mut legacy = serde_json::to_value(&saved).unwrap();
    legacy.as_object_mut().unwrap().remove("explorerSections");
    legacy.as_object_mut().unwrap().remove("graphScrollAnchor");
    legacy.as_object_mut().unwrap().insert("graphScrollTop".into(), serde_json::json!(840));
    let restored_legacy: WorktreeViewState = serde_json::from_value(legacy).unwrap();
    assert!(restored_legacy.explorer_sections.is_empty());
    assert!(restored_legacy.graph_scroll_anchor.is_none());
}

#[test]
fn corrupt_sql_view_state_is_removed_with_a_recovery() {
    let root = tempfile::tempdir().unwrap();
    let worktree = root.path().join("checkout");
    std::fs::create_dir(&worktree).unwrap();
    let key = store::worktree_view_state_key(&worktree).unwrap();
    insert_raw(root.path(), &key, &[255]);
    let store = sql_store(root.path());

    let read = store::get_worktree_view_state(&store, &worktree).unwrap();
    assert!(read.state.is_none());
    assert!(read.recovery.is_some());
    let reread = store::get_worktree_view_state(&store, &worktree).unwrap();
    assert!(reread.state.is_none());
    assert!(reread.recovery.is_none());
}

#[test]
fn sqlite_view_state_evicts_oldest_entries_at_the_durable_limit() {
    let root = tempfile::tempdir().unwrap();
    let store = sql_store(root.path());
    let mut paths = Vec::<PathBuf>::new();
    for index in 0..=store::WORKTREE_VIEW_STATE_ROW_LIMIT {
        let path = root.path().join(format!("checkout-{index}"));
        std::fs::create_dir(&path).unwrap();
        patch_full_state(&store, &view_state(&path));
        paths.push(path);
    }

    assert!(paths.len() > store::WORKTREE_VIEW_STATE_ROW_LIMIT);
    let retained = paths
        .iter()
        .filter(|path| store::get_worktree_view_state(&store, path).unwrap().state.is_some())
        .count();
    assert_eq!(retained, store::WORKTREE_VIEW_STATE_ROW_LIMIT);
    assert!(store::get_worktree_view_state(&store, &paths[0]).unwrap().state.is_none());
    assert!(store::get_worktree_view_state(&store, paths.last().unwrap()).unwrap().state.is_some());
}

#[test]
fn graph_reveal_pin_and_filter_variants_survive_reopen() {
    let root = tempfile::tempdir().unwrap();
    let worktree = root.path().join("checkout");
    std::fs::create_dir(&worktree).unwrap();
    let sql = sql_store(root.path());
    for reveal in [
        None,
        Some(GraphRevealTarget::Worktree { path: worktree.to_string_lossy().into_owned() }),
        Some(GraphRevealTarget::Commit { sha: "def456".into() }),
    ] {
        let mut state = view_state(&worktree);
        state.graph_reveal = reveal.clone();
        state.pinned_ref = Some("refs/tags/v1".into());
        state.graph_seed_filter = Some(shared_types::GraphSeedFilter {
            hidden_refs: vec!["refs/heads/topic".into()],
            solo_ref: Some("refs/heads/main".into()),
        });
        patch_full_state(&sql, &state);
        let restored = store::get_worktree_view_state(&sql, &worktree).unwrap().state.unwrap();
        assert_eq!(restored.graph_reveal, reveal);
        assert_eq!(restored.pinned_ref, state.pinned_ref);
        assert_eq!(restored.graph_seed_filter, state.graph_seed_filter);
    }
}

#[test]
fn every_variable_sheddable_field_recovers_without_losing_layout_selection_or_scroll() {
    use std::collections::BTreeSet;

    let root = tempfile::tempdir().unwrap();
    let worktree = root.path().join("inventory");
    std::fs::create_dir(&worktree).unwrap();
    let baseline = view_state(&worktree);
    let fields = serde_json::to_value(&baseline).unwrap();
    let actual: BTreeSet<_> = fields.as_object().unwrap().keys().map(String::as_str).collect();
    let expected = BTreeSet::from([
        "graphSeedFilter",
        "workingComparison",
        "graphScrollAnchor",
        "diffScrollTop",
        "diffScrollLeft",
        "worktreePath",
        "surface",
        "search",
        "explorerQuery",
        "explorerSections",
        "graphReveal",
        "selectedSha",
        "workingPath",
        "workingRowKey",
        "inspection",
        "pinnedRef",
        "openSummary",
        "layout",
    ]);
    assert_eq!(actual, expected);
    let inspection: BTreeSet<_> =
        fields["inspection"].as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(inspection, BTreeSet::from(["path", "comparison", "selectedPath"]));
    let filter = shared_types::GraphSeedFilter { hidden_refs: Vec::new(), solo_ref: None };
    let filter = serde_json::to_value(filter).unwrap();
    let filter_fields: BTreeSet<_> =
        filter.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(filter_fields, BTreeSet::from(["hiddenRefs", "soloRef"]));
    let mut exercised_sheddable_cases = 0;
    for field in SHEDDABLE_FIELDS {
        let case_root = tempfile::tempdir().unwrap();
        let case_worktree = case_root.path().join("checkout");
        std::fs::create_dir(&case_worktree).unwrap();
        let key = store::worktree_view_state_key(&case_worktree).unwrap();
        let mut oversized = view_state(&case_worktree);
        oversize_field(&mut oversized, field, &"x".repeat(OVERSIZED_FIELD_BYTES));
        let payload = framed(&key, &oversized);
        assert!(payload.len() > store::WORKTREE_VIEW_STATE_VALUE_BUDGET_BYTES, "{field}");
        assert!(payload.len() < store::DURABLE_RECORD_BUDGET_BYTES, "{field}");
        insert_raw(case_root.path(), &key, &payload);
        let sql = sql_store(case_root.path());

        let read = store::get_worktree_view_state(&sql, &case_worktree).unwrap();
        let detail = match read.recovery {
            Some(shared_errors::Error::ViewStateRecovery { detail, .. }) => detail,
            other => panic!("{field}: expected typed recovery, got {other:?}"),
        };
        let expected_detail = match field.split_once('.') {
            Some((parent @ ("graph_reveal" | "open_summary"), _)) => parent,
            _ => field,
        };
        assert!(detail.contains(expected_detail), "{field}: {detail}");
        let restored = read.state.unwrap();
        assert_eq!(restored.layout.explorer_width, oversized.layout.explorer_width, "{field}");
        assert_eq!(restored.selected_sha, oversized.selected_sha, "{field}");
        assert_eq!(restored.working_path, oversized.working_path, "{field}");
        assert_eq!(restored.working_row_key, oversized.working_row_key, "{field}");
        assert_eq!(
            restored.inspection.as_ref().unwrap().selected_path,
            oversized.inspection.as_ref().unwrap().selected_path,
            "{field}"
        );
        assert_eq!(restored.graph_scroll_anchor, oversized.graph_scroll_anchor, "{field}");
        assert_eq!(restored.diff_scroll_top, oversized.diff_scroll_top, "{field}");
        assert_eq!(restored.diff_scroll_left, oversized.diff_scroll_left, "{field}");
        if field == "explorer_sections" {
            assert!(restored.explorer_sections.is_empty());
        }
        assert!(
            store::get_worktree_view_state(&sql, &case_worktree).unwrap().recovery.is_none(),
            "{field}"
        );

        let mut saved = view_state(&case_worktree);
        saved.search = "later save".into();
        patch_full_state(&sql, &saved);
        drop(sql);
        let reopened = sql_store(case_root.path());
        let read = store::get_worktree_view_state(&reopened, &case_worktree).unwrap();
        assert_eq!(read.state.unwrap().search, saved.search, "{field}");
        exercised_sheddable_cases += 1;
    }
    assert_eq!(exercised_sheddable_cases, 10);
}

#[test]
fn patch_rejects_oversized_merged_state_without_replacing_saved_record() {
    let root = tempfile::tempdir().unwrap();
    let worktree = root.path().join("checkout");
    std::fs::create_dir(&worktree).unwrap();
    let sql = sql_store(root.path());
    let saved = view_state(&worktree);
    patch_full_state(&sql, &saved);
    let mut oversized_sections: std::collections::BTreeMap<String, bool> = (0..10)
        .map(|index| (format!("remote:origin:{index}:{}", "x".repeat(900)), false))
        .collect();
    let key = store::worktree_view_state_key(&worktree).unwrap();
    oversized_sections.insert("section:tags".to_string(), true);
    let mut merged = saved.clone();
    merged.search = "s".repeat(HISTORY_SEARCH_LIMIT_BYTES);
    merged.explorer_query = "q".repeat(EXPLORER_FILTER_TEST_BYTES);
    merged.explorer_sections = oversized_sections.clone();
    assert!(framed(&key, &merged).len() > store::WORKTREE_VIEW_STATE_VALUE_BUDGET_BYTES);
    let patch = WorktreeViewPatch {
        worktree_path: worktree.to_string_lossy().into_owned(),
        changes: [
            ("search".to_string(), serde_json::json!(merged.search)),
            ("explorerQuery".to_string(), serde_json::json!(merged.explorer_query)),
            ("explorerSections".to_string(), serde_json::to_value(oversized_sections).unwrap()),
        ]
        .into(),
    };

    let error = store::patch_worktree_view_state(&sql, &patch).unwrap_err();
    assert!(matches!(error, shared_errors::Error::Store { operation: "view_state_oversized", .. }));
    let restored = store::get_worktree_view_state(&sql, &worktree).unwrap().state.unwrap();
    assert_eq!(restored.search, saved.search);
    assert_eq!(restored.explorer_sections, saved.explorer_sections);
}

#[test]
fn missing_and_replaced_worktrees_keep_the_original_saved_state() {
    let root = tempfile::tempdir().unwrap();
    let worktree = root.path().join("checkout");
    let detached = root.path().join("detached");
    std::fs::create_dir(&worktree).unwrap();
    let sql = sql_store(root.path());
    patch_full_state(&sql, &view_state(&worktree));
    let saved = store::get_worktree_view_state(&sql, &worktree).unwrap().state.unwrap();
    let saved = serde_json::to_value(saved).unwrap();
    std::fs::rename(&worktree, &detached).unwrap();
    assert!(matches!(
        store::get_worktree_view_state(&sql, &worktree),
        Err(shared_errors::Error::Store { .. })
    ));
    std::fs::rename(&detached, &worktree).unwrap();
    let restored = store::get_worktree_view_state(&sql, &worktree).unwrap().state.unwrap();
    assert_eq!(serde_json::to_value(restored).unwrap(), saved);
    std::fs::rename(&worktree, &detached).unwrap();
    std::fs::create_dir(&worktree).unwrap();
    let replaced = store::get_worktree_view_state(&sql, &worktree).unwrap();
    assert!(replaced.state.is_none());
    assert!(replaced.recovery.is_none());
    std::fs::remove_dir(&worktree).unwrap();
    std::fs::rename(&detached, &worktree).unwrap();
    let restored = store::get_worktree_view_state(&sql, &worktree).unwrap().state.unwrap();
    assert_eq!(serde_json::to_value(restored).unwrap(), saved);
}

#[test]
fn older_and_newer_serialized_fields_remain_compatible() {
    let root = tempfile::tempdir().unwrap();
    let worktree = root.path().join("checkout");
    std::fs::create_dir(&worktree).unwrap();
    let key = store::worktree_view_state_key(&worktree).unwrap();
    let mut json = serde_json::to_value(view_state(&worktree)).unwrap();
    let fields = json.as_object_mut().unwrap();
    fields.remove(PINNED_REF_FIELD);
    fields.remove("graphSeedFilter");
    fields.insert("revisionRailCollapsed".into(), serde_json::Value::Bool(true));
    let row = serde_json::json!([key, json]);
    insert_raw(
        root.path(),
        &store::worktree_view_state_key(&worktree).unwrap(),
        &framed_value(&row),
    );
    let read = store::get_worktree_view_state(&sql_store(root.path()), &worktree).unwrap();
    assert!(read.recovery.is_none());
    let state = read.state.unwrap();
    assert_eq!(state.pinned_ref, None);
    assert_eq!(state.graph_seed_filter, None);
}
