use shared_types::flow::FlowSummary;

use crate::copy;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlowField {
    Search,
    NewName,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FlowAction {
    Focus(FlowField),
    OpenNew,
    CloseNew,
    Create,
    Import,
    Open(String),
    Duplicate { id: String, name: String },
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
    creating: bool,
    pending: bool,
    focus: Option<FlowField>,
    selected: Option<String>,
}

impl FlowLibraryModel {
    pub fn apply(&mut self, listing: FlowListing) {
        if let Some(id) = listing.opened {
            self.selected = Some(id);
            self.close_new();
        }
        self.summaries = listing.summaries;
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
        self.selected = Some(id);
    }

    pub fn count(&self) -> usize {
        self.summaries.len()
    }

    pub fn deselect(&mut self) {
        self.selected = None;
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
        }
    }

    pub fn set_text(&mut self, field: FlowField, text: String) {
        match field {
            FlowField::Search => self.query = text,
            FlowField::NewName => self.new_name = text,
        }
    }

    pub fn open_new(&mut self) {
        self.creating = true;
        self.focus = Some(FlowField::NewName);
    }

    pub fn close_new(&mut self) {
        self.creating = false;
        self.new_name.clear();
        self.focus = Some(FlowField::Search);
    }
}

pub fn flow_state_label(summary: &FlowSummary) -> String {
    let state = if summary.archived { copy::FLOW_STATE_ARCHIVED } else { copy::FLOW_STATE_ACTIVE };
    format!(
        "{state}{}{}{}",
        copy::FLOW_STATE_SEPARATOR,
        copy::FLOW_VERSION_PREFIX,
        summary.latest_version
    )
}

pub fn flow_duplicate_name(summary: &FlowSummary) -> String {
    format!("{}{}", summary.name, copy::FLOW_DUPLICATE_SUFFIX)
}
