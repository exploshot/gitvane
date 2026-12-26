use gitvane_core::remote_stacks::RemoteStackReadout;
use gitvane_core::stack_land::{
    RememberedLanding, StackLandAction, StackLandApproval, StackLandOffer, StackLandPreview,
    StackLandReceipt, StackLandRehearsal, StackLandRequest, StackLandResult, StackLandRun,
    StackLandState, StackLandStop, StackLandWrite,
};
use gitvane_core::stack_panel::StackPanelData;
use gitvane_gpui::model::{
    OpenPullRequest, StackBody, StackModel, StackPlan, StackRefusal, StackSections,
};
use shared_types::provider::{ProviderKind, ProviderRequestState};
use shared_types::{Stack, StackDiscoveryState, StackListing, StackProviderBinding};

use crate::stack_order::{edge, node, stack};

const BOTTOM: &str = "feature/first";
const TOP: &str = "feature/second";
const TRUNK: &str = "main";

fn binding(number: u64, target: &str) -> StackProviderBinding {
    StackProviderBinding {
        provider: ProviderKind::GitHub,
        account_id: "account".to_owned(),
        remote_repository_id: "repository".to_owned(),
        source_repository_id: None,
        change_request_number: number,
        last_seen_head_oid: format!("head-{number}"),
        target_branch: target.to_owned(),
        state: ProviderRequestState::Open,
    }
}

fn bound_stack() -> Stack {
    let mut bottom = node(BOTTOM);
    bottom.provider_binding = Some(binding(11, TRUNK));
    let mut top = node(TOP);
    top.provider_binding = Some(binding(12, BOTTOM));
    stack(vec![bottom, top], vec![edge(BOTTOM, TRUNK), edge(TOP, BOTTOM)])
}

fn model() -> StackModel {
    let selected = bound_stack();
    let mut model = StackModel::default();
    model.set_data(
        StackPanelData {
            listing: StackListing {
                stacks: vec![selected.clone()],
                candidates: Vec::new(),
                rejected: Vec::new(),
                discovery_state: StackDiscoveryState::Available,
            },
            operations: Vec::new(),
            recoverable_operations: Vec::new(),
            latest_operation: None,
            selected: Some(selected),
            summaries: Vec::new(),
            reconciliations: Vec::new(),
            restore_points: Vec::new(),
            remote: RemoteStackReadout::default(),
        },
        0,
    );
    model
}

fn sections(model: &StackModel) -> Box<StackSections> {
    match model.body(0, &[], true, None) {
        StackBody::Sections(sections) => sections,
        other => panic!("expected sections, got {other:?}"),
    }
}

fn request(branch: &str, number: u64, base: &str) -> StackLandRequest {
    StackLandRequest {
        branch_name: branch.to_owned(),
        binding: binding(number, base),
        parent_branch: base.to_owned(),
        fork_oid: "fork".to_owned(),
        source_repository_id: "repository".to_owned(),
        current_base: base.to_owned(),
        native_stack_number: None,
        state: ProviderRequestState::Open,
    }
}

fn preview() -> StackLandPreview {
    let selected = bound_stack();
    StackLandPreview {
        stack_id: selected.id,
        repository_identity: selected.repository_identity,
        remote_name: "origin".to_owned(),
        trunk_branch: TRUNK.to_owned(),
        trunk_tip_oid: "trunk".to_owned(),
        store_revision: None,
        merge_queue: true,
        requests_bottom_to_top: vec![request(BOTTOM, 11, TRUNK), request(TOP, 12, BOTTOM)],
    }
}

fn receipt(bottom: StackLandState, top: StackLandState) -> StackLandReceipt {
    let result = |branch: &str, number, state| StackLandResult {
        branch_name: branch.to_owned(),
        change_request_number: number,
        state,
        unstacked: false,
        retargeted: false,
        queue_position: matches!(state, StackLandState::Queued).then_some(2),
        settling: false,
    };
    StackLandReceipt {
        stack_id: bound_stack().id,
        results_bottom_to_top: vec![result(BOTTOM, 11, bottom), result(TOP, 12, top)],
        cause: None,
        recoverable: true,
        failure: None,
        restack_needed: false,
        trunk_missing: false,
    }
}

