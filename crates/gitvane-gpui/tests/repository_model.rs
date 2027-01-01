use gitvane_gpui::copy;
use gitvane_gpui::symbols;
use std::path::Path;

use git_engine::OpenSequence;
use gitvane_gpui::model::{
    Listing, LoadEffect, LoadGate, OperationAction, OperationKind, RefRowKind, RefSectionKind,
    RepositoryData, ShellHistory, ShellPage, coupling_notices, sidebar_sections,
    unavailable_reason, watch_start_effect, with_run_titles,
};
use shared_errors::{Error, PreviewSourceUnavailableReason};
use shared_types::repository_insights::{CouplingRelation, CouplingReport};
use shared_types::{
    BranchRef, RefKind, RemoteEntry, RepositoryUnavailableReason, StashEntry, SubmoduleEntry,
    SubmoduleIndexPin, SubmoduleListing, SubmoduleMetadata, SubmodulePin, SubmodulePresence,
    SubtreeEntry, SubtreeListing, Worktree, WorktreeUnavailableReason,
};

fn branch(name: &str, kind: RefKind, remote: Option<&str>, head: bool, ahead: u32) -> BranchRef {
    BranchRef {
        name: name.to_owned(),
        full_name: format!("refs/{name}"),
        kind,
        remote_name: remote.map(str::to_owned),
        target_sha: "0".repeat(40),
        is_head: head,
        upstream: None,
        upstream_gone: None,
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
        tags: Listing::Listed(vec!["v1".to_owned(), "v2".to_owned()]),
        remotes: vec![
            RemoteEntry {
                name: "origin".to_owned(),
                sanitized_url: "u".to_owned(),
                for_pull_request: false,
            },
            RemoteEntry {
                name: "backup".to_owned(),
                sanitized_url: "b".to_owned(),
                for_pull_request: false,
            },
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
            address_base: None,
        }),
        subtrees: Listing::Listed(SubtreeListing {
            entries: vec![subtree("crates/shared"), subtree("docs/theme")],
            complete: true,
            malformed_count: 0,
        }),
        ..crate::support::repository_data(Vec::new())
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
fn filter_is_case_insensitive_across_every_kind() {
    let filtered = data();
    assert_eq!(labels(&filtered, "MAIN", RefSectionKind::Branches), vec!["main"]);
    assert_eq!(labels(&filtered, "MAIN", RefSectionKind::Remotes), vec!["main"]);
    assert_eq!(labels(&filtered, "V1", RefSectionKind::Tags), vec!["v1"]);
    assert_eq!(labels(&filtered, "WIP", RefSectionKind::Stashes), vec!["wip login"]);
}

#[test]
fn operation_prefers_rebase_then_cherry_pick_then_merge() {
    let mut state = data();
    assert_eq!(state.operation(), None);
    state.merging = true;
    assert_eq!(state.operation(), Some(OperationKind::Merge));
    state.cherry_picking = true;
    assert_eq!(state.operation(), Some(OperationKind::CherryPick));
    let offered = |state: &RepositoryData| {
        [OperationAction::Forget, OperationAction::Skip, OperationAction::Abort]
            .map(|action| state.offers(action))
    };
    assert_eq!(offered(&state), [false, true, true]);
    state.open_sequence = Some(OpenSequence::HeadMoved);
    assert_eq!(offered(&state), [true, false, true]);
    state.open_sequence = Some(OpenSequence::StartMissing);
    assert_eq!(offered(&state), [true, false, false]);
    state.rebasing = true;
    assert_eq!(state.operation(), Some(OperationKind::Rebase));
    assert_eq!(OperationKind::Rebase.job_label(), copy::OPERATION_REBASE.as_str());
}

#[test]
fn the_background_job_offers_what_the_open_sequence_allows() {
    let mut state = data();
    state.cherry_picking = true;
    let offered =
        |state: &RepositoryData| state.job_actions().map(|(_, action)| action).collect::<Vec<_>>();
    assert_eq!(offered(&state), [OperationAction::Continue, OperationAction::Abort]);
    state.open_sequence = Some(OpenSequence::StartMissing);
    assert_eq!(offered(&state), [OperationAction::Forget, OperationAction::Continue]);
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
fn watch_validation_failure_is_a_toast_and_keeps_the_repository_available() {
    let error = Error::Validation { reason: "path is not utf-8".to_owned() };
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
                    Some(symbols::SECTION_COUNT_UNAVAILABLE)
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
fn coupling_notices_name_each_missing_companion_but_no_new_file() {
    let paths = vec!["a.rs".to_owned(), "b.rs".to_owned()];
    let missing = vec![relation("a.rs", "c.rs"), relation("a.rs", "d.rs")];
    let expected = missing.len();
    let notices = coupling_notices(&paths, &ready_report(&["a.rs"], &["b.rs"], missing));
    assert_eq!(notices.len(), expected);
    assert_eq!(
        notices[0].summary,
        "a.rs usually changes with c.rs, which is not staged for this commit."
    );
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
        assert_eq!(reconnected_repository(path, "absent", &event).unwrap(), None);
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

#[test]
fn the_folder_of_an_agent_run_is_listed_under_the_name_of_the_run() {
    let folder = |run: &str| format!("/work/repo/.git/gitvane-agent-worktrees/{run}/checkout");
    let named = "1".repeat(32);
    let unknown = "abcdef01".repeat(4);
    let data = RepositoryData {
        worktrees: Listing::Listed(vec![
            worktree(&folder(&named), Some("a")),
            worktree(&folder(&unknown), Some("b")),
        ]),
        ..data()
    };
    let titles = [(named, "Add subtract".to_owned())].into_iter().collect();

    let shown: Vec<String> = with_run_titles(sidebar_sections(&data, ""), &titles)
        .into_iter()
        .filter(|section| section.kind == RefSectionKind::Worktrees)
        .flat_map(|section| section.groups)
        .flat_map(|group| group.rows)
        .map(|row| row.label)
        .collect();

    assert_eq!(shown, ["Add subtract".to_owned(), copy::agent_run_worktree("abcdef01")]);
}
