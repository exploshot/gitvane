use std::path::Path;
use std::time::SystemTime;

use shared_types::RepositoryStatus;
use shared_types::recent_repositories::{RecentRemoteRepository, RecentRepositoryEntry};
use workspace_runtime::dashboard::{
    ATTENTION_ORDER, AccessFailure, AttentionAction, AttentionItem, AttentionKind, BranchState,
    DashboardFailure, DashboardRow, RepositoryReport, RowPhase, RowState, StaleCause,
    UnavailableReason,
};
use workspace_runtime::dashboard_actions::{
    AttentionActionKind, RecentAction, attention_action_kind, is_current, recent_actions,
};

const LOCAL: &str = "/work/local";
const REMOTE: &str = "ssh://builder.test/srv/remote";
const REMOTES: [bool; 2] = [false, true];
const FAILURE_CODE: &str = "test_failure";

fn chain<T: PartialEq + std::fmt::Debug>(next: impl Fn(Option<&T>) -> Option<T>) -> Vec<T> {
    let mut population: Vec<T> = Vec::new();
    while let Some(item) = next(population.last()) {
        assert!(!population.contains(&item), "chain revisits {item:?}");
        population.push(item);
    }
    population
}

fn next_phase(phase: Option<&RowPhase>) -> Option<RowPhase> {
    match phase {
        None => Some(RowPhase::Loading),
        Some(RowPhase::Loading) => Some(RowPhase::Ready),
        Some(RowPhase::Ready) => Some(RowPhase::Stale),
        Some(RowPhase::Stale) => Some(RowPhase::Unavailable),
        Some(RowPhase::Unavailable) => Some(RowPhase::RemoteClosed),
        Some(RowPhase::RemoteClosed | RowPhase::RemoteLive) => None,
    }
}

fn failure() -> DashboardFailure {
    DashboardFailure { code: FAILURE_CODE, detail: FAILURE_CODE.to_owned() }
}

fn next_reason(reason: Option<&UnavailableReason>) -> Option<UnavailableReason> {
    match reason {
        None => Some(UnavailableReason::Missing),
        Some(UnavailableReason::Missing) => Some(UnavailableReason::InvalidRepository),
        Some(UnavailableReason::InvalidRepository) => Some(UnavailableReason::PermissionDenied),
        Some(UnavailableReason::PermissionDenied) => Some(UnavailableReason::IdentityChanged),
        Some(UnavailableReason::IdentityChanged) => Some(UnavailableReason::RemoteSessionExpired),
        Some(UnavailableReason::RemoteSessionExpired) => {
            Some(UnavailableReason::RemoteHostUnreachable)
        }
        Some(UnavailableReason::RemoteHostUnreachable) => Some(UnavailableReason::AccessNeeded),
        Some(UnavailableReason::AccessNeeded) => Some(UnavailableReason::RestoreFailed(failure())),
        Some(UnavailableReason::RestoreFailed(_)) => Some(UnavailableReason::RestoreTimedOut),
        Some(UnavailableReason::RestoreTimedOut) => {
            Some(UnavailableReason::AccessUnavailable(AccessFailure::GrantsUnreadable))
        }
        Some(UnavailableReason::AccessUnavailable(AccessFailure::GrantsUnreadable)) => {
            Some(UnavailableReason::AccessUnavailable(AccessFailure::GrantList(failure())))
        }
        Some(UnavailableReason::AccessUnavailable(AccessFailure::GrantList(_))) => {
            Some(UnavailableReason::AccessUnavailable(AccessFailure::Probe(failure())))
        }
        Some(UnavailableReason::AccessUnavailable(AccessFailure::Probe(_))) => {
            Some(UnavailableReason::StatusUnavailable(failure()))
        }
        Some(UnavailableReason::StatusUnavailable(_)) => Some(UnavailableReason::NotChecked),
        Some(UnavailableReason::NotChecked) => None,
    }
}