fn run(bottom: StackLandState, top: StackLandState) -> StackLandRun {
    let offer = offer();
    StackLandRun {
        receipt: receipt(bottom, top),
        approval: StackLandApproval {
            preview: offer.preview,
            writes: offer.rehearsal.writes,
            queued: None,
        },
        remembered: true,
    }
}

fn offer() -> StackLandOffer {
    StackLandOffer {
        preview: preview(),
        rehearsal: StackLandRehearsal {
            queued: None,
            writes: vec![StackLandWrite {
                branch_name: BOTTOM.to_owned(),
                change_request_number: 11,
                action: StackLandAction::Enqueue,
                later: false,
            }],
            stop: None,
            cause: None,
        },
    }
}

#[test]
fn a_land_preview_is_confirmed_in_a_dialog_and_the_rows_show_the_queue() {
    let mut model = model();
    assert!(sections(&model).can_land);
    model.set_land_offer(offer(), "repository".to_owned());
    let dialog = sections(&model).land_dialog.expect("dialog");
    assert!(dialog.subject.starts_with("repository"));
    assert_eq!(dialog.trunk, TRUNK);
    assert_eq!(dialog.writes.len(), 1);
    let confirmed = model.confirm_land().and_then(Result::ok);
    let stop = confirmed.and_then(|plan| plan.landing_stop()).expect("stop");
    assert!(sections(&model).land_dialog.is_none());
    assert!(sections(&model).can_stop_landing);

    model.set_landed(&stop, run(StackLandState::Queued, StackLandState::Pending));
    let shown = sections(&model);
    assert!(shown.can_stop_landing);
    assert!(!shown.can_continue_land);
    let states: Vec<&str> = shown.table.iter().map(|row| row.sync.label.as_str()).collect();
    assert!(states.contains(&"Queued, place 2"));
    assert!(states.contains(&"Waiting"));
    assert!(matches!(model.land_plan(), Err(StackRefusal::LandingWaiting)));
}

fn waiting_model() -> (StackModel, StackLandStop) {
    let mut model = model();
    model.set_land_offer(offer(), "repository".to_owned());
    let confirmed = model.confirm_land().and_then(Result::ok);
    let stop = confirmed.and_then(|plan| plan.landing_stop()).expect("stop");
    model.set_landed(&stop, run(StackLandState::Queued, StackLandState::Pending));
    (model, stop)
}

fn open(head: &str, updated_at: i64) -> OpenPullRequest {
    OpenPullRequest::Open { head: head.to_owned(), updated_at: Some(updated_at) }
}

#[test]
fn a_landing_goes_on_only_when_the_queued_pull_request_changed() {
    let (mut model, _) = waiting_model();
    assert!(model.landing_step(|_| open("head-11", 1)).is_none());
    assert!(model.landing_step(|_| open("head-11", 1)).is_none());
    let step = model.landing_step(|_| open("head-11", 2));
    assert!(matches!(step, Some(StackPlan::ContinueLanding(..))));
    assert!(model.landing_step(|_| OpenPullRequest::Gone).is_none());
}

#[test]
fn a_queued_layer_missing_from_a_cut_off_list_is_read_by_its_number() {
    let (mut model, _) = waiting_model();
    let step = model.landing_step(|_| OpenPullRequest::Unknown);
    assert!(matches!(step, Some(StackPlan::ReadLayer(_, 11))));
    assert!(model.landing_step(|_| OpenPullRequest::Unreachable).is_none());
    assert!(model.layer_read(12, OpenPullRequest::Gone).is_none());
    assert!(model.layer_read(11, open("head-11", 1)).is_none());
    let step = model.layer_read(11, OpenPullRequest::Gone);
    assert!(matches!(step, Some(StackPlan::ContinueLanding(..))));
}

