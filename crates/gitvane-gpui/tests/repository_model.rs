use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::path::Path;
use std::rc::Rc;

use gitvane_gpui::copy;
use gitvane_gpui::element_ids::{
    SIDEBAR_HEAD_CHIP_ID, SIDEBAR_HEADER_SELECTOR, SIDEBAR_NEW_BRANCH_ID, SIDEBAR_SECTION_PREFIX,
    SIDEBAR_STICKY_SECTION_PREFIX, ref_row_selector, section_selector,
};
use gitvane_gpui::molecules::BranchDropWiring;
use gitvane_gpui::organisms::{SidebarActions, SidebarFrame, repository_sidebar};
use gitvane_gpui::theme;
use gpui::prelude::*;
use gpui::{
    App, Context, IntoElement, Pixels, Point, Render, ScrollHandle, TestAppContext,
    VisualTestContext, Window, div,
};

use gitvane_gpui::messages::MessageSeverity;
use gitvane_gpui::model::{
    CardMove, HeadChip, Listing, LoadEffect, LoadGate, ManagementAction, Notice, OperationKind,
    RefRowKind, RefSection, RefSectionKind, RemoteHostView, RepositoryData, SectionStates,
    ShellEntryKind, ShellHistory, ShellPage, SidebarFocus, SidebarKey, SidebarStep, SidebarTarget,
    SplitDrag, SplitLayout, SplitSide, StashDropStep, StickySection, coupling_notices,
    message_notices, remote_host_section, repository_display, shell_entries, sidebar_rows,
    sidebar_sections, sidebar_stops, sticky_section, unavailable_line, unavailable_reason,
    watch_start_effect,
};
use shared_errors::{Error, PreviewSourceUnavailableReason};
use shared_types::remote_host_specs::RemoteHostSpecs;
use shared_types::repository_insights::{
    CouplingRelation, CouplingReport, CouplingUnavailableReason,
};
use shared_types::{
    BranchRef, MessageAvailability, MessageInsights, MessageUnavailableReason, MessageWarning,
    RefKind, RemoteEntry, RepositoryUnavailableReason, StashEntry, SubmoduleEntry,
    SubmoduleIndexPin, SubmoduleListing, SubmoduleMetadata, SubmodulePin, SubmodulePresence,
    SubtreeEntry, SubtreeListing, Worktree, WorktreeUnavailableReason,
};

const HOST_DAEMON: &str = "1.2.3";
const HOST_ROWS: usize = 3;
const BYTES_PER_GIBIBYTE: u64 = 1 << 30;
const SIDEBAR_DEFAULT_WIDTH: f32 = 220.0;
const SIDEBAR_MIN_WIDTH: f32 = 160.0;
const SIDEBAR_MAX_WIDTH: f32 = 420.0;
const DRAG_OVERSHOOT: f32 = 10_000.0;
const LOCAL_BRANCH_COUNT: usize = 3;

fn branch(name: &str, kind: RefKind, remote: Option<&str>, head: bool, ahead: u32) -> BranchRef {
    BranchRef {
        name: name.to_owned(),
        full_name: format!("refs/{name}"),
        kind,
        remote_name: remote.map(str::to_owned),
        target_sha: "0".repeat(40),
        is_head: head,
        upstream: None,
        ahead,
        behind: 0,
    }
}

fn stash(index: usize, message: &str) -> StashEntry {
    StashEntry {
        index,
        message: message.to_owned(),
        oid: "1".repeat(40),
        parent_oid: "2".repeat(40),
        untracked_parent_oid: None,
        branch_name: None,
        created_at: None,
    }
}

fn worktree(path: &str, branch: Option<&str>) -> Worktree {
    Worktree {
        path: path.to_owned(),
        branch_name: branch.map(str::to_owned),
        head_oid: None,
        locked: false,
        lock_reason: None,
        prunable: false,
        is_current: false,
        unavailable_reason: branch.is_none().then_some(WorktreeUnavailableReason::Missing),
    }
}

fn submodule(path: &str, name: Option<&str>) -> SubmoduleEntry {
    SubmoduleEntry {
        path: path.to_owned(),
        metadata: match name {
            Some(name) => SubmoduleMetadata::Configured { name: name.to_owned(), url: None },
            None => SubmoduleMetadata::Undeclared,
        },
        head_pin: SubmodulePin::Absent,
        index_pin: SubmoduleIndexPin::Absent,
        presence: SubmodulePresence::Present,
    }
}

fn subtree(prefix: &str) -> SubtreeEntry {
    SubtreeEntry {
        prefix: prefix.to_owned(),
        split_commit: None,
        mainline_commit: None,
        remote_hint: None,
        last_sync_commit: "3".repeat(40),
    }
}

fn data() -> RepositoryData {
    RepositoryData {
        branches: vec![
            branch("zeta", RefKind::LocalBranch, None, false, 0),
            branch("main", RefKind::LocalBranch, None, true, 2),
            branch("alpha", RefKind::LocalBranch, None, false, 0),
            branch("origin/main", RefKind::RemoteBranch, Some("origin"), false, 0),
            branch("origin/feature", RefKind::RemoteBranch, Some("origin"), false, 0),
        ],
        tags: Listing::Listed(vec!["v2".to_owned(), "v1".to_owned()]),
        remotes: vec![
            RemoteEntry { name: "origin".to_owned(), sanitized_url: "u".to_owned() },
            RemoteEntry { name: "backup".to_owned(), sanitized_url: "b".to_owned() },
        ],
        stashes: vec![stash(0, "wip login"), stash(1, "experiment")],
        worktrees: Listing::Listed(vec![
            worktree("/work/repo", Some("main")),
            worktree("/work/gone", None),
        ]),
        submodules: Listing::Listed(SubmoduleListing {
            entries: vec![submodule("vendor/lib", Some("lib")), submodule("vendor/raw", None)],
            truncation: None,
            issues: Vec::new(),
        }),
        subtrees: Listing::Listed(SubtreeListing {
            entries: vec![subtree("crates/shared"), subtree("docs/theme")],
            complete: true,
            malformed_count: 0,
        }),
        uncounted: Default::default(),
        merging: false,
        rebasing: false,
        cherry_picking: false,
        reverting: false,
    }
}

fn listed_worktree_count(data: &RepositoryData) -> usize {
    data.worktrees.listed().map_or(0, Vec::len)
}

fn listed_submodule_count(data: &RepositoryData) -> usize {
    data.submodules.listed().map_or(0, |listing| listing.entries.len())
}

fn listed_subtree_count(data: &RepositoryData) -> usize {
    data.subtrees.listed().map_or(0, |listing| listing.entries.len())
}

fn listed_tag_count(data: &RepositoryData) -> usize {
    match &data.tags {
        Listing::Listed(tags) => tags.len(),
        Listing::Pending | Listing::Unavailable(_) => 0,
    }
}

fn labels(data: &RepositoryData, query: &str, kind: RefSectionKind) -> Vec<String> {
    sidebar_sections(data, query)
        .into_iter()
        .filter(|section| section.kind == kind)
        .flat_map(|section| section.groups)
        .flat_map(|group| group.rows)
        .map(|row| row.label)
        .collect()
}

