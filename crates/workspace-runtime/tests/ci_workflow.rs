use std::collections::BTreeMap;

use shared_types::ci_runs::{CiInputKind, CiJob, CiRunState};
use workspace_runtime::ci_workflow::{
    checked_values, job_columns, link_needs, parse_pipeline_inputs, parse_workflow,
};

const WORKFLOW: &str = "name: CI
on:
  workflow_dispatch:
    inputs:
      level:
        type: choice
        options: [low, high]
        required: true
      dry:
        type: boolean
        default: false
jobs:
  build:
    runs-on: any
  unit:
    needs: build
    strategy:
      matrix:
        shard: [1, 2]
  publish:
    needs: [build, unit]
";

fn job(id: usize, name: String) -> CiJob {
    CiJob {
        id: id.to_string(),
        name,
        stage: None,
        state: CiRunState::Success,
        started_at: None,
        finished_at: None,
        web_url: None,
        needs: Vec::new(),
        steps: Vec::new(),
        has_log: true,
    }
}

#[test]
fn a_matrix_of_sixty_jobs_sits_between_its_dependencies() {
    let parsed = parse_workflow(WORKFLOW).unwrap();
    assert_eq!(parsed.jobs.len(), 3);
    let mut jobs = vec![job(0, "build".into())];
    jobs.extend((1..=60).map(|id| job(id, format!("unit ({id})"))));
    jobs.push(job(61, "publish".into()));
    link_needs(&mut jobs, &parsed.jobs);
    assert_eq!(jobs[1].needs, vec!["0".to_owned()]);
    assert_eq!(jobs[61].needs.len(), 61);
    let columns = job_columns(&jobs);
    assert_eq!(columns.iter().map(Vec::len).collect::<Vec<_>>(), vec![1, 60, 1]);
}

#[test]
fn start_values_are_checked_against_the_declared_inputs() {
    let inputs = parse_workflow(WORKFLOW).unwrap().dispatch.unwrap();
    assert_eq!(inputs.len(), 2);
    let values = |pairs: &[(&str, &str)]| -> BTreeMap<String, String> {
        pairs.iter().map(|(k, v)| ((*k).to_owned(), (*v).to_owned())).collect()
    };
    assert!(checked_values(&inputs, &values(&[("level", "low"), ("dry", "true")])).is_ok());
    assert!(checked_values(&inputs, &values(&[])).is_err());
    assert!(checked_values(&inputs, &values(&[("level", "other")])).is_err());
    assert!(checked_values(&inputs, &values(&[("level", "low"), ("dry", "yes")])).is_err());
    assert!(checked_values(&inputs, &values(&[("level", "low"), ("extra", "1")])).is_err());
}

#[test]
fn a_workflow_without_a_manual_start_offers_none() {
    let parsed = parse_workflow("on: [push]\njobs: {}\n").unwrap();
    assert_eq!(parsed.dispatch, None);
}

#[test]
fn pipeline_inputs_come_from_the_spec_and_described_variables() {
    let inputs = parse_pipeline_inputs(
        "spec:\n  inputs:\n    target:\n      default: a\n---\nvariables:\n  SHOWN:\n    \
         value: x\n    description: shown\n  HIDDEN: y\n",
    )
    .unwrap();
    assert_eq!(inputs.len(), 2);
    assert!(!inputs[0].variable && inputs[1].variable);
    assert_eq!(inputs[1].kind, CiInputKind::Text);
}
