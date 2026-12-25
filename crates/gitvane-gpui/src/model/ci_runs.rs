use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use gitvane_core::ci_runs::{CiPlan, CiRunRead, CiSession, CiWorkflows};
use providers::transport::conditional::ConditionalFetch;
use shared_types::ci_runs::{
    CiAction, CiInput, CiInputKind, CiJob, CiRun, CiRunDetail, CiRunFilter, CiRunPage,
    CiRunSnapshot, CiRunState, CiStep, CiWorkflow,
};
use workspace_runtime::ci_workflow::job_columns;

use crate::copy;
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
    pub snapshot: Option<Box<CiRunSnapshot>>,
    pub plan: Option<CiPlan>,
    pub scene: Scene,
    pub job: Option<String>,
    pub gone: bool,
    pub awaiting: Option<CiAwait>,
    pub steps: Option<(String, Vec<CiStep>)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CiAwait {
    was: (CiRunState, Option<u32>),
    polls: u32,
}

impl CiSelection {
    pub fn detail(&self) -> Option<&CiRunDetail> {
        self.snapshot.as_ref().map(|snapshot| &snapshot.detail)
    }

    pub fn job_by_id(&self, id: &str) -> Option<&CiJob> {
        self.detail()?.jobs.iter().find(|job| job.id == id)
    }

    pub fn picked_job(&self) -> Option<&CiJob> {
        self.job_by_id(self.job.as_deref()?)
    }

    pub fn steps_of<'a>(&'a self, job: &'a CiJob) -> &'a [CiStep] {
        match &self.steps {
            Some((id, steps)) if *id == job.id && job.steps.is_empty() => steps,
            _ => &job.steps,
        }
    }

    pub fn take_poll(&mut self) -> bool {
        let due = self.needs_poll();
        self.awaiting = self.awaiting.and_then(|awaiting| {
            awaiting.polls.checked_sub(1).map(|polls| CiAwait { polls, ..awaiting })
        });
        due
    }

    pub fn needs_poll(&self) -> bool {
        let finished = self.detail().is_some_and(|detail| detail.run.state.finished());
        !self.gone && (!finished || self.awaiting.is_some())
    }

    pub fn await_change(&mut self) {
        self.awaiting = self.detail().map(|detail| CiAwait {
            was: (detail.run.state, detail.run.attempt),
            polls: theme::CI_AWAIT_POLLS,
        });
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
                    CiInputKind::Text
                    | CiInputKind::Boolean
                    | CiInputKind::Number
                    | CiInputKind::Array => true,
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
pub struct CiConfirm {
    pub action: CiAction,
    pub run: CiRun,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CiDialog {
    Confirm(Box<CiConfirm>),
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
    pub list_failing: bool,
    pub run_failing: bool,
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

    pub fn empty_lines(&self) -> (&'static str, Option<&'static str>) {
        match self.phase {
            CiListPhase::Unlinked => (copy::CI_UNLINKED, Some(copy::CI_UNLINKED_DETAIL)),
            CiListPhase::Loading | CiListPhase::Idle => (copy::CI_LOADING, None),
            CiListPhase::Loaded => (copy::CI_RUNS_NO_MATCH, None),
            CiListPhase::Failed => (copy::CI_LOAD_FAILED, Some(copy::CI_LOAD_FAILED_DETAIL)),
        }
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
        self.list_failing = false;
        self.run_failing = false;
        self.phase = CiListPhase::Idle;
    }

    pub fn apply_page(
        &mut self,
        generation: u64,
        page: u32,
        quiet: bool,
        fetched: ConditionalFetch<CiRunPage>,
    ) -> bool {
        if generation != self.generation {
            return false;
        }
        self.phase = CiListPhase::Loaded;
        self.list_failing = false;
        let ConditionalFetch::Fresh { value, validator, .. } = fetched else {
            return true;
        };
        if page > 1 {
            self.next_page = value.next_page;
            let known: HashSet<String> = self.runs.iter().map(|run| run.id.clone()).collect();
            self.runs.extend(value.runs.into_iter().filter(|run| !known.contains(&run.id)));
            return true;
        }
        self.validator = validator;
        let oldest = value.runs.last().filter(|_| quiet && value.next_page.is_some());
        let older: Vec<CiRun> = match oldest {
            Some(oldest) => self
                .runs
                .iter()
                .filter(|run| run_order(&run.id) < run_order(&oldest.id))
                .cloned()
                .collect(),
            None => Vec::new(),
        };
        if older.is_empty() {
            self.next_page = value.next_page;
        }
        self.runs = value.runs;
        self.runs.extend(older);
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
        self.run_failing = false;
        match read {
            CiRunRead::Unchanged => {}
            CiRunRead::Gone => {
                selected.gone = true;
                selected.snapshot = None;
                selected.job = None;
                selected.awaiting = None;
                selected.scene = Scene::default();
                self.runs.retain(|run| run.id != id);
                self.validator = None;
                if matches!(&self.dialog, Some(CiDialog::Confirm(confirm)) if confirm.run.id == id)
                {
                    self.dialog = None;
                }
            }
            CiRunRead::Fresh { snapshot, plan } => {
                let run = &snapshot.detail.run;
                if let Some(listed) = self.runs.iter_mut().find(|listed| listed.id == id) {
                    listed.state = run.state;
                    listed.finished_at = run.finished_at;
                }
                if selected.awaiting.is_some_and(|a| a.was != (run.state, run.attempt)) {
                    selected.awaiting = None;
                }
                selected.scene = job_scene(&snapshot.detail.jobs);
                selected.plan = Some(plan);
                selected.snapshot = Some(snapshot);
                selected.gone = false;
            }
        }
        true
    }
}

fn run_order(id: &str) -> (usize, &str) {
    (id.len(), id)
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