#[test]
fn sections_follow_the_fixed_order() {
    let sections = sidebar_sections(&data(), "");
    let kinds: Vec<RefSectionKind> = sections.iter().map(|section| section.kind).collect();
    assert_eq!(
        kinds,
        vec![
            RefSectionKind::Branches,
            RefSectionKind::Remotes,
            RefSectionKind::Tags,
            RefSectionKind::Stashes,
            RefSectionKind::Worktrees,
            RefSectionKind::Submodules,
            RefSectionKind::Subtrees
        ]
    );
}

#[test]
fn local_branches_list_the_current_branch_first() {
    let sections = sidebar_sections(&data(), "");
    let rows = &sections[0].groups[0].rows;
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[0].label, "main");
    assert!(rows[0].current);
    assert_eq!(rows[0].ahead, 0);
    assert_eq!(rows[1].label, "alpha");
    assert_eq!(rows[2].label, "zeta");
    assert!(rows.iter().all(|row| row.kind == RefRowKind::LocalBranch));
}

#[test]
fn local_divergence_counts_show_only_with_an_upstream() {
    let mut tracked = data();
    let head = tracked.branches.iter_mut().find(|branch| branch.is_head).unwrap();
    head.upstream = Some("origin/main".to_owned());
    head.behind = 1;
    let untracked = sidebar_sections(&data(), "");
    let tracked = sidebar_sections(&tracked, "");
    let untracked_rows = &untracked[0].groups[0].rows;
    let tracked_rows = &tracked[0].groups[0].rows;
    assert_eq!(untracked_rows.len(), LOCAL_BRANCH_COUNT);
    assert_eq!(tracked_rows.len(), LOCAL_BRANCH_COUNT);
    assert!(untracked_rows.iter().all(|row| row.ahead == 0 && row.behind == 0));
    assert_eq!((tracked_rows[0].ahead, tracked_rows[0].behind), (2, 1));
}

#[test]
fn remote_branches_group_per_remote_without_the_remote_prefix() {
    let sections = sidebar_sections(&data(), "");
    let groups = &sections[1].groups;
    let headings: Vec<Option<&str>> = groups.iter().map(|group| group.heading.as_deref()).collect();
    assert_eq!(headings, vec![Some("backup"), Some("origin")]);
    assert!(groups[0].rows.is_empty());
    let origin: Vec<&str> = groups[1].rows.iter().map(|row| row.label.as_str()).collect();
    assert_eq!(origin, vec!["feature", "main"]);
}

#[test]
fn tags_are_sorted_and_stashes_keep_listing_order() {
    assert_eq!(labels(&data(), "", RefSectionKind::Tags), vec!["v1", "v2"]);
    assert_eq!(labels(&data(), "", RefSectionKind::Stashes), vec!["wip login", "experiment"]);
}

#[test]
fn filter_is_case_insensitive_across_every_kind() {
    let filtered = data();
    assert_eq!(labels(&filtered, "MAIN", RefSectionKind::Branches), vec!["main"]);
    assert_eq!(labels(&filtered, "MAIN", RefSectionKind::Remotes), vec!["main"]);
    assert_eq!(labels(&filtered, "V1", RefSectionKind::Tags), vec!["v1"]);
    assert_eq!(labels(&filtered, "WIP", RefSectionKind::Stashes), vec!["wip login"]);
}

#[test]
fn filter_hides_sections_and_remote_groups_without_matches() {
    let sections = sidebar_sections(&data(), "feature");
    assert_eq!(sections.len(), 1);
    assert_eq!(sections[0].kind, RefSectionKind::Remotes);
    assert_eq!(sections[0].groups.len(), 1);
    assert_eq!(sections[0].groups[0].heading.as_deref(), Some("origin"));
    assert!(sidebar_sections(&data(), "no-such-ref").is_empty());
}

#[test]
fn worktree_submodule_and_subtree_sections_list_every_entry() {
    let fixture = data();
    let worktrees = labels(&fixture, "", RefSectionKind::Worktrees);
    assert_eq!(worktrees.len(), listed_worktree_count(&fixture));
    assert_eq!(worktrees, vec!["repo \u{b7} main", "gone \u{b7} Detached"]);
    let submodules = labels(&fixture, "", RefSectionKind::Submodules);
    assert_eq!(submodules.len(), listed_submodule_count(&fixture));
    assert_eq!(submodules, vec!["lib", "vendor/raw"]);
    let subtrees = labels(&fixture, "", RefSectionKind::Subtrees);
    assert_eq!(subtrees.len(), listed_subtree_count(&fixture));
    assert_eq!(subtrees, vec!["crates/shared", "docs/theme"]);
}

#[test]
fn filter_narrows_worktrees_submodules_and_subtrees_by_path() {
    let fixture = data();
    assert_eq!(labels(&fixture, "GONE", RefSectionKind::Worktrees), vec!["gone \u{b7} Detached"]);
    assert_eq!(labels(&fixture, "RAW", RefSectionKind::Submodules), vec!["vendor/raw"]);
    assert_eq!(labels(&fixture, "THEME", RefSectionKind::Subtrees), vec!["docs/theme"]);
    assert!(labels(&fixture, "no-such", RefSectionKind::Worktrees).is_empty());
}

#[test]
fn row_ids_are_unique_across_kinds() {
    let sections = sidebar_sections(&data(), "");
    let ids: Vec<String> = sections
        .iter()
        .flat_map(|section| &section.groups)
        .flat_map(|group| &group.rows)
        .map(|row| row.id.clone())
        .collect();
    let mut unique = ids.clone();
    unique.sort();
    unique.dedup();
    let fixture = data();
    let population = fixture.branches.len()
        + listed_tag_count(&fixture)
        + fixture.stashes.len()
        + listed_worktree_count(&fixture)
        + listed_submodule_count(&fixture)
        + listed_subtree_count(&fixture);
    assert!(population > 0);
    assert_eq!(ids.len(), population);
    assert_eq!(unique.len(), ids.len());
}

#[test]
fn operation_prefers_rebase_then_cherry_pick_then_merge() {
    let mut state = data();
    assert_eq!(state.operation(), None);
    state.merging = true;
    assert_eq!(state.operation(), Some(OperationKind::Merge));
    state.cherry_picking = true;
    assert_eq!(state.operation(), Some(OperationKind::CherryPick));
    state.rebasing = true;
    assert_eq!(state.operation(), Some(OperationKind::Rebase));
    assert_eq!(OperationKind::Rebase.job_label(), copy::OPERATION_REBASE);
}

#[test]
fn current_branch_ignores_remote_heads() {
    assert_eq!(data().current_branch(), Some("main"));
}

#[test]
fn unavailable_mapping_follows_the_typed_variant() {
    let cases = [
        (
            Error::RepositoryNotFound { path: "/gone".into() },
            Some(RepositoryUnavailableReason::Missing),
        ),
        (
            Error::RepositoryPathUnavailable { path: "/gone".into() },
            Some(RepositoryUnavailableReason::Missing),
        ),
        (
            Error::PreviewSourceUnavailable {
                path: "/locked".into(),
                reason: PreviewSourceUnavailableReason::PermissionDenied,
            },
            Some(RepositoryUnavailableReason::PermissionDenied),
        ),
        (
            Error::Validation { reason: "bad".to_owned() },
            Some(RepositoryUnavailableReason::InvalidRepository),
        ),
        (Error::Git { operation: "branches", detail: "boom".to_owned() }, None),
    ];
    for (error, expected) in cases {
        assert_eq!(unavailable_reason(&error), expected);
    }
}

