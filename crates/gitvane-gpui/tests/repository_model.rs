use gitvane_gpui::copy;
use gitvane_gpui::model::{
    OperationKind, RefRowKind, RefSectionKind, RepositoryData, sidebar_sections, unavailable_line,
    unavailable_reason,
};
use shared_errors::Error;
use shared_types::{BranchRef, RefKind, RemoteEntry, RepositoryUnavailableReason, StashEntry};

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

fn data() -> RepositoryData {
    RepositoryData {
        branches: vec![
            branch("zeta", RefKind::LocalBranch, None, false, 0),
            branch("main", RefKind::LocalBranch, None, true, 2),
            branch("alpha", RefKind::LocalBranch, None, false, 0),
            branch("origin/main", RefKind::RemoteBranch, Some("origin"), false, 0),
            branch("origin/feature", RefKind::RemoteBranch, Some("origin"), false, 0),
        ],
        tags: vec!["v2".to_owned(), "v1".to_owned()],
        remotes: vec![
            RemoteEntry { name: "origin".to_owned(), sanitized_url: "u".to_owned() },
            RemoteEntry { name: "backup".to_owned(), sanitized_url: "b".to_owned() },
        ],
        stashes: vec![stash(0, "wip login"), stash(1, "experiment")],
        merging: false,
        rebasing: false,
        cherry_picking: false,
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
            RefSectionKind::Stashes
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
    assert_eq!(rows[0].ahead, 2);
    assert_eq!(rows[1].label, "alpha");
    assert_eq!(rows[2].label, "zeta");
    assert!(rows.iter().all(|row| row.kind == RefRowKind::LocalBranch));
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
    assert!(ids.len() >= 9);
    assert_eq!(unique.len(), ids.len());
}

#[test]
fn operation_banner_prefers_rebase_then_cherry_pick_then_merge() {
    let mut state = data();
    assert_eq!(state.operation(), None);
    state.merging = true;
    assert_eq!(state.operation(), Some(OperationKind::Merge));
    state.cherry_picking = true;
    assert_eq!(state.operation(), Some(OperationKind::CherryPick));
    state.rebasing = true;
    assert_eq!(state.operation(), Some(OperationKind::Rebase));
    assert_eq!(OperationKind::Rebase.banner(), copy::OPERATION_REBASE);
}

#[test]
fn current_branch_ignores_remote_heads() {
    assert_eq!(data().current_branch(), Some("main"));
}

#[test]
fn unavailable_mapping_is_total() {
    let missing = Error::RepositoryNotFound { path: "/gone".into() };
    assert_eq!(unavailable_reason(&missing), RepositoryUnavailableReason::Missing);
    let invalid = Error::Validation { reason: "bad".to_owned() };
    assert_eq!(unavailable_reason(&invalid), RepositoryUnavailableReason::InvalidRepository);
    assert_eq!(
        unavailable_line(RepositoryUnavailableReason::PermissionDenied),
        copy::PERMISSION_DENIED
    );
    assert_eq!(unavailable_line(RepositoryUnavailableReason::Missing), copy::MISSING_PATH);
}