#[test]
fn a_stopped_landing_is_not_brought_back_by_its_late_run() {
    let (mut model, stop) = waiting_model();
    model.stop_landing();
    assert!(stop.is_stopped());
    model.set_landed(&stop, run(StackLandState::Merged, StackLandState::Queued));
    assert!(!model.awaits_landing());

    model.set_land_offer(offer(), "repository".to_owned());
    let confirmed = model.confirm_land().and_then(Result::ok);
    let next = confirmed.and_then(|plan| plan.landing_stop()).expect("stop");
    model.set_land_offer(offer(), "repository".to_owned());
    assert!(matches!(model.confirm_land(), Some(Err(StackRefusal::LandingWaiting))));
    model.fail_landing(&stop);
    model.set_landed(&stop, run(StackLandState::Merged, StackLandState::Queued));
    assert!(model.awaits_landing());
    assert!(!next.is_stopped());
    assert!(model.stop_landing_of(12));
    assert!(next.is_stopped());
}

#[test]
fn a_remembered_landing_stays_offered_after_discarding_previews_until_it_is_finished() {
    let mut model = model();
    let unwritten =
        StackLandRun { remembered: false, ..run(StackLandState::Stopped, StackLandState::Pending) };
    model.set_landed(&StackLandStop::default(), unwritten);
    assert!(!sections(&model).can_continue_land);
    assert!(!sections(&model).can_forget_landing);
    model.set_landed(
        &StackLandStop::default(),
        run(StackLandState::Uncertain, StackLandState::Pending),
    );
    model.clear_preview();
    assert!(sections(&model).can_continue_land);
    model
        .set_landed(&StackLandStop::default(), run(StackLandState::Merged, StackLandState::Merged));
    assert!(!sections(&model).can_continue_land);
}

#[test]
fn a_late_recall_brings_no_finished_landing_back_and_stop_keeps_forget() {
    let late = RememberedLanding {
        stack_id: bound_stack().id,
        state: Ok(receipt(StackLandState::Queued, StackLandState::Pending)),
    };
    let mut finished = model();
    finished
        .set_landed(&StackLandStop::default(), run(StackLandState::Merged, StackLandState::Merged));
    assert!(finished.set_recalled(vec![late]).is_empty());
    assert!(!sections(&finished).can_continue_land);
    assert!(!sections(&finished).can_forget_landing);

    let (mut stopped, _) = waiting_model();
    stopped.stop_landing();
    assert!(sections(&stopped).can_forget_landing);
    assert!(matches!(stopped.forget_landing(), Some(StackPlan::ForgetLanding(_))));
    assert!(!sections(&stopped).can_continue_land);
    assert!(!sections(&stopped).can_forget_landing);
}

#[test]
fn a_failed_confirm_lets_the_record_on_disk_say_whether_forget_is_offered() {
    let mut model = model();
    model
        .set_landed(&StackLandStop::default(), run(StackLandState::Merged, StackLandState::Merged));
    model.set_land_offer(offer(), "repository".to_owned());
    let confirmed = model.confirm_land().and_then(Result::ok);
    let stop = confirmed.and_then(|plan| plan.landing_stop()).expect("stop");
    assert!(model.fail_landing(&stop));
    assert!(!model.fail_landing(&stop));
    assert!(!sections(&model).can_forget_landing);

    let written = RememberedLanding {
        stack_id: bound_stack().id,
        state: Ok(receipt(StackLandState::NotMerged, StackLandState::Pending)),
    };
    assert_eq!(model.set_recalled(vec![written]).len(), 1);
    assert!(sections(&model).can_forget_landing);
    assert!(sections(&model).can_continue_land);
}

#[test]
fn a_stopped_confirm_that_then_fails_still_reads_the_record() {
    let mut model = model();
    model
        .set_landed(&StackLandStop::default(), run(StackLandState::Merged, StackLandState::Merged));
    model.set_land_offer(offer(), "repository".to_owned());
    let confirmed = model.confirm_land().and_then(Result::ok);
    let stop = confirmed.and_then(|plan| plan.landing_stop()).expect("stop");
    model.stop_landing();
    assert!(model.fail_landing(&stop));
    let written = RememberedLanding {
        stack_id: bound_stack().id,
        state: Ok(receipt(StackLandState::NotMerged, StackLandState::Pending)),
    };
    assert_eq!(model.set_recalled(vec![written]).len(), 1);
    assert!(sections(&model).can_forget_landing);
}