#[test]
fn unavailable_lines_are_distinct_per_reason() {
    let lines = [
        unavailable_line(RepositoryUnavailableReason::Missing),
        unavailable_line(RepositoryUnavailableReason::InvalidRepository),
        unavailable_line(RepositoryUnavailableReason::PermissionDenied),
    ];
    assert_eq!(lines, [copy::MISSING_PATH, copy::INVALID_REPOSITORY, copy::PERMISSION_DENIED]);
}

#[test]
fn only_the_latest_load_is_admitted() {
    let mut gate = LoadGate::default();
    let first = gate.begin();
    assert!(gate.admits(first));
    let second = gate.begin();
    assert!(!gate.admits(first));
    assert!(gate.admits(second));
    assert_ne!(first, second);
}

#[test]
fn remote_branches_outside_their_remote_are_not_listed() {
    let mut state = data();
    state.branches.push(branch("stray", RefKind::RemoteBranch, Some("origin"), false, 0));
    let origin: Vec<String> = labels(&state, "", RefSectionKind::Remotes);
    assert_eq!(origin, vec!["feature", "main"]);
}

#[test]
fn stale_load_results_are_rejected() {
    let mut gate = LoadGate::default();
    let first = gate.begin();
    gate.begin();
    assert!(matches!(gate.resolve(first, Ok(data())), LoadEffect::Stale));
    assert!(matches!(
        gate.resolve(first, Err(Error::Git { operation: "branches", detail: "late".to_owned() })),
        LoadEffect::Stale
    ));
}

#[test]
fn current_load_success_becomes_ready() {
    let mut gate = LoadGate::default();
    let generation = gate.begin();
    let LoadEffect::Ready(loaded) = gate.resolve(generation, Ok(data())) else {
        panic!("unexpected load effect");
    };
    assert_eq!(loaded.current_branch(), Some("main"));
}

#[test]
fn load_failure_yields_one_failed_effect_carrying_the_detail() {
    let mut gate = LoadGate::default();
    let generation = gate.begin();
    let error = Error::Git { operation: "branches", detail: "boom".to_owned() };
    let expected = error.to_string();
    let LoadEffect::Failed(detail) = gate.resolve(generation, Err(error)) else {
        panic!("unexpected load effect");
    };
    assert_eq!(detail, expected);
}

#[test]
fn unavailable_load_failures_do_not_become_failed() {
    let mut gate = LoadGate::default();
    let generation = gate.begin();
    let outcome = gate.resolve(generation, Err(Error::RepositoryNotFound { path: "/gone".into() }));
    assert!(matches!(outcome, LoadEffect::Unavailable(RepositoryUnavailableReason::Missing)));
}

#[test]
fn watch_validation_failure_is_a_toast_and_keeps_the_repository_available() {
    let error = Error::Validation { reason: "path is not utf-8".to_owned() };
    let effect = watch_start_effect(&error);
    assert_eq!(effect.unavailable, None);
    assert_eq!(effect.toast, Some(error.to_string()));
}

#[test]
fn watch_failures_reported_by_the_load_stay_silent() {
    let missing = watch_start_effect(&Error::RepositoryNotFound { path: "/gone".into() });
    assert_eq!(missing.unavailable, Some(RepositoryUnavailableReason::Missing));
    assert_eq!(missing.toast, None);
    let denied = watch_start_effect(&Error::PreviewSourceUnavailable {
        path: "/locked".into(),
        reason: PreviewSourceUnavailableReason::PermissionDenied,
    });
    assert_eq!(denied.unavailable, Some(RepositoryUnavailableReason::PermissionDenied));
    assert_eq!(denied.toast, None);
}

#[test]
fn untyped_watch_failures_toast_without_an_unavailable_state() {
    let error = Error::Ipc { detail: "owner missing".to_owned() };
    let effect = watch_start_effect(&error);
    assert_eq!(effect.unavailable, None);
    assert_eq!(effect.toast, Some(error.to_string()));
}

#[test]
fn late_watch_failures_cannot_override_a_newer_load() {
    let mut gate = LoadGate::default();
    let started = gate.begin();
    let effect = watch_start_effect(&Error::RepositoryNotFound { path: "/gone".into() });
    assert_eq!(
        gate.watch_unavailable(started, &effect),
        Some(RepositoryUnavailableReason::Missing)
    );
    gate.begin();
    assert_eq!(gate.watch_unavailable(started, &effect), None);
}

#[test]
fn a_failed_tag_read_leaves_the_load_ready_with_tags_marked_unavailable() {
    let detail = Error::Git { operation: "list_tags", detail: "tag read failed".to_owned() };
    let tags = Listing::from_read(Err(detail));
    let failure = tags.failure().map(Error::to_string);
    assert!(failure.as_deref().is_some_and(|text| text.contains("tag read failed")));
    let fixture = RepositoryData { tags, ..data() };
    let mut gate = LoadGate::default();
    let generation = gate.begin();
    let LoadEffect::Ready(loaded) = gate.resolve(generation, Ok(fixture)) else {
        panic!("a failed tag read must not fail the load");
    };
    let sections = sidebar_sections(&loaded, "");
    let tags: Vec<_> =
        sections.iter().filter(|section| section.kind == RefSectionKind::Tags).collect();
    assert_eq!(tags.len(), 1);
    assert_eq!(tags[0].row_count(), 0);
    assert!(tags[0].unavailable);
    assert_eq!(tags[0].count_label().as_deref(), Some(copy::SECTION_COUNT_UNAVAILABLE));
    assert!(tags[0].groups.iter().all(|group| group.heading.is_none()));
    assert!(!labels(&loaded, "", RefSectionKind::Branches).is_empty());
}

#[test]
fn a_failed_listing_read_marks_only_its_section_unavailable() {
    let detail = |operation| Error::Git { operation, detail: "listing read failed".to_owned() };
    let cases = [RefSectionKind::Worktrees, RefSectionKind::Submodules, RefSectionKind::Subtrees];
    for failed in cases {
        let fixture = data();
        let populated = [
            (RefSectionKind::Worktrees, listed_worktree_count(&fixture)),
            (RefSectionKind::Submodules, listed_submodule_count(&fixture)),
            (RefSectionKind::Subtrees, listed_subtree_count(&fixture)),
        ];
        assert!(populated.iter().all(|(_, count)| *count > 0));
        let fixture = match failed {
            RefSectionKind::Worktrees => RepositoryData {
                worktrees: Listing::from_read(Err(detail("list_worktrees"))),
                ..fixture
            },
            RefSectionKind::Submodules => RepositoryData {
                submodules: Listing::from_read(Err(detail("list_submodules"))),
                ..fixture
            },
            _ => RepositoryData {
                subtrees: Listing::from_read(Err(detail("list_subtrees"))),
                ..fixture
            },
        };
        let mut gate = LoadGate::default();
        let generation = gate.begin();
        let LoadEffect::Ready(loaded) = gate.resolve(generation, Ok(fixture)) else {
            panic!("a failed listing read must not fail the load");
        };
        let sections = sidebar_sections(&loaded, "");
        for (kind, count) in populated {
            let section: Vec<_> = sections.iter().filter(|section| section.kind == kind).collect();
            assert_eq!(section.len(), 1);
            if kind == failed {
                assert_eq!(section[0].row_count(), 0);
                assert!(section[0].unavailable);
                assert_eq!(
                    section[0].count_label().as_deref(),
                    Some(copy::SECTION_COUNT_UNAVAILABLE)
                );
            } else {
                assert!(!section[0].unavailable);
                assert_eq!(section[0].row_count(), count);
            }
        }
        let failures = [
            loaded.worktrees.failure().is_some(),
            loaded.submodules.failure().is_some(),
            loaded.subtrees.failure().is_some(),
        ];
        assert_eq!(failures.iter().filter(|failed| **failed).count(), 1);
    }
}

