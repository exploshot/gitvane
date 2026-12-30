use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use shared_errors::{Error, FlowRejection, Result};
use shared_types::flow::{
    FlowDefinition, FlowEdge, FlowExecution, FlowNode, FlowNodeType, FlowPackage, FlowRecord,
    FlowSimulation, FlowSummary,
};
use workspace_runtime::agent_runs::IsolationPreflight;
use workspace_runtime::flow_edit::FlowChange;
use workspace_runtime::flows::{FlowNodeProblem, node_problems};
use workspace_runtime::{flow_edit, flows};

use super::flow_edits::ReleaseField;
use super::flow_edits::{self, FlowStepper};
use super::flow_panes::FlowPanes;
use super::flow_runs::{DecisionGate, DecisionRequest, FlowRunsModel, FlowTab, RunFilter};
use super::flow_simulation::FlowSimulationModel;
use super::flow_workspace::{FlowRunForm, RepositoryChoice, RunDraft, RunField};
use super::node_canvas::Point2;
use super::release_start::{ReleaseAsk, ReleaseStartAction, ReleaseStartModel, ReleaseSubject};
use super::run_account::RunAccount;
use crate::copy;
use shared_types::BranchRef;
use shared_types::release_flow::ReleasePreview;

const FLOW_HISTORY_LIMIT: usize = 100;

