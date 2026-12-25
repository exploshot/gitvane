use gitvane_core::ci_runs::{CiRunRead, ci_action_support};
use gitvane_gpui::model::{CiRunsModel, job_scene};
use providers::contract::identity::ProviderKind;
use shared_types::ci_runs::{CiAction, CiBlocked, CiJob, CiRunState};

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
fn a_run_deleted_while_open_is_marked_gone() {
    let mut model = CiRunsModel::default();
    model.select("7".to_owned());
    assert!(model.apply_run(model.generation(), "7", CiRunRead::Gone));
    let selected = model.selected.as_ref().unwrap();
    assert!(selected.gone && selected.detail.is_none());
}

#[test]
fn an_account_without_rights_sees_the_actions_blocked() {
    let support = ci_action_support(ProviderKind::GitHub, true, false);
    assert_eq!(support.blocked(CiAction::Start), Some(CiBlocked::NoWriteAccess));
    assert_eq!(support.blocked(CiAction::Cancel), Some(CiBlocked::NoWriteAccess));
    let read_only = ci_action_support(ProviderKind::GitHub, false, true);
    assert_eq!(read_only.blocked(CiAction::Start), Some(CiBlocked::ReadOnlySignIn));
    let forgejo = ci_action_support(ProviderKind::Forgejo, true, true);
    assert_eq!(forgejo.blocked(CiAction::RerunAll), Some(CiBlocked::Provider));
    assert_eq!(forgejo.blocked(CiAction::Start), None);
}