#[test]
fn a_failed_branch_read_still_fails_the_load() {
    let mut gate = LoadGate::default();
    let generation = gate.begin();
    let error = Error::Git { operation: "list_branches", detail: "refs unreadable".to_owned() };
    assert!(matches!(gate.resolve(generation, Err(error)), LoadEffect::Failed(_)));
}

#[test]
fn a_listed_tag_read_reports_no_failure() {
    let tags = Listing::from_read(Ok(vec!["v1".to_owned()]));
    assert!(tags.failure().is_none());
}

#[test]
fn sidebar_collapse_shows_the_rail_and_expand_restores_the_dragged_width() {
    let mut layout = SplitLayout::new(SplitSide::Sidebar);
    let default = layout.rendered_width();
    layout.set_width(default + 40.0);
    let dragged = layout.rendered_width();
    layout.toggle();
    assert!(layout.is_collapsed());
    assert!(layout.rendered_width() < default);
    layout.toggle();
    assert!(!layout.is_collapsed());
    assert_eq!(layout.rendered_width(), dragged);
}

#[test]
fn ref_selection_resolves_the_commit_the_graph_must_focus() {
    let mut fixture = data();
    fixture.branches[1].target_sha = "a".repeat(40);
    fixture.branches[3].target_sha = "b".repeat(40);
    let rows: Vec<_> = sidebar_sections(&fixture, "")
        .into_iter()
        .flat_map(|section| section.groups)
        .flat_map(|group| group.rows)
        .filter(|row| matches!(row.kind, RefRowKind::LocalBranch | RefRowKind::RemoteBranch))
        .collect();
    assert_eq!(rows.len(), 5);
    let targets: Vec<Option<String>> = rows.iter().map(|row| fixture.ref_target(&row.id)).collect();
    assert!(targets.iter().all(Option::is_some));
    assert!(targets.contains(&Some("a".repeat(40))));
    assert!(targets.contains(&Some("b".repeat(40))));
    assert_eq!(fixture.ref_target("tag:absent"), None);
    assert_eq!(fixture.ref_target("tag:v1"), Some("refs/tags/v1".to_owned()));
    assert_eq!(fixture.ref_target("worktree:/work/repo"), None);
    assert!(fixture.names_worktree("worktree:/work/repo"));
    assert_eq!(fixture.worktree_path("worktree:/work/repo"), Some("/work/repo"));
    assert_eq!(fixture.worktree_path("worktree:/work/absent"), None);
    assert_eq!(fixture.ref_target("branch:refs/missing"), None);
}

fn selected_kinds(page: ShellPage, repository_open: bool) -> Vec<(ShellEntryKind, bool)> {
    let count = usize::from(repository_open);
    shell_entries(page, count, repository_open.then_some(0))
        .iter()
        .map(|entry| (entry.kind, entry.selected))
        .collect()
}

#[test]
fn without_an_open_repository_only_the_dashboard_entry_exists_and_is_selected() {
    for page in [ShellPage::Dashboard, ShellPage::Workspace] {
        assert_eq!(selected_kinds(page, false), vec![(ShellEntryKind::Dashboard, true)]);
    }
    assert_eq!(
        selected_kinds(ShellPage::Settings, false),
        vec![(ShellEntryKind::Dashboard, false)]
    );
}

#[test]
fn an_open_repository_adds_a_tab_and_selection_follows_the_page() {
    assert_eq!(
        selected_kinds(ShellPage::Workspace, true),
        vec![(ShellEntryKind::Dashboard, false), (ShellEntryKind::Repository, true)]
    );
    assert_eq!(
        selected_kinds(ShellPage::Dashboard, true),
        vec![(ShellEntryKind::Dashboard, true), (ShellEntryKind::Repository, false)]
    );
    assert_eq!(
        selected_kinds(ShellPage::Settings, true),
        vec![(ShellEntryKind::Dashboard, false), (ShellEntryKind::Repository, false)]
    );
}

#[test]
fn each_entry_targets_the_page_it_selects() {
    let entries = shell_entries(ShellPage::Dashboard, 1, Some(0));
    assert_eq!(entries.len(), 2);
    for entry in &entries {
        let expected = match entry.kind {
            ShellEntryKind::Dashboard => ShellPage::Dashboard,
            ShellEntryKind::Repository => ShellPage::Workspace,
        };
        assert_eq!(entry.page, expected);
    }
}

#[test]
fn the_repository_tab_is_labelled_by_the_directory_name() {
    assert_eq!(
        repository_display(Path::new("/work/gitvane"), None).expect("named").name,
        "gitvane"
    );
    assert!(matches!(repository_display(Path::new("/"), None), Err(Error::Validation { .. })));
}

#[test]
fn history_steps_back_and_forward_through_recorded_pages() {
    let mut history = ShellHistory::new(ShellPage::Dashboard);
    assert!(!history.can_go_back() && !history.can_go_forward());
    history.record(ShellPage::Workspace);
    assert!(history.can_go_back() && !history.can_go_forward());
    assert_eq!(history.back(), Some(ShellPage::Dashboard));
    assert_eq!(history.back(), None);
    assert!(history.can_go_forward());
    assert_eq!(history.forward(), Some(ShellPage::Workspace));
    assert_eq!(history.forward(), None);
}

#[test]
fn recording_after_going_back_drops_the_forward_pages() {
    let mut history = ShellHistory::new(ShellPage::Dashboard);
    history.record(ShellPage::Workspace);
    history.record(ShellPage::Dashboard);
    assert_eq!(history.back(), Some(ShellPage::Workspace));
    history.record(ShellPage::Dashboard);
    assert!(!history.can_go_forward());
    assert_eq!(history.back(), Some(ShellPage::Workspace));
    assert!(history.can_go_forward());
}

#[test]
fn forgetting_a_page_collapses_its_neighbours() {
    let mut history = ShellHistory::new(ShellPage::Dashboard);
    history.record(ShellPage::Workspace);
    history.record(ShellPage::Dashboard);
    history.forget(ShellPage::Workspace);
    assert!(!history.can_go_back() && !history.can_go_forward());
    history.record(ShellPage::Dashboard);
    assert_eq!(history.back(), None);
}

