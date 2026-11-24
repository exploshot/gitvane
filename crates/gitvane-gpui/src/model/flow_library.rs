use std::path::Path;

use shared_errors::{Error, FlowRejection, Result};
use shared_types::flow::{
    FlowDefinition, FlowExecution, FlowNodeType, FlowPackage, FlowRecord, FlowSummary,
};
use workspace_runtime::{flow_edit, flows};

use super::flow_edits::{self, FlowStepper};
use super::flow_panes::{FlowPanes, FlowSection};
use super::flow_runs::{DecisionRequest, FlowDecision, FlowRunsModel, FlowTab, RunFilter};
use super::flow_workspace::{FlowRunForm, RepositoryChoice, RunDraft, RunField};
use super::node_canvas::Point2;
use crate::copy;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlowField {
    Search,
    NewName,
    ImportText,
    Run(RunField),
    NodeLabel,
    NodeRole,
}

impl FlowField {
    pub fn multiline(self) -> bool {
        matches!(self, Self::ImportText | Self::Run(RunField::Brief | RunField::Plan))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FlowAction {
    Focus(FlowField),
    Edit(FlowField, String),
    OpenNew,
    CloseNew,
    Create,
    OpenImport,
    CloseImport,
    SubmitImport,
    PickImportFile,
    Open(String),
    OpenRun,
    CloseRun,
    TogglePlan,
    SelectRepository(usize),
    StartRun,
    SelectTab(FlowTab),
    SelectExecution(String),
    SetRunFilter(RunFilter),
    RefreshRuns,
    SelectStep(String),
    ShowRun(String),
    ToggleInspector,
    ToggleMore,
    CloseMore,
    ToggleSection(FlowSection),
    Duplicate(String),
    SetArchived { id: String, archived: bool },
    AddNode(FlowNodeType),
    DeleteSelected,
    SaveDraft,
    SaveVersion,
    Validate,
    Discard,
    CycleProvider,
    Adjust { stepper: FlowStepper, increase: bool },
    Disconnect { from: String, outcome: String },
    Decide(FlowDecision),
    ConfirmDecision,
    DismissDecision,
}

impl FlowAction {
    pub fn needs_saved_draft(&self) -> bool {
        matches!(
            self,
            Self::Open(_) | Self::Create | Self::SubmitImport | Self::Duplicate(_) | Self::OpenRun
        )
    }
}

pub struct FlowListing {
    pub opened: Option<String>,
    pub summaries: Vec<FlowSummary>,
}

#[derive(Default)]
pub struct FlowLibraryModel {
    summaries: Vec<FlowSummary>,
    query: String,
    new_name: String,
    import_text: String,
    creating: bool,
    importing: bool,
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
    more_open: bool,
    repositories: Vec<RepositoryChoice>,
    draft: Option<FlowDefinition>,
    validated: bool,
    node_label: String,
    node_role: String,
}

impl FlowLibraryModel {
    pub fn apply(&mut self, listing: FlowListing) -> Option<String> {
        if let Some(id) = listing.opened {
            self.reset_selection(Some(id));
            self.close_new();
            self.close_import();
        }
        self.loaded = true;
        self.summaries = listing.summaries;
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
        self.more_open = false;
        self.draft = None;
        self.validated = false;
        self.sync_node_text();
    }

    pub fn visible(&self) -> Vec<&FlowSummary> {
        let needle = self.query.to_lowercase();
        self.summaries
            .iter()
            .filter(|summary| {
                summary.name.to_lowercase().contains(&needle)
                    || summary.id.to_lowercase().contains(&needle)
            })
            .collect()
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
        self.importing
    }

    pub fn can_import(&self) -> bool {
        !self.pending && !self.import_text.trim().is_empty()
    }

    pub fn count(&self) -> usize {
        self.summaries.len()
    }

    pub fn runs(&self) -> &FlowRunsModel {
        &self.runs
    }

    pub fn select_tab(&mut self, tab: FlowTab) {
        self.runs.select_tab(tab);
    }

    pub fn request_decision(&mut self, decision: FlowDecision) -> Option<DecisionRequest> {
        self.runs.request_decision(decision)
    }

    pub fn confirm_decision(&mut self) -> Option<DecisionRequest> {
        self.runs.confirm_decision()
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

    pub fn panes(&self) -> &FlowPanes {
        &self.panes
    }

    pub fn panes_mut(&mut self) -> &mut FlowPanes {
        &mut self.panes
    }

    pub fn toggle_section(&mut self, section: FlowSection) {
        self.panes.toggle_section(section);
    }

    pub fn step_slot(&self) -> Option<usize> {
        let id = self.step.as_deref()?;
        self.working()?.nodes.iter().position(|node| node.id == id)
    }

    pub fn node_id(&self, slot: usize) -> Option<String> {
        self.working()?.nodes.get(slot).map(|node| node.id.clone())
    }

    pub fn step(&self) -> Option<&str> {
        self.step.as_deref()
    }

    pub fn select_step(&mut self, id: String) {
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
            .map(|node| (node.label.clone(), node.settings.role.clone()));
        self.node_label.clear();
        self.node_role.clear();
        if let Some((label, role)) = texts {
            self.node_label.push_str(&label);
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

    pub fn validated(&self) -> bool {
        self.validated
    }

    pub fn can_save_draft(&self) -> bool {
        !self.pending && self.dirty()
    }

    pub fn can_save_version(&self) -> bool {
        !self.pending && !self.dirty() && self.record().is_some()
    }

    pub fn draft_request(&self) -> Option<FlowDefinition> {
        self.draft.clone()
    }

    pub fn discard(&mut self) -> Result<()> {
        self.draft = None;
        self.validated = false;
        self.reconcile_step()?;
        self.apply_prepared()
    }

    pub fn validate(&mut self) -> Result<()> {
        let definition = self.working().ok_or(Error::Flow { reason: FlowRejection::NotFound })?;
        flows::validate(definition)?;
        self.validated = true;
        Ok(())
    }

    fn reconcile_step(&mut self) -> Result<()> {
        let missing = self.step.as_deref().is_some_and(|id| {
            self.working().is_none_or(|definition| definition.nodes.iter().all(|n| n.id != id))
        });
        let editing = matches!(self.focus, Some(FlowField::NodeLabel | FlowField::NodeRole));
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
        let mut candidate =
            self.working().cloned().ok_or(Error::Flow { reason: FlowRejection::NotFound })?;
        let outcome = op(&mut candidate)?;
        if self.working() != Some(&candidate) {
            self.draft = Some(candidate);
            self.validated = false;
        }
        self.reconcile_step()?;
        Ok(outcome)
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

    pub fn connect(&mut self, from: usize, outcome: &str, to: usize) -> Result<()> {
        self.edit(|definition| flow_edits::connect_slots(definition, from, outcome, to))
    }

    pub fn disconnect(&mut self, from: &str, outcome: &str) -> Result<()> {
        self.edit(|definition| flow_edit::disconnect(definition, from, outcome))
    }

    pub fn cycle_provider(&mut self) -> Result<()> {
        let id = self.step_id()?;
        self.edit(|definition| flow_edits::cycle_provider(definition, &id))
    }

    pub fn adjust(&mut self, stepper: FlowStepper, increase: bool) -> Result<()> {
        let id = self.step.clone();
        self.edit(|definition| flow_edits::adjust(definition, id.as_deref(), stepper, increase))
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
            FlowField::Search | FlowField::NewName | FlowField::ImportText | FlowField::Run(_) => {
                Ok(())
            }
        }
    }

    pub fn more_open(&self) -> bool {
        self.more_open
    }

    pub fn toggle_more(&mut self) {
        self.more_open = !self.more_open;
    }

    pub fn close_more(&mut self) {
        self.more_open = false;
    }

    pub fn set_run_filter(&mut self, filter: RunFilter) {
        self.runs.set_filter(filter);
    }

    pub fn apply_executions(&mut self, flow_id: &str, executions: Vec<FlowExecution>) {
        if self.selected.as_deref() == Some(flow_id) {
            self.runs.set_executions(executions);
        }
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

    pub fn open_run(&mut self) -> Result<()> {
        if !self.can_open_run() {
            return Ok(());
        }
        self.run.open();
        self.focus(Some(FlowField::Run(RunField::Title)))
    }

    pub fn close_run(&mut self) {
        self.run.close();
        self.focus = Some(FlowField::Search);
    }

    pub fn toggle_plan(&mut self) {
        self.run.toggle_plan();
    }

    pub fn start_blocker(&self) -> Option<&'static str> {
        if self.dirty() {
            return Some(copy::FLOW_RUN_NEEDS_SAVED_DRAFT);
        }
        self.run.start_blocker(self.record().is_some_and(|record| !record.versions.is_empty()))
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
        }
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn creating(&self) -> bool {
        self.creating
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
        }
    }

    pub fn open_new(&mut self) {
        self.close_import();
        self.creating = true;
        self.focus = Some(FlowField::NewName);
    }

    pub fn close_new(&mut self) {
        self.creating = false;
        self.new_name.clear();
        self.focus = Some(FlowField::Search);
    }

    pub fn open_import(&mut self) {
        self.close_new();
        self.import_text.clear();
        self.importing = true;
        self.focus = Some(FlowField::ImportText);
    }

    pub fn close_import(&mut self) {
        self.importing = false;
        self.import_text.clear();
        self.focus = Some(FlowField::Search);
    }
}

pub fn flow_version_label(version: u32) -> String {
    format!("{}{version}", copy::FLOW_VERSION_PREFIX)
}

pub fn flow_state_label(summary: &FlowSummary) -> String {
    format!(
        "{}{}{}",
        flow_state_name(summary),
        copy::FLOW_STATE_SEPARATOR,
        flow_version_label(summary.latest_version)
    )
}

pub fn flow_state_name(summary: &FlowSummary) -> &'static str {
    if summary.archived { copy::FLOW_STATE_ARCHIVED } else { copy::FLOW_STATE_ACTIVE }
}
