use std::path::Path;

use shared_errors::{Error, FlowRejection, Result};
use shared_types::flow::{FlowExecution, FlowPackage, FlowRecord, FlowSummary};

use super::flow_panes::{FlowPanes, FlowSection};
use super::flow_runs::{FlowRunsModel, FlowTab, RunFilter};
use super::flow_workspace::{FlowRunForm, RepositoryChoice, RunDraft, RunField};
use crate::copy;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlowField {
    Search,
    NewName,
    ImportText,
    Run(RunField),
}

impl FlowField {
    pub fn multiline(self) -> bool {
        matches!(self, Self::ImportText | Self::Run(RunField::Brief | RunField::Plan))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FlowAction {
    Focus(FlowField),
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
        self.selected = id;
        self.runs = FlowRunsModel::default();
        self.step = None;
        self.more_open = false;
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

    pub fn step(&self) -> Option<&str> {
        self.step.as_deref()
    }

    pub fn select_step(&mut self, id: String) {
        self.step = if self.step.as_deref() == Some(id.as_str()) { None } else { Some(id) };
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

    pub fn show_started(&mut self, execution: FlowExecution) {
        if self.selected.as_deref() == Some(execution.flow_id.as_str()) {
            self.runs.show_started(execution);
        }
    }

    pub fn selected_id(&self) -> Option<&str> {
        self.selected.as_deref()
    }

    pub fn set_record(&mut self, record: FlowRecord) {
        self.record = Some(record);
        self.apply_prepared();
    }

    pub fn prepare_run(&mut self, draft: RunDraft) {
        self.prepared = Some(draft);
        self.apply_prepared();
    }

    fn apply_prepared(&mut self) {
        if self.record().is_some_and(|record| !record.versions.is_empty())
            && let Some(draft) = self.prepared.take()
        {
            self.run.apply_draft(draft);
            self.focus = Some(FlowField::Run(RunField::Title));
        }
    }

    pub fn record(&self) -> Option<&FlowRecord> {
        let id = self.selected.as_deref()?;
        self.record.as_ref().filter(|record| record.summary.id == id)
    }

    pub fn run(&self) -> &FlowRunForm {
        &self.run
    }

    pub fn open_run(&mut self) {
        if self.record().is_some_and(|record| !record.versions.is_empty()) {
            self.run.open();
            self.focus = Some(FlowField::Run(RunField::Title));
        }
    }

    pub fn close_run(&mut self) {
        self.run.close();
        self.focus = Some(FlowField::Search);
    }

    pub fn toggle_plan(&mut self) {
        self.run.toggle_plan();
    }

    pub fn start_blocker(&self) -> Option<&'static str> {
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

    pub fn focus(&mut self, field: Option<FlowField>) {
        self.focus = field;
    }

    pub fn text(&self, field: FlowField) -> &str {
        match field {
            FlowField::Search => &self.query,
            FlowField::NewName => &self.new_name,
            FlowField::ImportText => &self.import_text,
            FlowField::Run(field) => self.run.text(field),
        }
    }

    pub fn set_text(&mut self, field: FlowField, text: String) {
        match field {
            FlowField::Search => self.query = text,
            FlowField::NewName => self.new_name = text,
            FlowField::ImportText => self.import_text = text,
            FlowField::Run(field) => self.run.set_text(field, text),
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