fn relation(path: &str, companion: &str) -> CouplingRelation {
    CouplingRelation {
        path: path.to_owned(),
        companion: companion.to_owned(),
        support: 4,
        path_commits: 5,
    }
}

fn ready_report(
    observed: &[&str],
    unobserved: &[&str],
    missing: Vec<CouplingRelation>,
) -> CouplingReport {
    CouplingReport::Ready {
        window_commits: 100,
        eligible_commits: 90,
        observed_paths: observed.iter().map(|path| (*path).to_owned()).collect(),
        unobserved_paths: unobserved.iter().map(|path| (*path).to_owned()).collect(),
        relations: Vec::new(),
        missing,
    }
}

#[test]
fn coupling_notices_name_each_missing_companion_and_unobserved_files() {
    let paths = vec!["a.rs".to_owned(), "b.rs".to_owned()];
    let missing = vec![relation("a.rs", "c.rs"), relation("a.rs", "d.rs")];
    let expected = missing.len() + 1;
    let notices = coupling_notices(&paths, &ready_report(&["a.rs"], &["b.rs"], missing));
    assert_eq!(notices.len(), expected);
    assert_eq!(
        notices[0].summary,
        "a.rs usually changes with c.rs, which is not staged for this commit."
    );
    assert_eq!(
        notices[2],
        Notice {
            severity: MessageSeverity::Warning,
            summary: "Coupling unavailable for 1 file".to_owned(),
            detail: vec!["b.rs".to_owned()],
        }
    );
}

#[test]
fn coupling_notices_say_unavailable_when_a_staged_path_is_not_covered() {
    let paths = vec!["a.rs".to_owned(), "b.rs".to_owned()];
    let uncovered = coupling_notices(&paths, &ready_report(&["a.rs"], &[], Vec::new()));
    let failed = coupling_notices(
        &paths,
        &CouplingReport::Unavailable { reason: CouplingUnavailableReason::Cache },
    );
    assert_eq!(uncovered.len(), 1);
    assert_eq!(uncovered, failed);
    assert_eq!(uncovered[0].summary, "File coupling is unavailable for this repository.");
}

fn available_insights(warnings: Vec<MessageWarning>, limit: Option<usize>) -> MessageInsights {
    MessageInsights {
        availability: MessageAvailability::Available,
        unavailable_reason: None,
        subject_limit: limit,
        warnings,
        ..MessageInsights::unavailable(MessageUnavailableReason::Repository)
    }
}

#[test]
fn message_notices_map_each_warning_and_the_unavailable_state() {
    let warnings = vec![
        MessageWarning::SubjectTooLong,
        MessageWarning::ExpectedConventional,
        MessageWarning::ExpectedTicketPrefix,
        MessageWarning::ExpectedTicketSuffix,
    ];
    let expected = warnings.len();
    let limited = message_notices(&available_insights(warnings.clone(), Some(72)));
    assert_eq!(limited.len(), expected);
    assert_eq!(limited[0].summary, copy::message_subject_too_long(72));
    let generic = message_notices(&available_insights(warnings, None));
    assert_eq!(generic[0].summary, copy::MESSAGE_SUBJECT_TOO_LONG_GENERIC);
    assert!(message_notices(&available_insights(Vec::new(), None)).is_empty());
    let unavailable =
        message_notices(&MessageInsights::unavailable(MessageUnavailableReason::ReadFailure));
    assert_eq!(unavailable.len(), 1);
    assert_eq!(unavailable[0].summary, copy::MESSAGE_INSIGHTS_UNAVAILABLE);
}

#[test]
fn coupling_notices_report_the_selection_limit() {
    let paths = vec!["a.rs".to_owned()];
    let notices = coupling_notices(
        &paths,
        &CouplingReport::Unavailable {
            reason: CouplingUnavailableReason::SelectionLimit { selected: 300, limit: 200 },
        },
    );
    assert_eq!(notices.len(), 1);
    assert_eq!(
        notices[0].summary,
        "File coupling is unavailable for 300 selected files (limit 200)."
    );
}

fn host_view(specs: Option<Listing<RemoteHostSpecs>>) -> RemoteHostView {
    RemoteHostView { daemon_version: HOST_DAEMON.to_owned(), repositories: 2, specs }
}

fn host_labels(host: &RemoteHostView) -> Vec<String> {
    let section = remote_host_section(host);
    assert_eq!(section.kind, RefSectionKind::RemoteHost);
    assert_eq!(section.groups.len(), 1);
    let rows = &section.groups[0].rows;
    assert_eq!(rows.len(), HOST_ROWS);
    assert!(rows.iter().all(|row| row.kind == RefRowKind::HostNote));
    rows.iter().map(|row| row.label.clone()).collect()
}

#[test]
fn remote_host_section_lists_daemon_repositories_and_unrequested_specs() {
    assert_eq!(
        host_labels(&host_view(None)),
        vec![
            copy::host_daemon(HOST_DAEMON),
            copy::host_repositories(2),
            copy::HOST_SPECS_UNKNOWN.to_owned()
        ]
    );
}

#[test]
fn remote_host_section_formats_listed_specs() {
    let specs = RemoteHostSpecs::new(8, 16 * BYTES_PER_GIBIBYTE, "Linux 6.8".to_owned()).unwrap();
    let labels = host_labels(&host_view(Some(Listing::Listed(specs))));
    let separator = copy::DETAIL_SEPARATOR;
    assert_eq!(labels[2], format!("8 cores{separator}16.0 GiB{separator}Linux 6.8"));
}

#[test]
fn remote_host_section_renders_the_typed_unavailable_state() {
    let failed = Listing::Unavailable(Error::RemoteSessionUnavailable);
    assert_eq!(host_labels(&host_view(Some(failed)))[2], copy::HOST_SPECS_UNAVAILABLE);
}

#[test]
fn remote_host_copy_pluralises_counts() {
    assert_eq!(copy::host_repositories(1), "1 repository open");
    assert_eq!(copy::host_repositories(3), "3 repositories open");
    let single = copy::host_specs(1, BYTES_PER_GIBIBYTE, "Linux");
    let separator = copy::DETAIL_SEPARATOR;
    assert!(single.starts_with(&format!("1 core{separator}")));
}

#[test]
fn the_sidebar_default_and_drag_bounds_match_the_vue_layout() {
    let layout = SplitLayout::new(SplitSide::Sidebar);
    assert_eq!(layout.width(), SIDEBAR_DEFAULT_WIDTH);
    let drag = SplitDrag::begin(SplitSide::Sidebar, 0.0, layout.width());
    assert_eq!(drag.size_at(-DRAG_OVERSHOOT), SIDEBAR_MIN_WIDTH);
    assert_eq!(drag.size_at(DRAG_OVERSHOOT), SIDEBAR_MAX_WIDTH);
}

