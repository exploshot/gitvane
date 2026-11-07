use std::time::SystemTime;

use shared_types::RepositoryStatus;
use shared_types::recent_repositories::{RecentRemoteRepository, RecentRepositoryEntry};
use workspace_runtime::dashboard::{
    ATTENTION_ORDER, AttentionAction, AttentionItem, AttentionKind, BranchState, DashboardRow,
    RepositoryReport, RowPhase, RowState, StaleCause, UnavailableReason,
};
use workspace_runtime::dashboard_actions::{
    AttentionActionKind, RecentAction, attention_action_kind, recent_actions,
};

const LOCAL: &str = "/work/local";
const REMOTE: &str = "ssh://builder.test/srv/remote";

fn entry(remote: bool) -> RecentRepositoryEntry {
    RecentRepositoryEntry {
        path: if remote { REMOTE } else { LOCAL }.to_owned(),
        opened_at: 1,
        availability: None,
        remote: remote.then(|| RecentRemoteRepository {
            host: "builder.test".to_owned(),
            port: None,
            remote_path: "/srv/remote".to_owned(),
            label: "remote".to_owned(),
        }),
    }
}

fn report() -> RepositoryReport {
    RepositoryReport::new(
        RepositoryStatus {
            head: Some("main".to_owned()),
            head_sha: Some("a".repeat(40)),
            detached: false,
            merge_state: None,
            entries: Vec::new(),
        },
        BranchState::Loaded(Vec::new()),
        SystemTime::UNIX_EPOCH,
    )
}

fn state_for(phase: RowPhase) -> RowState {
    match phase {
        RowPhase::Loading => RowState::Loading { previous: None },
        RowPhase::Ready => RowState::Ready(report()),
        RowPhase::Stale => RowState::Stale { report: report(), cause: StaleCause::Interrupted },
        RowPhase::Unavailable => RowState::Unavailable(UnavailableReason::Missing),
        RowPhase::RemoteClosed => RowState::RemoteClosed,
    }
}

fn expected_primary(remote: bool, phase: RowPhase) -> RecentAction {
    match (remote, phase) {
        (true, _) => RecentAction::ReopenRemote,
        (false, RowPhase::Unavailable) => RecentAction::Regrant,
        (false, _) => RecentAction::Open,
    }
}

#[test]
fn every_row_state_maps_to_the_shared_action_rule_and_stays_removable() {
    let mut checked = 0;
    for phase in RowPhase::ALL {
        for remote in [false, true] {
            let row = DashboardRow { entry: entry(remote), state: state_for(phase) };
            assert_eq!(row.state.phase(), phase);
            let actions = recent_actions(&row);
            assert_eq!(actions.primary, expected_primary(remote, phase), "{phase:?} {remote}");
            assert_eq!(actions.secondary, [RecentAction::Remove]);
            let all: Vec<RecentAction> = actions.all().collect();
            assert_eq!(all, vec![actions.primary, RecentAction::Remove]);
            checked += 1;
        }
    }
    assert!(checked > 0);
    assert_eq!(checked, RowPhase::ALL.len() * 2);
}

#[test]
fn every_local_unavailable_reason_offers_regrant() {
    let reasons = [
        UnavailableReason::Missing,
        UnavailableReason::InvalidRepository,
        UnavailableReason::PermissionDenied,
        UnavailableReason::IdentityChanged,
        UnavailableReason::AccessNeeded,
        UnavailableReason::NotChecked,
    ];
    assert!(!reasons.is_empty());
    for reason in reasons {
        let row = DashboardRow { entry: entry(false), state: RowState::Unavailable(reason) };
        assert_eq!(recent_actions(&row).primary, RecentAction::Regrant);
    }
}

fn action_for(kind: AttentionKind) -> AttentionAction {
    match kind {
        AttentionKind::Conflicts => AttentionAction::ResolveConflicts { files: 1 },
        AttentionKind::Changes => AttentionAction::ReviewChanges { files: 1 },
        AttentionKind::Branches => AttentionAction::InspectDetachedHead,
    }
}

fn expected_kind(kind: AttentionKind) -> AttentionActionKind {
    match kind {
        AttentionKind::Conflicts => AttentionActionKind::Conflicts,
        AttentionKind::Changes => AttentionActionKind::Changes,
        AttentionKind::Branches => AttentionActionKind::Branches,
    }
}

#[test]
fn attention_items_dispatch_by_kind_and_stale_items_reopen() {
    let mut checked = 0;
    for kind in ATTENTION_ORDER {
        for stale in [false, true] {
            let item = AttentionItem {
                path: LOCAL.to_owned(),
                action: action_for(kind),
                stale,
                checking: false,
            };
            let expected =
                if stale { AttentionActionKind::ReopenStale } else { expected_kind(kind) };
            assert_eq!(attention_action_kind(&item), expected);
            checked += 1;
        }
    }
    assert!(checked > 0);
    assert_eq!(checked, ATTENTION_ORDER.len() * 2);
}