fn next_kind(kind: Option<&AttentionKind>) -> Option<AttentionKind> {
    match kind {
        None => Some(AttentionKind::Conflicts),
        Some(AttentionKind::Conflicts) => Some(AttentionKind::Changes),
        Some(AttentionKind::Changes) => Some(AttentionKind::Branches),
        Some(AttentionKind::Branches) => Some(AttentionKind::Unavailable),
        Some(AttentionKind::Unavailable) => None,
    }
}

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
            live_endpoint: None,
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
        RowPhase::RemoteLive => RowState::RemoteLive,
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
    let phases = chain(next_phase);
    assert!(!phases.is_empty());
    let mut checked = 0;
    for &phase in &phases {
        for remote in REMOTES {
            let row = DashboardRow { entry: entry(remote), state: state_for(phase) };
            assert_eq!(row.state.phase(), phase);
            let actions = recent_actions(&row, None);
            assert_eq!(actions.primary, expected_primary(remote, phase), "{phase:?} {remote}");
            assert!(!actions.current);
            assert_eq!(actions.secondary, [RecentAction::Remove]);
            let all: Vec<RecentAction> = actions.all().collect();
            assert_eq!(all, vec![actions.primary, RecentAction::Remove]);
            checked += 1;
        }
    }
    assert_eq!(checked, phases.len() * REMOTES.len());
}

#[test]
fn every_unavailable_reason_offers_regrant_locally_and_reopen_remotely() {
    let reasons = chain(next_reason);
    assert!(!reasons.is_empty());
    let mut checked = 0;
    for reason in &reasons {
        for remote in REMOTES {
            let state = RowState::Unavailable(reason.clone());
            let row = DashboardRow { entry: entry(remote), state };
            let expected = expected_primary(remote, RowPhase::Unavailable);
            assert_eq!(recent_actions(&row, None).primary, expected, "{reason:?} {remote}");
            checked += 1;
        }
    }
    assert_eq!(checked, reasons.len() * REMOTES.len());
}

#[test]
fn only_the_active_local_available_repository_is_current_and_resumes() {
    let phases = chain(next_phase);
    assert!(!phases.is_empty());
    let mut current = 0;
    let mut checked = 0;
    for &phase in &phases {
        for remote in REMOTES {
            let row = DashboardRow { entry: entry(remote), state: state_for(phase) };
            let active = Some(Path::new(row.path()));
            let actions = recent_actions(&row, active);
            let expected = !remote && phase != RowPhase::Unavailable;
            assert_eq!(is_current(&row, active), expected, "{phase:?} {remote}");
            assert_eq!(actions.current, expected, "{phase:?} {remote}");
            let primary =
                if expected { RecentAction::Resume } else { expected_primary(remote, phase) };
            assert_eq!(actions.primary, primary, "{phase:?} {remote}");
            assert_eq!(actions.secondary, [RecentAction::Remove]);
            current += usize::from(expected);
            checked += 1;
        }
    }
    assert_eq!(checked, phases.len() * REMOTES.len());
    assert!(current > 0 && current < checked);
}

#[test]
fn another_or_no_active_repository_leaves_every_row_not_current() {
    let phases = chain(next_phase);
    assert!(!phases.is_empty());
    for &phase in &phases {
        for remote in REMOTES {
            let row = DashboardRow { entry: entry(remote), state: state_for(phase) };
            for active in [None, Some(Path::new("/work/elsewhere"))] {
                let actions = recent_actions(&row, active);
                assert!(!is_current(&row, active));
                assert!(!actions.current);
                assert_eq!(actions.primary, expected_primary(remote, phase));
            }
        }
    }
}

fn action_for(kind: AttentionKind) -> AttentionAction {
    match kind {
        AttentionKind::Conflicts => AttentionAction::ResolveConflicts { files: 1 },
        AttentionKind::Changes => AttentionAction::ReviewChanges { files: 1 },
        AttentionKind::Branches => AttentionAction::InspectDetachedHead,
        AttentionKind::Unavailable => {
            AttentionAction::ReopenUnavailable(UnavailableReason::Missing)
        }
    }
}

fn expected_kind(kind: AttentionKind) -> AttentionActionKind {
    match kind {
        AttentionKind::Conflicts => AttentionActionKind::Conflicts,
        AttentionKind::Changes => AttentionActionKind::Changes,
        AttentionKind::Branches => AttentionActionKind::Branches,
        AttentionKind::Unavailable => AttentionActionKind::Reopen,
    }
}

#[test]
fn attention_items_dispatch_by_kind_and_stale_items_reopen() {
    let kinds = chain(next_kind);
    assert!(!kinds.is_empty());
    let mut ordered = ATTENTION_ORDER.to_vec();
    ordered.sort();
    let mut every = kinds.clone();
    every.sort();
    assert_eq!(ordered, every);
    let stale_states = [false, true];
    let mut checked = 0;
    for &kind in &kinds {
        for stale in stale_states {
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
    assert_eq!(checked, kinds.len() * stale_states.len());
}