#[test]
fn the_head_chip_carries_the_head_branch_tracking_and_working_status() {
    let mut tracked = data();
    let head = tracked.branches.iter_mut().find(|branch| branch.is_head).unwrap();
    head.upstream = Some("origin/main".to_owned());
    head.behind = 1;
    let chip = HeadChip::of(&tracked, None).unwrap();
    assert_eq!(chip.name, "main");
    assert_eq!(chip.id, "branch:refs/main");
    assert_eq!(chip.tracking, Some((2, 1)));
    let statuses: Vec<String> = [None, Some(0), Some(1), Some(3)]
        .into_iter()
        .map(|changes| HeadChip::of(&tracked, changes).unwrap().status())
        .collect();
    assert_eq!(statuses, vec!["—", "Clean", "1 change", "3 changes"]);
    assert_eq!(HeadChip::of(&data(), Some(0)).unwrap().tracking, None);
}

#[test]
fn a_detached_head_has_no_head_chip() {
    let mut detached = data();
    assert!(HeadChip::of(&detached, Some(0)).is_some());
    detached.branches.iter_mut().for_each(|branch| branch.is_head = false);
    assert!(HeadChip::of(&detached, Some(0)).is_none());
}

#[test]
fn the_local_section_is_titled_local_and_counts_its_rows() {
    let sections = sidebar_sections(&data(), "");
    let local = sections.iter().find(|section| section.kind == RefSectionKind::Branches).unwrap();
    assert_eq!(local.kind.title(), "Local");
    assert_eq!(local.row_count(), labels(&data(), "", RefSectionKind::Branches).len());
    assert_eq!(local.row_count(), LOCAL_BRANCH_COUNT);
}

use crate::click_support;
use crate::support;

const SIDEBAR_SECTION_COUNT: usize = 7;

struct SidebarHost {
    sections: Vec<RefSection>,
    chip: Option<HeadChip>,
    layout: SplitLayout,
    scroll: ScrollHandle,
    states: SectionStates,
    toggled: Rc<RefCell<Vec<RefSectionKind>>>,
    new_branches: Rc<Cell<usize>>,
    context_targets: Rc<RefCell<Vec<String>>>,
}

impl Render for SidebarHost {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let toggled = Rc::clone(&self.toggled);
        let new_branches = Rc::clone(&self.new_branches);
        let context_targets = Rc::clone(&self.context_targets);
        let actions = SidebarActions {
            select: Rc::new(|_: &str, _: &mut App| {}),
            context: Rc::new(move |target: &str, _: Point<Pixels>, _: &mut App| {
                context_targets.borrow_mut().push(target.to_owned())
            }),
            toggle: Rc::new(|_: &mut App| {}),
            new_branch: Rc::new(move |_: &mut App| new_branches.set(new_branches.get() + 1)),
            toggle_section: Rc::new(move |kind: RefSectionKind, _: &mut App| {
                toggled.borrow_mut().push(kind)
            }),
            toggle_folder: Rc::new(|_: &str, _: &mut App| {}),
            fetch_remote: Rc::new(|_: &str, _: &mut App| {}),
            row_action: Rc::new(|_: &str, _: &mut App| {}),
            stash_drop: Rc::new(|_: StashDropStep, _: &str, _: &mut App| {}),
            open_menu: Rc::new(|_: Point<Pixels>, _: &mut App| {}),
            move_section: Rc::new(|_: RefSectionKind, _: RefSectionKind, _: &mut App| {}),
            open_section_menu: Rc::new(|_: Point<Pixels>, _: &mut App| {}),
            section_action: Rc::new(|_: ManagementAction, _: &mut App| {}),
            branch_drop: BranchDropWiring {
                can_drop: Rc::new(|_: &str, _: &str, _: &App| false),
                on_drop: Rc::new(|_: &str, _: &str, _: Point<Pixels>, _: &mut App| {}),
            },
        };
        let collapsed_folders = HashSet::new();
        let rows = sidebar_rows(&self.sections, &self.states, &collapsed_folders);
        div().size_full().child(repository_sidebar(
            div(),
            &SidebarFrame {
                name: Some("repo"),
                path: None,
                chip: self.chip.as_ref(),
                sections: &self.sections,
                rows: &rows,
                selected: None,
                layout: &self.layout,
                scroll: &self.scroll,
                section_states: &self.states,
                collapsed_folders: &collapsed_folders,
                confirming_stash: None,
                can_fetch: false,
                can_open_menu: false,
                navigation: None,
            },
            &actions,
        ))
    }
}

fn sidebar_host(states: SectionStates, with_chip: bool) -> SidebarHost {
    SidebarHost {
        sections: sidebar_sections(&data(), ""),
        chip: with_chip.then(|| HeadChip::of(&data(), Some(0))).flatten(),
        layout: SplitLayout::new(SplitSide::Sidebar),
        scroll: ScrollHandle::new(),
        states,
        toggled: Rc::new(RefCell::new(Vec::new())),
        new_branches: Rc::new(Cell::new(0)),
        context_targets: Rc::new(RefCell::new(Vec::new())),
    }
}

fn mount_sidebar(cx: &mut TestAppContext, host: SidebarHost) -> &mut VisualTestContext {
    let (_, window) = cx.add_window_view(move |_, _| host);
    support::redraw(window);
    window
}

fn first_row_selector(section: &RefSection) -> String {
    let row = section.groups.iter().flat_map(|group| group.rows.first()).next().unwrap();
    ref_row_selector(&row.id)
}

#[test]
fn every_section_renders_a_header_and_its_rows_when_expanded() {
    let host = sidebar_host(SectionStates::new(), true);
    let sections = host.sections.clone();
    assert_eq!(sections.len(), SIDEBAR_SECTION_COUNT);
    let mut cx = TestAppContext::single();
    let window = mount_sidebar(&mut cx, host);
    assert!(support::bounds(window, SIDEBAR_HEADER_SELECTOR.to_owned()).is_some());
    assert!(support::bounds(window, SIDEBAR_HEAD_CHIP_ID.to_owned()).is_some());
    let headers = (0..sections.len())
        .filter(|index| {
            support::bounds(window, section_selector(SIDEBAR_SECTION_PREFIX, *index)).is_some()
        })
        .count();
    assert_eq!(headers, sections.len());
    assert!(support::bounds(window, first_row_selector(&sections[0])).is_some());
}

#[test]
fn a_collapsed_section_hides_its_rows_and_keeps_its_header() {
    let states = SectionStates::from([(RefSectionKind::Branches, false)]);
    let host = sidebar_host(states, true);
    let sections = host.sections.clone();
    let hidden = first_row_selector(&sections[0]);
    let shown = first_row_selector(&sections[1]);
    assert_eq!(sections[0].kind, RefSectionKind::Branches);
    let mut cx = TestAppContext::single();
    let window = mount_sidebar(&mut cx, host);
    assert!(support::bounds(window, section_selector(SIDEBAR_SECTION_PREFIX, 0)).is_some());
    assert!(support::bounds(window, hidden).is_none());
    assert!(support::bounds(window, shown).is_some());
}

#[test]
fn clicking_a_section_header_toggles_that_section() {
    let host = sidebar_host(SectionStates::new(), true);
    let toggled = Rc::clone(&host.toggled);
    let kinds: Vec<RefSectionKind> = host.sections.iter().map(|section| section.kind).collect();
    assert_eq!(kinds.len(), SIDEBAR_SECTION_COUNT);
    let mut cx = TestAppContext::single();
    let window = mount_sidebar(&mut cx, host);
    click_support::click(window, section_selector(SIDEBAR_SECTION_PREFIX, 1));
    assert_eq!(*toggled.borrow(), vec![kinds[1]]);
}