pub struct CanvasView<'a> {
    pub key: &'a str,
    pub definition: &'a FlowDefinition,
    pub execution: Option<&'a FlowExecution>,
    pub simulation: Option<&'a FlowSimulation>,
    pub read_only: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum IsolationGate {
    Checking,
    Checked(IsolationPreflight),
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlowField {
    Search,
    NewName,
    ImportText,
    Run(RunField),
    NodeLabel,
    NodeRole,
    Release(ReleaseField),
    ReleaseTag,
    Yaml,
}

impl FlowField {
    pub fn multiline(self) -> bool {
        matches!(self, Self::ImportText | Self::Yaml | Self::Run(RunField::Brief | RunField::Plan))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlowWindow {
    AddStep,
    Settings,
    Limits,
    Connect(&'static str),
    NewFlow,
    Import,
    Text(u32),
    EditText,
    Details,
    Discard,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FlowAction {
    Focus(FlowField),
    Edit(FlowField, String),
    ShowWindow(FlowWindow),
    CloseWindow,
    ApplyWindow,
    Create,
    SubmitImport,
    PickImportFile,
    Open(String),
    OpenRun,
    HideRun,
    CloseRun,
    SelectRepository(usize),
    SetRunBranchMenu(bool),
    PickRunBranch(String),
    StartRun,
    Release(ReleaseStartAction),
    StartEditing,
    Unselect,
    ShowArchived(bool),
    AllRuns,
    ConnectTo(String),
    SelectTab(FlowTab),
    SelectExecution(String),
    SetRunFilter(RunFilter),
    RefreshRuns,
    SelectStep(String),
    TogglePromotionMode,
    ShowRun(String),
    Duplicate(String),
    SetArchived { id: String, archived: bool },
    AddNode(FlowNodeType),
    DeleteSelected,
    SaveDraft,
    SaveVersion,
    Validate,
    Discard,
    ConfirmDiscard,
    SetAgentMenu(bool),
    PickAgent(String),
    Adjust { stepper: FlowStepper, increase: bool },
    Disconnect { from: String, outcome: String },
    Undo,
    Redo,
    AutoLayout,
    CopyStep,
    PasteStep,
    DuplicateStep,
    ToggleYaml,
    ApplyYaml,
    ViewVersionYaml(u32),
    UseVersion(u32),
    OpenAgentRun(String),
    PrepareGuest,
    DecideRun(DecisionRequest),
    ChooseOutcome { node: String, outcome: &'static str },
    RunSimulation,
    SimulationStep(usize),
    ConfirmDecision,
    DismissDecision,
}

impl FlowAction {
    pub fn replaces_yaml(&self) -> bool {
        matches!(
            self,
            Self::Undo
                | Self::Redo
                | Self::AutoLayout
                | Self::AddNode(_)
                | Self::PasteStep
                | Self::DuplicateStep
                | Self::DeleteSelected
                | Self::PickAgent(_)
                | Self::Adjust { .. }
                | Self::Disconnect { .. }
                | Self::UseVersion(_)
                | Self::ToggleYaml
                | Self::ViewVersionYaml(_)
                | Self::Open(_)
                | Self::Create
                | Self::SubmitImport
                | Self::Duplicate(_)
        )
    }

    pub fn needs_saved_draft(&self) -> bool {
        matches!(
            self,
            Self::Open(_)
                | Self::Create
                | Self::SubmitImport
                | Self::Duplicate(_)
                | Self::OpenRun
                | Self::ShowArchived(_)
        )
    }
}

pub struct VersionRequest {
    pub definition: FlowDefinition,
    pub seen_draft: FlowDefinition,
    pub seen_version: u32,
}

pub struct FlowListing {
    pub opened: Option<String>,
    pub summaries: Vec<FlowSummary>,
    pub steps: HashMap<String, usize>,
}

#[derive(Default)]
pub struct FlowLibraryModel {
    summaries: Vec<FlowSummary>,
    query: String,
    new_name: String,
    import_text: String,
    steps: HashMap<String, usize>,
    window: Option<FlowWindow>,
    form_base: Option<(Option<FlowDefinition>, usize)>,
    editing: bool,
    edit_when_opened: bool,
    archived_view: bool,
    loaded: bool,
    pending: bool,
    focus: Option<FlowField>,
    selected: Option<String>,
    record: Option<FlowRecord>,
    run: FlowRunForm,
    prepared: Option<RunDraft>,
    runs: FlowRunsModel,
    panes: FlowPanes,
    step: Option<String>,
    agent_menu: bool,
    accounts: Vec<RunAccount>,
    repositories: Vec<RepositoryChoice>,
    draft: Option<FlowDefinition>,
    node_label: String,
    release_texts: [String; ReleaseField::ALL.len()],
    release: ReleaseStartModel,
    node_role: String,
    undo: Vec<FlowDefinition>,
    redo: Vec<FlowDefinition>,
    clipboard: Option<FlowNode>,
    yaml: String,
    yaml_base: Option<String>,
    isolation: Option<(PathBuf, IsolationGate)>,
    deciding: HashSet<String>,
    simulation: FlowSimulationModel,
}

impl FlowLibraryModel {
    pub fn apply(&mut self, listing: FlowListing) -> Option<String> {
        if let Some(id) = listing.opened {
            let focus = self.focus;
            if self.creating() || self.importing() {
                self.close_window(false);
            }
            if self.holds_edits() {
                self.focus = focus;
                self.edit_when_opened = false;
            } else {
                self.reset_selection(Some(id));
                self.editing = std::mem::take(&mut self.edit_when_opened);
                self.archived_view = false;
            }
        }
        self.loaded = true;
        self.summaries = listing.summaries;
        self.steps = listing.steps;
        if self.selected.is_none() {
            let first = self.summaries.first().map(|summary| summary.id.clone());
            self.reset_selection(first);
        }
        self.selected.clone()
    }

    fn reset_selection(&mut self, id: Option<String>) {
        if std::mem::replace(&mut self.selected, id).is_some() {
            self.prepared = None;
        }
        self.runs = FlowRunsModel::default();
        self.step = None;
        self.window = None;
        self.form_base = None;
        self.editing = false;
        self.draft = None;
        self.isolation = None;
        self.simulation = FlowSimulationModel::default();
        self.clear_history();
        self.sync_node_text();
    }

    pub fn holds_edits(&self) -> bool {
        self.dirty()
            || self.yaml_unapplied()
            || matches!(
                self.focus,
                Some(FlowField::NodeLabel | FlowField::NodeRole | FlowField::Release(_))
            )
    }

    pub fn canvas(&self) -> Option<CanvasView<'_>> {
        let draft = |read_only, simulation| {
            Some(CanvasView {
                key: &self.record()?.summary.id,
                definition: self.working()?,
                execution: None,
                simulation,
                read_only,
            })
        };
        match self.runs.tab() {
            FlowTab::Runs => self.runs.opened().map(|execution| CanvasView {
                key: &execution.id,
                definition: &execution.definition,
                execution: Some(execution),
                simulation: None,
                read_only: true,
            }),
            FlowTab::Designer => draft(!self.editing(), None),
            FlowTab::Simulate => {
                draft(true, self.working().and_then(|working| self.simulation.result(working)))
            }
        }
    }

    pub fn canvas_step(&self) -> Option<&str> {
        match self.runs.tab() {
            FlowTab::Runs => None,
            FlowTab::Designer => self.step(),
            FlowTab::Simulate => self.simulation.current_node(self.working()?),
        }
    }

    pub fn simulated_path(&self) -> Vec<&str> {
        let definition = self.working().filter(|_| self.runs.tab() == FlowTab::Simulate);
        let simulation = definition.and_then(|definition| self.simulation.result(definition));
        simulation.map_or_else(Vec::new, |simulation| {
            let shown = simulation.events.iter().take(self.simulation.position() + 1);
            shown.map(|event| event.node_id.as_str()).collect()
        })
    }

    pub fn simulation(&self) -> &FlowSimulationModel {
        &self.simulation
    }

    pub fn choose_outcome(&mut self, node: String, outcome: &str) {
        self.simulation.choose(node, outcome);
    }

    pub fn run_simulation(&mut self) -> Result<()> {
        let definition = self.working_copy()?;
        self.simulation.run(&definition)
    }

    pub fn show_simulation_step(&mut self, position: usize) {
        self.simulation.go_to(position);
    }

    fn clear_history(&mut self) {
        self.undo.clear();
        self.redo.clear();
        self.close_yaml();
    }

    pub fn visible(&self) -> Vec<&FlowSummary> {
        let needle = self.query.to_lowercase();
        self.summaries
            .iter()
            .filter(|summary| summary.archived == self.archived_view)
            .filter(|summary| {
                summary.name.to_lowercase().contains(&needle)
                    || summary.id.to_lowercase().contains(&needle)
            })
            .collect()
    }

    pub fn archived_view(&self) -> bool {
        self.archived_view
    }

    pub fn archived_count(&self) -> usize {
        self.summaries.iter().filter(|summary| summary.archived).count()
    }

    pub fn show_archived(&mut self, archived: bool) -> Option<String> {
        self.archived_view = archived;
        self.query.clear();
        self.visible().first().map(|summary| summary.id.clone())
    }

    pub fn has_own_flows(&self) -> bool {
        self.summaries.iter().any(|summary| !summary.archived && !is_included_flow(&summary.id))
    }

    pub fn step_count(&self, id: &str) -> Option<usize> {
        self.steps.get(id).copied()
    }

    pub fn selected(&self) -> Option<&FlowSummary> {
        let id = self.selected.as_deref()?;
        self.summaries.iter().find(|summary| summary.id == id)
    }

    pub fn select(&mut self, id: String) {
        self.reset_selection(Some(id));
        self.run.close();
    }

    pub fn loaded(&self) -> bool {
        self.loaded
    }

    pub fn importing(&self) -> bool {
        self.window == Some(FlowWindow::Import)
    }

    pub fn window(&self) -> Option<FlowWindow> {
        self.window
    }

    pub fn can_import(&self) -> bool {
        !self.pending && !self.import_text.trim().is_empty()
    }

    pub fn runs(&self) -> &FlowRunsModel {
        &self.runs
    }

    pub fn select_tab(&mut self, tab: FlowTab) {
        self.runs.select_tab(tab);
    }

    pub fn request_decision(&mut self, shown: DecisionRequest) -> DecisionGate {
        if self.deciding.contains(&shown.execution_id) {
            return DecisionGate::Ignored;
        }
        let gate = self.runs.request_decision(shown);
        self.hold_decision(gate)
    }

    pub fn confirm_decision(&mut self) -> DecisionGate {
        let gate = self.runs.confirm_decision();
        self.hold_decision(gate)
    }

    fn hold_decision(&mut self, gate: DecisionGate) -> DecisionGate {
        match &gate {
            DecisionGate::Send(request) if !self.deciding.insert(request.execution_id.clone()) => {
                DecisionGate::Ignored
            }
            DecisionGate::Send(_) | DecisionGate::Stale | DecisionGate::Ignored => gate,
        }
    }

    pub fn settle_decision(&mut self, execution_id: &str) {
        self.deciding.remove(execution_id);
    }

    pub fn cancel_decision(&mut self) {
        self.runs.cancel_decision();
    }

    pub fn select_execution(&mut self, id: &str) {
        self.runs.select(id);
    }

    pub fn show_run(&mut self, id: &str) {
        self.runs.select(id);
        self.runs.select_tab(FlowTab::Runs);
    }

    pub fn show_all_runs(&mut self) {
        self.runs.close();
    }

    pub fn panes(&self) -> &FlowPanes {
        &self.panes
    }

    pub fn panes_mut(&mut self) -> &mut FlowPanes {
        &mut self.panes
    }

    pub fn step_slot(&self) -> Option<usize> {
        let id = self.canvas_step()?;
        self.canvas()?.definition.nodes.iter().position(|node| node.id == id)
    }

    pub fn node_id(&self, slot: usize) -> Option<String> {
        self.canvas()?.definition.nodes.get(slot).map(|node| node.id.clone())
    }

    pub fn step(&self) -> Option<&str> {
        self.step.as_deref()
    }

    pub fn unselect(&mut self) {
        self.step = None;
        self.sync_node_text();
    }

    pub fn select_step(&mut self, id: String) {
        match self.runs.tab() {
            FlowTab::Runs => return,
            FlowTab::Simulate => return self.simulation.show_node(&id),
            FlowTab::Designer => {}
        }
        self.step = if self.step.as_deref() == Some(id.as_str()) { None } else { Some(id) };
        self.sync_node_text();
    }

    fn sync_node_text(&mut self) {
        let texts = self
            .step
            .as_deref()
            .and_then(|id| {
                self.working().and_then(|definition| definition.nodes.iter().find(|n| n.id == id))
            })
            .map(|node| {
                (node.label.clone(), node.settings.role.clone(), node.settings.release.clone())
            });
        self.node_label.clear();
        self.release_texts.iter_mut().for_each(String::clear);
        self.node_role.clear();
        if let Some((label, role, release)) = texts {
            self.node_label.push_str(&label);
            if let Some(release) = release {
                for field in ReleaseField::ALL {
                    if let Some(value) = field.value(&release) {
                        self.release_texts[field as usize].push_str(&value);
                    }
                }
            }
            if let Some(role) = role {
                self.node_role.push_str(&role);
            }
        }
    }

    pub fn working(&self) -> Option<&FlowDefinition> {
        self.draft.as_ref().or_else(|| self.record().map(|record| &record.draft))
    }

    pub fn unsaved_name(&self) -> Option<&str> {
        self.draft.as_ref().map(|draft| draft.name.as_str())
    }

    pub fn dirty(&self) -> bool {
        self.draft.is_some()
    }

    fn baseline(&self) -> Option<&FlowDefinition> {
        self.record()?.versions.last().map(|version| &version.definition)
    }

    pub fn unsaved(&self) -> bool {
        let working = self.working().filter(|_| self.record().is_some());
        working.is_some_and(|working| self.baseline() != Some(working))
    }

    pub fn editing(&self) -> bool {
        let archived = self.selected().is_some_and(|summary| summary.archived);
        !archived && self.record().is_some() && (self.editing || self.unsaved())
    }

    pub fn start_editing(&mut self) {
        self.editing = true;
    }

    pub fn edit_next_opened(&mut self) {
        self.edit_when_opened = true;
    }

    pub fn finish_editing(&mut self) {
        self.editing = false;
    }

    pub fn changes(&self) -> Vec<FlowChange> {
        match (self.baseline(), self.working()) {
            (Some(base), Some(draft)) => flow_edit::compare(base, draft),
            _ => Vec::new(),
        }
    }

    pub fn problems(&self) -> Vec<(String, String)> {
        let Some(definition) = self.working() else {
            return Vec::new();
        };
        let problems = node_problems(definition);
        definition
            .nodes
            .iter()
            .filter_map(|node| Some((node, *problems.get(node.id.as_str())?)))
            .flat_map(|(node, problem)| {
                let sentences: Vec<String> = match problem {
                    FlowNodeProblem::UnwiredOutcome => flows::outcomes(node.kind)
                        .iter()
                        .filter(|outcome| {
                            flow_edits::wired_to(definition, &node.id, outcome).is_none()
                        })
                        .map(|outcome| copy::flow_unwired(&node.label, outcome))
                        .collect(),
                    FlowNodeProblem::Settings => {
                        vec![copy::labelled(&node.label, copy::FLOW_PROBLEM_SETTINGS)]
                    }
                    FlowNodeProblem::Unreachable => {
                        vec![copy::labelled(&node.label, copy::FLOW_PROBLEM_UNREACHABLE)]
                    }
                };
                sentences.into_iter().map(|sentence| (node.id.clone(), sentence))
            })
            .collect()
    }

    pub fn invalid_reason(&self) -> Option<String> {
        let error = flows::validate(self.working()?).err()?;
        match self.problems().into_iter().next() {
            Some((_, sentence)) => Some(sentence),
            None => Some(error.to_string()),
        }
    }

    pub fn can_save_draft(&self) -> bool {
        !self.pending && self.dirty()
    }

    pub fn can_save_version(&self) -> bool {
        !self.pending && self.unsaved() && self.invalid_reason().is_none()
    }

    pub fn version_request(&self) -> Option<VersionRequest> {
        let definition = self.working().filter(|_| self.can_save_version())?.clone();
        let record = self.record()?;
        Some(VersionRequest {
            definition,
            seen_draft: record.draft.clone(),
            seen_version: record.summary.latest_version,
        })
    }

    pub fn can_discard(&self) -> bool {
        let stored = self.record().map(|record| &record.draft);
        let ahead = self.baseline().is_some_and(|baseline| stored != Some(baseline));
        !self.pending && (self.dirty() || self.yaml_unapplied() || ahead)
    }

    pub fn discards_stored_draft(&self) -> bool {
        let stored = self.record().map(|record| &record.draft);
        self.baseline().is_some_and(|baseline| stored != Some(baseline))
    }

    pub fn draft_request(&self) -> Option<FlowDefinition> {
        self.draft.clone()
    }

    pub fn discard(&mut self) -> Result<Option<FlowDefinition>> {
        self.draft = None;
        self.editing = false;
        self.clear_history();
        self.reconcile_step()?;
        self.apply_prepared()?;
        let saved = self.record().map(|record| &record.draft);
        Ok(self.baseline().filter(|baseline| saved != Some(*baseline)).cloned())
    }

    pub fn validate(&self) -> Result<()> {
        flows::validate(&self.working_copy()?)
    }

    fn reconcile_step(&mut self) -> Result<()> {
        let missing = self.step.as_deref().is_some_and(|id| {
            self.working().is_none_or(|definition| definition.nodes.iter().all(|n| n.id != id))
        });
        let editing = matches!(
            self.focus,
            Some(FlowField::NodeLabel | FlowField::NodeRole | FlowField::Release(_))
        );
        if missing {
            self.step = None;
        }
        if missing || !editing {
            self.sync_node_text();
        }
        if missing && editing {
            self.focus = None;
            return Err(Error::Flow { reason: FlowRejection::UnknownNode });
        }
        Ok(())
    }

    fn edit<T>(&mut self, op: impl FnOnce(&mut FlowDefinition) -> Result<T>) -> Result<T> {
        let before = self.working_copy()?;
        let mut candidate = before.clone();
        let outcome = op(&mut candidate)?;
        if before != candidate {
            if self.undo.len() >= FLOW_HISTORY_LIMIT {
                self.undo.remove(0);
            }
            self.undo.push(before);
            self.redo.clear();
            self.replace_draft(candidate);
        }
        self.reconcile_step()?;
        Ok(outcome)
    }

    fn working_copy(&self) -> Result<FlowDefinition> {
        self.working().cloned().ok_or(Error::Flow { reason: FlowRejection::NotFound })
    }

    fn replace_draft(&mut self, definition: FlowDefinition) {
        let saved = self.record().is_some_and(|record| record.draft == definition);
        self.draft = (!saved).then_some(definition);
        self.close_yaml();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo(&mut self) -> Result<()> {
        self.travel(false)
    }

    pub fn redo(&mut self) -> Result<()> {
        self.travel(true)
    }

    fn travel(&mut self, forward: bool) -> Result<()> {
        let current = self.working_copy()?;
        let (from, to) = if forward {
            (&mut self.redo, &mut self.undo)
        } else {
            (&mut self.undo, &mut self.redo)
        };
        let Some(definition) = from.pop() else {
            return Ok(());
        };
        to.push(current);
        self.replace_draft(definition);
        self.reconcile_step()?;
        self.apply_prepared()
    }

    fn selected_node(&self) -> Option<&FlowNode> {
        let id = self.step.as_deref()?;
        self.working()?.nodes.iter().find(|node| node.id == id)
    }

    pub fn copy_step(&mut self) {
        if let Some(node) = self.selected_node().cloned() {
            self.clipboard = Some(node);
        }
    }

    pub fn paste_step(&mut self) -> Result<()> {
        let Some(node) = self.clipboard.clone() else {
            return Ok(());
        };
        self.insert_step(&node)?;
        self.copy_step();
        Ok(())
    }

    pub fn duplicate_step(&mut self) -> Result<()> {
        match self.selected_node().cloned() {
            Some(node) => self.insert_step(&node),
            None => Ok(()),
        }
    }

    fn insert_step(&mut self, source: &FlowNode) -> Result<()> {
        let id = self.edit(|definition| flow_edits::insert_copy(definition, source))?;
        self.step = Some(id);
        self.sync_node_text();
        Ok(())
    }

    pub fn editing_yaml(&self) -> bool {
        self.yaml_base.is_some()
    }

    pub fn yaml_unapplied(&self) -> bool {
        self.yaml_base.as_ref().is_some_and(|base| *base != self.yaml)
    }

    pub fn holds_yaml(&self, action: &FlowAction) -> bool {
        action.replaces_yaml() && self.yaml_unapplied()
    }

    pub fn show_window(&mut self, window: FlowWindow) -> Result<()> {
        match window {
            FlowWindow::NewFlow => self.focus = Some(FlowField::NewName),
            FlowWindow::Import => self.focus = Some(FlowField::ImportText),
            FlowWindow::Settings | FlowWindow::Limits => {
                self.form_base = Some((self.draft.clone(), self.undo.len()));
                self.sync_node_text();
            }
            FlowWindow::AddStep
            | FlowWindow::Connect(_)
            | FlowWindow::Details
            | FlowWindow::Discard
            | FlowWindow::Text(_)
            | FlowWindow::EditText => {}
        }
        self.window = Some(window);
        Ok(())
    }

    pub fn close_window(&mut self, revert: bool) {
        if let Some((draft, edits)) = self.form_base.take()
            && revert
        {
            self.draft = draft;
            self.undo.truncate(edits);
            self.redo.clear();
            self.sync_node_text();
        }
        match self.window.take() {
            Some(FlowWindow::NewFlow) => self.new_name.clear(),
            Some(FlowWindow::Import) => self.import_text.clear(),
            _ => {}
        }
        self.agent_menu = false;
        self.close_yaml();
        self.focus = Some(FlowField::Search);
    }

    pub fn apply_window(&mut self) -> Result<()> {
        self.focus(None)?;
        self.close_window(false);
        Ok(())
    }

    pub fn connect_to(&mut self, to: &str) -> Result<()> {
        let Some(FlowWindow::Connect(outcome)) = self.window else {
            return Ok(());
        };
        let from = self.step_id()?;
        self.close_window(false);
        self.edit(|definition| {
            let edge = FlowEdge { from, outcome: outcome.to_owned(), to: to.to_owned() };
            flow_edit::connect(definition, edge)
        })
    }

    pub fn toggle_yaml(&mut self) -> Result<()> {
        if self.editing_yaml() {
            self.close_yaml();
            return Ok(());
        }
        let text = flows::render_draft_yaml(&self.working_copy()?)?;
        self.open_yaml(text);
        self.window = Some(FlowWindow::EditText);
        Ok(())
    }

    pub fn view_version_yaml(&mut self, number: u32) -> Result<()> {
        let text = flows::render_draft_yaml(self.version_definition(number)?)?;
        self.open_yaml(text);
        self.window = Some(FlowWindow::Text(number));
        Ok(())
    }

    fn open_yaml(&mut self, text: String) {
        self.yaml_base = Some(text.clone());
        self.yaml = text;
        self.step = None;
        self.sync_node_text();
    }

    fn close_yaml(&mut self) {
        if matches!(self.window, Some(FlowWindow::EditText | FlowWindow::Text(_))) {
            self.window = None;
        }
        self.yaml.clear();
        self.yaml_base = None;
        if self.focus == Some(FlowField::Yaml) {
            self.focus = None;
        }
    }

    pub fn apply_yaml(&mut self) -> Result<()> {
        let parsed = flows::parse_draft_yaml(&self.yaml)?;
        self.edit(|definition| {
            if definition.id != parsed.id {
                return Err(Error::Flow { reason: FlowRejection::Identity });
            }
            *definition = parsed;
            Ok(())
        })?;
        self.close_yaml();
        Ok(())
    }

    fn version_definition(&self, number: u32) -> Result<&FlowDefinition> {
        self.record()
            .and_then(|record| record.versions.iter().find(|version| version.number == number))
            .map(|version| &version.definition)
            .ok_or(Error::Flow { reason: FlowRejection::VersionNotFound })
    }

    pub fn use_version(&mut self, number: u32) -> Result<()> {
        let source = self.version_definition(number)?.clone();
        self.editing = true;
        self.edit(|definition| {
            *definition = FlowDefinition { name: definition.name.clone(), ..source };
            Ok(())
        })
    }

    pub fn add_node(&mut self, kind: FlowNodeType, center: Point2) -> Result<()> {
        let id = self.edit(|definition| flow_edits::add_at(definition, kind, center))?;
        self.step = Some(id);
        self.sync_node_text();
        Ok(())
    }

    pub fn delete_selected(&mut self) -> Result<()> {
        let id = self.step_id()?;
        self.edit(|definition| flow_edit::remove_node(definition, &id))
    }

    pub fn move_node(
        &mut self,
        slot: usize,
        position: shared_types::flow::FlowPosition,
    ) -> Result<()> {
        self.edit(|definition| flow_edits::move_slot(definition, slot, position))
    }

    pub fn auto_layout(&mut self) -> Result<()> {
        self.edit(flow_edit::auto_layout)
    }

    pub fn connect(&mut self, from: usize, outcome: &str, to: usize) -> Result<()> {
        self.edit(|definition| flow_edits::connect_slots(definition, from, outcome, to))
    }

    pub fn disconnect(&mut self, from: &str, outcome: &str) -> Result<()> {
        self.edit(|definition| flow_edit::disconnect(definition, from, outcome))
    }

    pub fn pick_agent(&mut self, provider: String) -> Result<()> {
        self.agent_menu = false;
        let id = self.step_id()?;
        self.edit(|definition| flow_edits::set_provider(definition, &id, provider))
    }

    pub fn agent_menu(&self) -> bool {
        self.agent_menu
    }

    pub fn set_agent_menu(&mut self, open: bool) {
        self.agent_menu = open;
    }

    pub fn accounts(&self) -> &[RunAccount] {
        &self.accounts
    }

    pub fn set_accounts(&mut self, accounts: Vec<RunAccount>) {
        self.accounts = accounts;
    }

    pub fn adjust(&mut self, stepper: FlowStepper, increase: bool) -> Result<()> {
        let id = self.step.clone();
        self.edit(|definition| flow_edits::adjust(definition, id.as_deref(), stepper, increase))
    }

    pub fn toggle_promotion_mode(&mut self) -> Result<()> {
        let id = self.step_id()?;
        self.edit(|definition| flow_edits::toggle_promotion_mode(definition, &id))
    }

    fn step_id(&self) -> Result<String> {
        self.step.clone().ok_or(Error::Flow { reason: FlowRejection::UnknownNode })
    }

    fn commit_text(&mut self, field: FlowField) -> Result<()> {
        match field {
            FlowField::NodeLabel => {
                let id = self.step_id()?;
                let label = self.node_label.clone();
                self.edit(|definition| flow_edit::set_label(definition, &id, &label))
            }
            FlowField::NodeRole => {
                let id = self.step_id()?;
                let role = self.node_role.clone();
                self.edit(|definition| flow_edits::set_role(definition, &id, &role))
            }
            FlowField::Release(release) => {
                let id = self.step_id()?;
                let value = self.release_texts[release as usize].clone();
                self.edit(|definition| {
                    flow_edits::set_release_text(definition, &id, release, &value)
                })
            }
            FlowField::Search
            | FlowField::NewName
            | FlowField::ImportText
            | FlowField::Run(_)
            | FlowField::ReleaseTag
            | FlowField::Yaml => Ok(()),
        }
    }

    pub fn set_run_filter(&mut self, filter: RunFilter) {
        self.runs.set_filter(filter);
    }

    pub fn apply_starters(&mut self, starters: HashMap<String, String>) {
        self.runs.set_starters(starters);
    }

    pub fn apply_executions(&mut self, flow_id: &str, executions: Vec<FlowExecution>) {
        if self.selected.as_deref() == Some(flow_id) {
            self.runs.set_executions(executions);
        }
    }

    pub fn waiting_for_sign_in(&self) -> Option<(String, Option<String>)> {
        self.runs.waiting_for_sign_in()
    }

    pub fn apply_execution(&mut self, execution: FlowExecution) {
        if self.selected.as_deref() == Some(execution.flow_id.as_str()) {
            self.runs.apply_execution(execution);
        }
    }

    pub fn show_started(&mut self, execution: FlowExecution) {
        if self.selected.as_deref() == Some(execution.flow_id.as_str()) {
            self.runs.show_started(execution);
        }
    }

    pub fn selected_id(&self) -> Option<&str> {
        self.selected.as_deref()
    }

    pub fn set_record(&mut self, record: FlowRecord) -> Result<()> {
        if self.draft.as_ref() == Some(&record.draft) {
            self.draft = None;
        }
        self.record = Some(record);
        let reconciled = self.reconcile_step();
        let prepared = self.apply_prepared();
        reconciled.and(prepared)
    }

    pub fn prepare_run(&mut self, draft: RunDraft) -> Result<()> {
        self.prepared = Some(draft);
        self.apply_prepared()
    }

    pub fn held_run(&self) -> Option<&str> {
        self.prepared.as_ref().and(self.unsaved_name())
    }

    fn apply_prepared(&mut self) -> Result<()> {
        if self.prepared.is_some() {
            self.blur_step_text()?;
        }
        if !self.can_open_run() {
            return Ok(());
        }
        match self.prepared.take() {
            Some(draft) => {
                self.run.apply_draft(draft);
                self.isolation = None;
                self.focus(Some(FlowField::Run(RunField::Title)))
            }
            None => Ok(()),
        }
    }

    fn can_open_run(&self) -> bool {
        !self.dirty() && self.record().is_some_and(|record| !record.versions.is_empty())
    }

    pub fn record(&self) -> Option<&FlowRecord> {
        let id = self.selected.as_deref()?;
        self.record.as_ref().filter(|record| record.summary.id == id)
    }

    pub fn run(&self) -> &FlowRunForm {
        &self.run
    }

    pub fn close_run(&mut self) {
        self.run.close();
        self.focus = Some(FlowField::Search);
    }

    pub fn open_run(&mut self) -> Result<()> {
        if !self.can_open_run() {
            return Ok(());
        }
        self.run.open();
        self.isolation = None;
        self.focus(Some(FlowField::Run(RunField::Title)))
    }

    pub fn start_blocker(&self) -> Option<String> {
        if self.dirty() {
            return Some(copy::FLOW_RUN_NEEDS_SAVED_DRAFT.to_owned());
        }
        self.run
            .start_blocker(self.record().is_some_and(|record| !record.versions.is_empty()))
            .map(str::to_owned)
            .or_else(|| self.isolation_blocker())
    }

    fn isolation_gate(&self) -> Option<IsolationGate> {
        let (path, gate) = self.isolation.as_ref()?;
        (self.run.repository() == Some(path.as_path())).then_some(*gate)
    }

    fn isolation_blocker(&self) -> Option<String> {
        let preflight = match self.isolation_gate() {
            Some(IsolationGate::Checked(preflight)) => preflight,
            Some(IsolationGate::Failed) => return Some(copy::FLOW_ISOLATION_FAILED.to_owned()),
            Some(IsolationGate::Checking) | None => {
                return Some(copy::FLOW_ISOLATION_CHECKING.to_owned());
            }
        };
        if preflight.ready() {
            return None;
        }
        let reason = copy::FLOW_ISOLATION_UNAVAILABLE;
        Some(match preflight.refusal {
            Some(refusal) => copy::labelled(reason, refusal),
            None => reason.to_owned(),
        })
    }

    pub fn spending_notice(&self) -> Option<String> {
        match self.isolation_gate()? {
            IsolationGate::Checked(preflight) if preflight.spending.agents > 0 => {
                Some(copy::labelled(copy::FLOW_SPENDING_LIMIT, preflight.spending))
            }
            IsolationGate::Checked(_) | IsolationGate::Checking | IsolationGate::Failed => None,
        }
    }

    pub fn needs_guest(&self) -> bool {
        matches!(
            self.isolation_gate(),
            Some(IsolationGate::Checked(preflight)) if !preflight.ready()
        )
    }

    pub fn preflight_request(&mut self) -> Option<(PathBuf, FlowDefinition)> {
        if !self.run.is_open() || self.isolation_gate().is_some() {
            return None;
        }
        let path = self.run.repository()?.to_path_buf();
        let definition = self.record()?.versions.last()?.definition.clone();
        self.isolation = Some((path.clone(), IsolationGate::Checking));
        Some((path, definition))
    }

    pub fn apply_preflight(&mut self, path: &Path, preflight: IsolationPreflight) {
        if let Some((checked, gate)) = &mut self.isolation
            && checked == path
        {
            *gate = IsolationGate::Checked(preflight);
        }
    }

    pub fn fail_preflight(&mut self) {
        if let Some((_, gate)) = &mut self.isolation {
            *gate = IsolationGate::Failed;
        }
    }

    pub fn reset_preflight(&mut self) {
        self.isolation = None;
    }

    pub fn can_start(&self) -> bool {
        !self.pending && self.start_blocker().is_none()
    }

    pub fn start_request(&self) -> Result<(String, u32, FlowPackage)> {
        let record = self.record().ok_or(Error::Flow { reason: FlowRejection::NotFound })?;
        let version = record
            .versions
            .last()
            .ok_or(Error::Flow { reason: FlowRejection::VersionNotFound })?
            .number;
        Ok((record.summary.id.clone(), version, self.run.package()?))
    }

    pub fn repositories(&self) -> &[RepositoryChoice] {
        &self.repositories
    }

    pub fn set_repositories(&mut self, choices: Vec<RepositoryChoice>, active: Option<&Path>) {
        self.run.retain_repository(&choices, active);
        self.repositories = choices;
    }

    pub fn select_repository(&mut self, index: usize) {
        if let Some(choice) = self.repositories.get(index) {
            self.run.select_repository(choice.path.clone());
            self.release.set_path(choice.path.to_string_lossy().into_owned());
        }
    }

    pub fn run_branches_wanted(&mut self) -> Option<PathBuf> {
        self.run.branches_wanted()
    }

    pub fn set_run_branches(&mut self, repository: &Path, branches: &[BranchRef]) {
        self.run.set_branches(repository, branches);
    }

    pub fn set_run_branch_menu(&mut self, open: bool) {
        self.run.set_branch_menu(open);
    }

    pub fn pick_run_branch(&mut self, branch: String) {
        self.run.pick_branch(branch);
    }

    pub fn release(&self) -> &ReleaseStartModel {
        &self.release
    }

    pub fn release_mut(&mut self) -> &mut ReleaseStartModel {
        &mut self.release
    }

    pub fn release_version(&self) -> Option<ReleaseSubject> {
        let record = self.record()?;
        let version = record.versions.last()?;
        let releases = version.definition.nodes.iter().any(|node| node.settings.release.is_some());
        (releases && !self.dirty()).then(|| ReleaseSubject::New {
            flow_id: record.summary.id.clone(),
            version: version.number,
        })
    }

    pub fn open_release(&mut self, subject: ReleaseSubject) {
        let first = self.repositories.first().map(|choice| choice.path.as_path());
        let path = self.run.repository().or(first).map(|path| path.to_string_lossy().into_owned());
        self.release.open(subject, path);
        self.focus = Some(FlowField::ReleaseTag);
    }

    pub fn receive_release_preview(
        &mut self,
        asked: &ReleaseAsk,
        preview: ReleasePreview,
        digest: String,
    ) -> bool {
        self.release.finish_load();
        if !self.release.asks(asked) {
            return self.release.is_open();
        }
        let definition = self.release_definition().cloned();
        self.release.receive(preview, digest, definition.as_ref());
        false
    }

    pub fn ask_release_stop(&mut self) -> Result<()> {
        let Some(ReleaseSubject::Continue { id, .. }) = self.release.subject() else {
            return Ok(());
        };
        let execution = self
            .runs
            .execution(id)
            .ok_or(Error::Flow { reason: FlowRejection::ExecutionUnavailable })?;
        self.release.ask_stop(execution)
    }

    pub fn continue_release(&mut self, id: &str) {
        if let Some(execution) = self.runs.execution(id) {
            let subject =
                ReleaseSubject::Continue { id: id.to_owned(), revision: execution.revision };
            let path = execution.package.repository_path.clone();
            self.release.open(subject, Some(path));
        }
    }

    pub fn close_release(&mut self) {
        self.release.close();
        self.focus = Some(FlowField::Search);
    }

    pub fn close_stopped_release(&mut self) {
        if self.release.stop_sent() {
            self.close_release();
        }
    }

    pub fn release_definition(&self) -> Option<&FlowDefinition> {
        match &self.release.subject()? {
            ReleaseSubject::New { .. } => Some(&self.record()?.versions.last()?.definition),
            ReleaseSubject::Continue { id, .. } => Some(&self.runs.execution(id)?.definition),
        }
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn creating(&self) -> bool {
        self.window == Some(FlowWindow::NewFlow)
    }

    pub fn pending(&self) -> bool {
        self.pending
    }

    pub fn set_pending(&mut self, pending: bool) {
        self.pending = pending;
    }

    pub fn can_create(&self) -> bool {
        !self.pending && !self.new_name.trim().is_empty()
    }

    pub fn focused(&self) -> Option<FlowField> {
        self.focus
    }

    pub fn focus(&mut self, field: Option<FlowField>) -> Result<()> {
        let leaving = self.focus.filter(|current| field != Some(*current));
        self.focus = field;
        let Some(left) = leaving else {
            return Ok(());
        };
        let committed = self.commit_text(left);
        if committed.is_err() {
            self.sync_node_text();
        }
        committed
    }

    pub fn blur_step_text(&mut self) -> Result<()> {
        match self.focus {
            Some(FlowField::NodeLabel | FlowField::NodeRole) => self.focus(None),
            Some(_) | None => Ok(()),
        }
    }

    pub fn text(&self, field: FlowField) -> &str {
        match field {
            FlowField::Search => &self.query,
            FlowField::NewName => &self.new_name,
            FlowField::ImportText => &self.import_text,
            FlowField::Run(field) => self.run.text(field),
            FlowField::NodeLabel => &self.node_label,
            FlowField::NodeRole => &self.node_role,
            FlowField::Release(release) => &self.release_texts[release as usize],
            FlowField::ReleaseTag => self.release.tag(),
            FlowField::Yaml => &self.yaml,
        }
    }

    pub fn set_text(&mut self, field: FlowField, text: String) {
        match field {
            FlowField::Search => self.query = text,
            FlowField::NewName => self.new_name = text,
            FlowField::ImportText => self.import_text = text,
            FlowField::Run(field) => self.run.set_text(field, text),
            FlowField::NodeLabel => self.node_label = text,
            FlowField::NodeRole => self.node_role = text,
            FlowField::Release(release) => self.release_texts[release as usize] = text,
            FlowField::ReleaseTag => self.release.set_tag(text),
            FlowField::Yaml => {
                if self.editing_yaml() {
                    self.yaml = text;
                }
            }
        }
    }

    pub fn holds_text(&self) -> bool {
        !self.new_name.trim().is_empty()
            || !self.import_text.trim().is_empty()
            || self.run.holds_text()
    }

    pub fn clear_sent(&mut self, sent: &str) {
        if self.new_name == sent {
            self.new_name.clear();
        }
        if self.import_text == sent {
            self.import_text.clear();
        }
    }

    pub fn discard_text(&mut self) {
        self.close_window(false);
        self.new_name.clear();
        self.import_text.clear();
        self.discard_run();
    }

    pub fn discard_run(&mut self) {
        self.run.discard();
        self.focus = Some(FlowField::Search);
    }
}

pub fn is_included_flow(id: &str) -> bool {
    flows::is_included(id)
}
