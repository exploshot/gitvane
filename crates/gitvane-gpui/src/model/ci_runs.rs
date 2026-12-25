use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use gitvane_core::ci_runs::{CiPlan, CiRunRead, CiSession, CiWorkflows};
use providers::transport::conditional::ConditionalFetch;
use shared_types::ci_runs::{
    CiAction, CiInput, CiInputKind, CiJob, CiRun, CiRunDetail, CiRunFilter, CiRunPage, CiRunState,
    CiWorkflow,
};
use workspace_runtime::ci_workflow::job_columns;

use crate::model::{Rect, Scene, SceneEdge};
use crate::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum CiListPhase {
    #[default]
    Idle,
    Loading,
    Loaded,
    Unlinked,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CiViewAction {
    Reload,
    ApplyFilter,
    ClearFilter,
    EditBranch(String),
    EditWorkflow(String),
    EditCommit(String),
    FilterState(Option<CiRunState>),
    LoadMore,
    Select(String),
    CloseRun,
    ShowCommit(String),
    OpenUrl(String),
    PickJob(String),
    OpenLog(String),
    Ask(CiAction),
    Confirm,
    Dismiss,
    OpenStart,
    EditReference(String),
    LoadWorkflows,
    ChooseWorkflow(usize),
    SetInput(String, String),
    SubmitStart,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct CiSelection {
    pub id: String,
    pub detail: Option<CiRunDetail>,
    pub plan: Option<CiPlan>,
    pub validator: Option<String>,
    pub scene: Scene,
    pub job: Option<String>,
    pub gone: bool,
}

impl CiSelection {
    pub fn picked_job(&self) -> Option<&CiJob> {
        let id = self.job.as_deref()?;
        self.detail.as_ref()?.jobs.iter().find(|job| job.id == id)
    }

    pub fn finished(&self) -> bool {
        self.detail.as_ref().is_some_and(|detail| detail.run.state.finished())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CiStartForm {
    pub reference: String,
    pub listed: Option<CiWorkflows>,
    pub chosen: Option<usize>,
    pub values: BTreeMap<String, String>,
    pub loading: bool,
}

impl CiStartForm {
    pub fn workflow(&self) -> Option<&CiWorkflow> {
        self.listed.as_ref()?.workflows.get(self.chosen?)
    }

    pub fn value(&self, input: &CiInput) -> String {
        match (self.values.get(&input.name), &input.default) {
            (Some(value), _) => value.clone(),
            (None, Some(default)) => default.clone(),
            (None, None) => String::new(),
        }
    }

    pub fn complete(&self) -> bool {
        self.workflow().is_some_and(|workflow| {
            workflow.inputs.iter().all(|input| {
                let value = self.value(input);
                let chosen = match &input.kind {
                    CiInputKind::Choice(choices) => value.is_empty() || choices.contains(&value),
                    CiInputKind::Text | CiInputKind::Boolean => true,
                };
                chosen && (!input.required || !value.is_empty())
            })
        })
    }

    pub fn start_values(&self) -> BTreeMap<String, String> {
        let Some(workflow) = self.workflow() else {
            return BTreeMap::new();
        };
        workflow
            .inputs
            .iter()
            .filter(|input| self.values.contains_key(&input.name))
            .map(|input| (input.name.clone(), self.value(input)))
            .collect()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CiDialog {
    Confirm(CiAction),
    Start(CiStartForm),
    ConfirmStart(CiStartForm),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CiFilterDraft {
    pub branch: String,
    pub workflow: String,
    pub commit: String,
    pub state: Option<CiRunState>,
}

impl CiFilterDraft {
    pub fn filter(&self) -> CiRunFilter {
        CiRunFilter {
            branch: present(&self.branch),
            workflow: present(&self.workflow),
            commit: present(&self.commit),
            state: self.state,
        }
    }
}

#[derive(Default)]
pub struct CiRunsModel {
    pub session: Option<Arc<CiSession>>,
    pub draft: CiFilterDraft,
    pub applied: CiRunFilter,
    pub runs: Vec<CiRun>,
    pub next_page: Option<u32>,
    pub validator: Option<String>,
    pub phase: CiListPhase,
    pub selected: Option<CiSelection>,
    pub dialog: Option<CiDialog>,
    pub sending: bool,
    generation: u64,
}

fn present(value: &str) -> Option<String> {
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_owned())
}

impl CiRunsModel {
    pub fn generation(&self) -> u64 {
        self.generation
    }

    pub fn apply_filter(&mut self) {
        self.applied = self.draft.filter();
        self.restart();
    }

    pub fn restart(&mut self) {
        self.generation += 1;
        self.runs.clear();
        self.next_page = None;
        self.validator = None;
        self.selected = None;
        self.phase = CiListPhase::Loading;
    }

    pub fn disconnect(&mut self) {
        self.restart();
        self.session = None;
        self.dialog = None;
        self.sending = false;
        self.phase = CiListPhase::Idle;
    }

    pub fn apply_page(
        &mut self,
        generation: u64,
        page: u32,
        fetched: ConditionalFetch<CiRunPage>,
    ) -> bool {
        if generation != self.generation {
            return false;
        }
        self.phase = CiListPhase::Loaded;
        let ConditionalFetch::Fresh { value, validator, .. } = fetched else {
            return true;
        };
        if page == 1 {
            self.validator = validator;
            let fresh: HashSet<&str> = value.runs.iter().map(|run| run.id.as_str()).collect();
            let older: Vec<CiRun> = if self.runs.len() > value.runs.len() {
                self.runs
                    .iter()
                    .skip(value.runs.len())
                    .filter(|run| !fresh.contains(run.id.as_str()))
                    .cloned()
                    .collect()
            } else {
                self.next_page = value.next_page;
                Vec::new()
            };
            self.runs = value.runs;
            self.runs.extend(older);
        } else {
            self.next_page = value.next_page;
            let known: HashSet<String> = self.runs.iter().map(|run| run.id.clone()).collect();
            self.runs.extend(value.runs.into_iter().filter(|run| !known.contains(&run.id)));
        }
        true
    }

    pub fn fail_page(&mut self, generation: u64) -> bool {
        let current = generation == self.generation;
        if current && self.runs.is_empty() {
            self.phase = CiListPhase::Failed;
        }
        current
    }

    pub fn select(&mut self, id: String) {
        self.selected = Some(CiSelection { id, ..CiSelection::default() });
    }

    pub fn apply_run(&mut self, generation: u64, id: &str, read: CiRunRead) -> bool {
        if generation != self.generation {
            return false;
        }
        let Some(selected) = self.selected.as_mut().filter(|selected| selected.id == id) else {
            return false;
        };
        match read {
            CiRunRead::Unchanged => {}
            CiRunRead::Gone => {
                selected.gone = true;
                selected.detail = None;
                selected.job = None;
                selected.scene = Scene::default();
                self.runs.retain(|run| run.id != id);
                self.validator = None;
            }
            CiRunRead::Fresh { detail, plan, validator } => {
                if let Some(listed) = self.runs.iter_mut().find(|run| run.id == id) {
                    listed.state = detail.run.state;
                    listed.finished_at = detail.run.finished_at;
                }
                selected.scene = job_scene(&detail.jobs);
                selected.validator = validator;
                selected.plan = Some(plan);
                selected.detail = Some(detail);
                selected.gone = false;
            }
        }
        true
    }

    pub fn active(&self) -> bool {
        self.runs.iter().any(|run| run.state.active())
    }
}

pub fn job_scene(jobs: &[CiJob]) -> Scene {
    let columns = job_columns(jobs);
    let mut nodes = vec![Rect::default(); jobs.len()];
    for (column, members) in columns.iter().enumerate() {
        for (row, slot) in members.iter().enumerate() {
            if let Some(node) = nodes.get_mut(*slot) {
                *node = Rect::new(
                    column as f32 * (theme::CI_JOB_WIDTH_PX + theme::CI_JOB_GAP_X_PX),
                    row as f32 * (theme::CI_JOB_HEIGHT_PX + theme::CI_JOB_GAP_Y_PX),
                    theme::CI_JOB_WIDTH_PX,
                    theme::CI_JOB_HEIGHT_PX,
                );
            }
        }
    }
    let slots: BTreeMap<&str, usize> =
        jobs.iter().enumerate().map(|(slot, job)| (job.id.as_str(), slot)).collect();
    let edges = jobs
        .iter()
        .enumerate()
        .flat_map(|(to, job)| {
            job.needs.iter().filter_map(|need| slots.get(need.as_str())).map(move |from| {
                SceneEdge {
                    from: *from,
                    to,
                    dash: None,
                    label: None,
                    pinned: None,
                    lit: false,
                    directed: true,
                }
            })
        })
        .collect();
    Scene::new((0..jobs.len()).collect(), nodes, edges, Vec::new())
}