#[test]
fn clicking_new_branch_requests_the_branch_form() {
    let host = sidebar_host(SectionStates::new(), true);
    let new_branches = Rc::clone(&host.new_branches);
    let mut cx = TestAppContext::single();
    let window = mount_sidebar(&mut cx, host);
    click_support::click(window, SIDEBAR_NEW_BRANCH_ID.to_owned());
    assert_eq!(new_branches.get(), 1);
}

#[test]
fn a_detached_head_disables_new_branch_and_hides_the_chip() {
    let host = sidebar_host(SectionStates::new(), false);
    let new_branches = Rc::clone(&host.new_branches);
    let mut cx = TestAppContext::single();
    let window = mount_sidebar(&mut cx, host);
    assert!(support::bounds(window, SIDEBAR_HEAD_CHIP_ID.to_owned()).is_none());
    click_support::click(window, SIDEBAR_NEW_BRANCH_ID.to_owned());
    assert_eq!(new_branches.get(), 0);
}

#[test]
fn a_collapsed_sidebar_renders_the_header_without_sections() {
    let mut host = sidebar_host(SectionStates::new(), true);
    host.layout.toggle();
    assert!(host.layout.is_collapsed());
    let mut cx = TestAppContext::single();
    let window = mount_sidebar(&mut cx, host);
    assert!(support::bounds(window, SIDEBAR_HEADER_SELECTOR.to_owned()).is_some());
    assert!(support::bounds(window, SIDEBAR_HEAD_CHIP_ID.to_owned()).is_none());
    assert!(support::bounds(window, section_selector(SIDEBAR_SECTION_PREFIX, 0)).is_none());
}

#[test]
fn no_sticky_header_renders_before_the_list_scrolls() {
    let host = sidebar_host(SectionStates::new(), true);
    let mut cx = TestAppContext::single();
    let window = mount_sidebar(&mut cx, host);
    let sticky = (0..SIDEBAR_SECTION_COUNT)
        .filter(|index| {
            support::bounds(window, section_selector(SIDEBAR_STICKY_SECTION_PREFIX, *index))
                .is_some()
        })
        .count();
    assert_eq!(sticky, 0);
}

#[test]
fn the_sticky_section_is_the_last_header_above_the_viewport() {
    let tops = [0.0, 100.0, 200.0, 300.0];
    let cases = [
        (0.0, None),
        (50.0, Some(StickySection { index: 0, offset_px: 0.0 })),
        (150.0, Some(StickySection { index: 1, offset_px: 0.0 })),
        (320.0, Some(StickySection { index: 3, offset_px: 0.0 })),
    ];
    let expected = cases.len();
    let mut checked = 0;
    for (viewport_top, sticky) in cases {
        assert_eq!(sticky_section(&tops, viewport_top, theme::TABLE_HEADER_H_PX), sticky);
        checked += 1;
    }
    assert_eq!(checked, expected);
    assert!(sticky_section(&[], 10.0, theme::TABLE_HEADER_H_PX).is_none());
}

#[test]
fn the_next_section_pushes_the_sticky_header_up() {
    let pushed = sticky_section(&[0.0, 100.0], 80.0, theme::TABLE_HEADER_H_PX);
    assert_eq!(pushed, Some(StickySection { index: 0, offset_px: -8.0 }));
    let clear = sticky_section(&[0.0, 100.0], 60.0, theme::TABLE_HEADER_H_PX);
    assert_eq!(clear, Some(StickySection { index: 0, offset_px: 0.0 }));
}

#[test]
fn sidebar_focus_walks_stops_across_collapsed_sections_and_folds_with_left_right() {
    let sections = sidebar_sections(&data(), "");
    let kinds: Vec<RefSectionKind> = sections.iter().map(|section| section.kind).collect();
    let collapsed: SectionStates = kinds.iter().skip(1).map(|kind| (*kind, false)).collect();
    let stops = sidebar_stops(&sections, &collapsed, &HashSet::new());
    let first_rows = sections[0].row_count();
    assert_eq!(stops.len(), kinds.len() + first_rows);
    let mut focus = SidebarFocus::default();
    let down = SidebarKey::Move(CardMove::Next);
    let section = SidebarTarget::Section;
    assert!(matches!(focus.press(down, &stops), Some(SidebarStep::Moved(_))));
    assert_eq!(focus.cursor(), Some(&section(kinds[0])));
    assert_eq!(
        focus.press(SidebarKey::Collapse, &stops),
        Some(SidebarStep::Toggle(section(kinds[0])))
    );
    assert!(matches!(focus.press(SidebarKey::Expand, &stops), Some(SidebarStep::Moved(_))));
    assert!(matches!(focus.cursor(), Some(SidebarTarget::Row(_) | SidebarTarget::Folder(_))));
    assert!(matches!(focus.press(SidebarKey::Collapse, &stops), Some(SidebarStep::Moved(_))));
    assert_eq!(focus.cursor(), Some(&section(kinds[0])));
    let last = SidebarKey::Move(CardMove::Last);
    assert!(matches!(focus.press(last, &stops), Some(SidebarStep::Moved(_))));
    assert_eq!(focus.cursor(), Some(&section(kinds[kinds.len() - 1])));
    assert!(matches!(focus.press(down, &stops), Some(SidebarStep::Moved(_))));
    assert_eq!(focus.cursor(), Some(&section(kinds[kinds.len() - 1])));
    let first = SidebarKey::Move(CardMove::First);
    assert!(matches!(focus.press(first, &stops), Some(SidebarStep::Moved(_))));
    assert_eq!(focus.cursor(), Some(&section(kinds[0])));
}

#[test]
fn sidebar_click_places_the_cursor_so_down_continues_from_it() {
    let sections = sidebar_sections(&data(), "");
    let stops = sidebar_stops(&sections, &SectionStates::new(), &HashSet::new());
    assert!(stops.len() >= 3);
    let down = SidebarKey::Move(CardMove::Next);
    for (index, clicked) in stops.iter().enumerate().take(stops.len() - 1) {
        let mut focus = SidebarFocus::default();
        focus.place(clicked.target.clone());
        assert!(matches!(focus.press(down, &stops), Some(SidebarStep::Moved(_))));
        assert_eq!(focus.cursor(), Some(&stops[index + 1].target));
    }
}

#[test]
fn a_superseded_snapshot_error_is_never_a_failure_and_a_real_one_keeps_its_reason() {
    let superseded = Error::JobCancelled {
        query_key: "gitvane:cherry_pick_in_progress".to_owned(),
        sequence: 786,
        reason: "SupersededByNewerRequest".to_owned(),
        cause: shared_errors::JobCancellationCause::SupersededByNewerRequest,
    };
    let real = Error::Git { operation: "status", detail: "index locked".to_owned() };
    let outcomes = [(superseded, true), (real, false)];
    assert_eq!(outcomes.len(), 2);
    for (error, expect_superseded) in outcomes {
        let mut gate = LoadGate::default();
        let generation = gate.begin();
        let expected = error.to_string();
        match gate.resolve(generation, Err(error)) {
            LoadEffect::Superseded => assert!(expect_superseded),
            LoadEffect::Failed(detail) => assert!(!expect_superseded && detail == expected),
            _ => panic!("unexpected load effect"),
        }
        assert!(!gate.in_flight());
    }
}

