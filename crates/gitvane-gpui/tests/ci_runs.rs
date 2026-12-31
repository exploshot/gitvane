use gitvane_core::ci_runs::{CiRunRead, ci_action_support};
use gitvane_gpui::copy;
use gitvane_gpui::model::{CiConfirm, CiDialog, CiRunsModel, job_scene};
use providers::contract::identity::ProviderKind;
use providers::transport::conditional::ConditionalFetch;
use shared_types::ci_runs::{
    CiAction, CiBlocked, CiJob, CiRun, CiRunDetail, CiRunPage, CiRunState,
};

fn job(id: usize, needs: Vec<String>) -> CiJob {
    CiJob {
        id: id.to_string(),
        name: format!("unit ({id})"),
        stage: None,
        state: CiRunState::Success,
        started_at: None,
        finished_at: None,
        web_url: None,
        needs,
        steps: Vec::new(),
        has_log: true,
    }
}

#[test]
fn a_graph_of_sixty_jobs_places_every_job_once() {
    let mut jobs = vec![job(0, Vec::new())];
    jobs.extend((1..60).map(|id| job(id, vec!["0".to_owned()])));
    let scene = job_scene(&jobs);
    assert_eq!(scene.nodes.len(), 60);
    assert_eq!(scene.edges.len(), 59);
    let mut places: Vec<(i64, i64)> =
        scene.nodes.iter().map(|node| (node.x as i64, node.y as i64)).collect();
    places.sort_unstable();
    places.dedup();
    assert_eq!(places.len(), 60);
}

#[test]
fn a_failed_load_is_not_shown_as_an_empty_result() {
    let mut model = CiRunsModel::default();
    assert!(model.fail_page(model.generation()));
    assert_eq!(model.empty_lines().0, copy::CI_LOAD_FAILED.as_str());
}

#[test]
fn a_run_deleted_while_open_is_marked_gone() {
    let mut model = CiRunsModel::default();
    model.select("7".to_owned());
    assert!(model.apply_run(model.generation(), "7", CiRunRead::Gone));
    let selected = model.selected.as_ref().unwrap();
    assert!(selected.gone && selected.detail().is_none());
}

fn run(id: usize) -> CiRun {
    CiRun {
        id: id.to_string(),
        name: "CI".to_owned(),
        title: None,
        number: None,
        ref_name: Some("main".to_owned()),
        head_oid: "a".repeat(40),
        actor: None,
        state: CiRunState::Running,
        started_at: None,
        finished_at: None,
        web_url: None,
        attempt: None,
        workflow_path: None,
    }
}

fn page(ids: impl Iterator<Item = usize>, next_page: Option<u32>) -> ConditionalFetch<CiRunPage> {
    let value = CiRunPage { runs: ids.map(run).collect(), next_page };
    ConditionalFetch::Fresh { value, validator: None, server_at: None }
}

#[test]
fn a_quiet_refresh_keeps_older_runs_and_drops_deleted_ones() {
    let mut model = CiRunsModel::default();
    let generation = model.generation();
    for number in 0..20usize {
        let newest = 2000 - number * 50;
        let next = (number < 19).then(|| number as u32 + 2);
        let ids = (newest - 49..=newest).rev();
        assert!(model.apply_page(generation, number as u32 + 1, false, page(ids, next)));
    }
    assert_eq!(model.runs.len(), 1000);
    let ids = (1952..=2001).rev().filter(|id| *id != 1990);
    model.apply_page(generation, 1, true, page(ids, Some(2)));
    assert_eq!(model.runs.len(), 1000);
    assert!(model.runs.iter().all(|run| run.id != "1990"));
    assert!(model.runs.iter().any(|run| run.id == "1951"));
}

#[test]
fn a_run_deleted_under_its_confirmation_closes_it() {
    let mut model = CiRunsModel::default();
    model.select("7".to_owned());
    let confirm = CiConfirm { action: CiAction::Cancel, run: run(7) };
    model.dialog = Some(CiDialog::Confirm(Box::new(confirm)));
    assert!(model.apply_run(model.generation(), "7", CiRunRead::Gone));
    assert!(model.dialog.is_none());
}

#[test]
fn an_account_without_rights_sees_the_actions_blocked() {
    let support = ci_action_support(ProviderKind::GitHub, true, false);
    assert_eq!(support.blocked(CiAction::Start), Some(CiBlocked::NoWriteAccess));
    assert_eq!(support.blocked(CiAction::Cancel), Some(CiBlocked::NoWriteAccess));
    let read_only = ci_action_support(ProviderKind::GitHub, false, true);
    assert_eq!(read_only.blocked(CiAction::Start), Some(CiBlocked::ReadOnlySignIn));
    let forgejo = ci_action_support(ProviderKind::Forgejo, true, true);
    assert_eq!(forgejo.blocked(CiAction::RerunFailed), Some(CiBlocked::Provider));
    assert_eq!(forgejo.blocked(CiAction::RerunAll), None);
    assert_eq!(forgejo.blocked(CiAction::Start), None);
}

#[test]
fn stored_runs_stay_readable_and_a_finished_one_needs_no_request() {
    let mut model = CiRunsModel::default();
    let generation = model.generation();
    let finished = CiRun { state: CiRunState::Success, ..run(7) };
    let listed = CiRunPage { runs: vec![finished.clone()], next_page: None };
    model.apply_stored_page(generation, listed, 0);
    model.fail_connect(generation);
    model.require_sign_in(generation);
    model.select("7".to_owned());
    let detail = CiRunDetail {
        run: finished,
        jobs: vec![job(1, Vec::new())],
        jobs_offered: true,
        problem: None,
    };
    model.apply_stored_run(generation, detail, 0);

    assert_eq!(model.runs.len(), 1);
    assert!(model.settled());
    let notice = model.stored_notice(3_600).expect("stored notice");
    assert_eq!(notice, "Sign in again · Stored copy from 1h ago");
}