#[test]
fn a_superseded_current_load_can_retry_but_never_settles_a_newer_load() {
    let mut gate = LoadGate::default();
    let cancelled = || Error::JobCancelled {
        query_key: "repository".to_owned(),
        sequence: 1,
        reason: "superseded".to_owned(),
        cause: shared_errors::JobCancellationCause::SupersededByNewerRequest,
    };
    let first = gate.begin();
    assert!(matches!(gate.resolve(first, Err(cancelled())), LoadEffect::Superseded));
    assert!(!gate.in_flight());
    let retry = gate.begin();
    assert!(gate.in_flight());
    assert!(matches!(gate.resolve(first, Err(cancelled())), LoadEffect::Stale));
    assert!(gate.in_flight());
    assert!(matches!(gate.resolve(retry, Ok(data())), LoadEffect::Ready(_)));
    assert!(!gate.in_flight());
    assert!(matches!(gate.resolve(first, Err(cancelled())), LoadEffect::Stale));
}

#[test]
fn scheduler_shutdown_stops_the_current_load_without_a_superseded_failure() {
    let mut gate = LoadGate::default();
    let generation = gate.begin();
    let error = Error::JobCancelled {
        query_key: "repository".to_owned(),
        sequence: 1,
        reason: "scheduler stopped".to_owned(),
        cause: shared_errors::JobCancellationCause::SchedulerShutdown,
    };
    assert!(matches!(gate.resolve(generation, Err(error)), LoadEffect::Stopped));
    assert!(!gate.in_flight());
}

#[test]
fn a_remote_heading_menu_button_opens_that_remotes_context_menu() {
    let host = sidebar_host(SectionStates::new(), true);
    let targets = Rc::clone(&host.context_targets);
    let remotes =
        host.sections.iter().find(|section| section.kind == RefSectionKind::Remotes).unwrap();
    let remote = remotes.groups.iter().find_map(|group| group.heading.clone()).unwrap();
    let mut cx = TestAppContext::single();
    let window = mount_sidebar(&mut cx, host);
    let selector = gitvane_gpui::element_ids::remote_menu_selector(&remote);
    assert!(support::bounds(window, selector.clone()).is_some());
    click_support::click(window, selector);
    assert_eq!(*targets.borrow(), vec![gitvane_gpui::model::remote_name_row_id(&remote)]);
}

fn reconnect_catalog(session: &str) -> shared_types::remote_connect::RemoteConnectionCatalog {
    use shared_types::remote_catalog::{CatalogMethod, GrantedRepository, RepositoryGrants};
    use shared_types::remote_protocol::{
        HandshakeNonce, JsonRpcVersion, ProtocolText, REMOTE_PROTOCOL_VERSION, RemoteGrantId,
        RemoteIncarnationId, RemoteSessionId, ServerWelcome,
    };
    let version = ProtocolText::try_from("0.1.0".to_owned()).unwrap();
    let welcome = ServerWelcome {
        protocol_version: REMOTE_PROTOCOL_VERSION,
        client_nonce: HandshakeNonce::try_from("fixture-nonce-0001".to_owned()).unwrap(),
        session_id: RemoteSessionId::try_from(session.to_owned()).unwrap(),
        incarnation: RemoteIncarnationId::try_from("fixture-incarnation-0001".to_owned()).unwrap(),
        daemon_version: version.clone(),
        request_bytes: 4096,
        response_bytes: 4096,
    };
    let grants = RepositoryGrants {
        jsonrpc: JsonRpcVersion::V2,
        protocol_version: REMOTE_PROTOCOL_VERSION,
        method: CatalogMethod::RepositoryGrants,
        session_id: welcome.session_id.clone(),
        incarnation: welcome.incarnation.clone(),
        host_grant_id: RemoteGrantId::try_from("fixture-host-grant-0001".to_owned()).unwrap(),
        repositories: vec![GrantedRepository {
            grant_id: RemoteGrantId::try_from("fixture-grant-0001".to_owned()).unwrap(),
            label: ProtocolText::try_from("repo".to_owned()).unwrap(),
            repository_path: "/srv/repo".to_owned(),
        }],
    };
    let mut catalog = shared_types::remote_connect::RemoteConnectionCatalog::from_authenticated(
        &welcome, &grants, &version,
    )
    .unwrap();
    catalog
        .add_repository(
            RemoteGrantId::try_from("fixture-grant-0002".to_owned()).unwrap(),
            ProtocolText::try_from("worktree".to_owned()).unwrap(),
            "/srv/worktree".to_owned(),
        )
        .unwrap();
    catalog
}

#[test]
fn reconnect_remaps_every_repository_of_the_old_host_by_its_catalog_label() {
    use gitvane_gpui::model::{RemoteHealthBoard, reconnected_repository};
    use shared_types::remote_connect::RemoteDisconnectReason;
    let old = reconnect_catalog("fixture-session-0001");
    let new = reconnect_catalog("fixture-session-0002");
    let other = reconnect_catalog("fixture-session-0003");
    assert_eq!(old.repositories().len(), 2);
    assert_eq!(new.repositories().len(), old.repositories().len());
    let event = old
        .disconnected(RemoteDisconnectReason::Requested, None)
        .remove(0)
        .reconnected(new.clone());
    let mut board = RemoteHealthBoard::default();
    board.apply(&event.clone().reconnecting());
    assert_eq!(
        board.health(Path::new(event.endpoint())),
        Some(gitvane_gpui::model::RemoteHealth::Reconnecting)
    );
    for event in new.disconnected(RemoteDisconnectReason::Requested, None) {
        board.apply(&event);
    }
    board.apply(&event);
    assert_eq!(board.health(Path::new(event.endpoint())), None);
    for (before, after) in old.repositories().iter().zip(new.repositories()) {
        let path = Path::new(before.endpoint());
        assert_eq!(
            reconnected_repository(path, before.label().as_str(), &event).unwrap(),
            Some(Path::new(after.endpoint()).to_path_buf())
        );
        assert_eq!(board.health(Path::new(after.endpoint())), None);
        let absent = reconnected_repository(path, "absent", &event);
        if before.endpoint() == event.endpoint() {
            assert!(matches!(
                absent,
                Err(Error::RemoteCall { code: "remote_connect_invalid_catalog", .. })
            ));
        } else {
            assert_eq!(absent.unwrap(), None);
        }
    }
    let unrelated = &other.repositories()[0];
    assert_eq!(
        reconnected_repository(Path::new(unrelated.endpoint()), "repo", &event).unwrap(),
        None
    );
    assert_eq!(reconnected_repository(Path::new("/local/repo"), "repo", &event).unwrap(), None);
    assert_eq!(
        reconnected_repository(
            Path::new(old.repositories()[0].endpoint()),
            "repo",
            &event.reconnecting()
        )
        .unwrap(),
        None
    );
}
