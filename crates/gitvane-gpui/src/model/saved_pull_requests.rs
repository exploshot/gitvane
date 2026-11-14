use std::collections::HashSet;

use gitvane_core::dashboard_pull_requests::dashboard_default_filter;
use shared_errors::{Error, Result};
use shared_types::pr_query::{PrQuery, PrQueryState};
use shared_types::pull_request_inbox::{
    PrInboxFilter, SavedPrInboxFilterDto, SavedPrInboxFilterInput, SavedPrInboxFilterRejectionDto,
};
use shared_types::saved_pr_view_ipc::{
    SavedPrViewDto, SavedPrViewInput, SavedPrViewMatchPreview, SavedPrViewRejectionDto,
    SavedPrViewRejectionReason,
};

use super::form_focus::FieldFocus;
use crate::copy;

const STATE_TOKENS: [(&str, PrQueryState); 4] = [
    ("open", PrQueryState::Open),
    ("merged", PrQueryState::Merged),
    ("closed", PrQueryState::Closed),
    ("locked", PrQueryState::Locked),
];

#[derive(Debug, Clone, PartialEq)]
pub struct SavedViewEntry {
    pub view: SavedPrViewDto,
    pub matches: SavedPrViewMatchPreview,
}

#[derive(Debug, Clone, Default)]
pub struct SavedSnapshot {
    pub filters: Vec<SavedPrInboxFilterDto>,
    pub rejected_filters: Vec<SavedPrInboxFilterRejectionDto>,
    pub account_id: Option<String>,
    pub views: Vec<SavedViewEntry>,
    pub rejected_views: Vec<SavedPrViewRejectionDto>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SavedAction {
    ToggleDrafts,
    ClearFilter,
    BeginNaming,
    SubmitNaming,
    CancelNaming,
    Focus(SavedField),
    Apply(SavedKind, String),
    Edit(String),
    AskDelete(SavedKind, String),
    ConfirmDelete,
    CancelDelete,
    NewView,
    SetRaw(bool),
    SetAny(bool),
    AddClause,
    RemoveClause(usize),
    OpenMenu(usize),
    CloseMenu,
    PickField(usize, ClauseField),
    ToggleNegated(usize),
    Preview,
    SaveView,
    CancelEditor,
    ToggleFilters,
    CloseFilters,
    ApplyFilter,
    RemoveChip(FilterChipTarget),
    SaveFilterAsView,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FilterChipTarget {
    Clause(usize),
    Drafts,
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FilterChip {
    pub target: FilterChipTarget,
    pub label: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SavedKind {
    Filter,
    View,
}

impl SavedKind {
    pub fn rejected(self, name: &str) -> String {
        match self {
            Self::Filter => copy::saved_filter_rejected(name),
            Self::View => copy::saved_view_rejected(name),
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            Self::Filter => copy::SAVED_FILTER_SLUG,
            Self::View => copy::SAVED_VIEW_SLUG,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedRow {
    pub id: String,
    pub name: String,
    pub detail: String,
    pub applicable: bool,
    pub editable: bool,
}

impl SavedRow {
    fn rejected(id: &str, name: &str) -> Self {
        Self {
            id: id.to_owned(),
            name: name.to_owned(),
            detail: String::new(),
            editable: false,
            applicable: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SavedField {
    FilterName,
    ViewName,
    Raw,
    ClauseValue(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClauseField {
    State,
    Author,
    Label,
    TitleContains,
    RepoPattern,
    RepoId,
    HeadOid,
    Assignee,
    ReviewRequested,
    CiStatus,
    HasConflict,
    IsStacked,
    StackedOnMyBranches,
}

impl ClauseField {
    pub const ORDERED: [Self; 13] = [
        Self::State,
        Self::Author,
        Self::Label,
        Self::TitleContains,
        Self::RepoPattern,
        Self::RepoId,
        Self::HeadOid,
        Self::Assignee,
        Self::ReviewRequested,
        Self::CiStatus,
        Self::HasConflict,
        Self::IsStacked,
        Self::StackedOnMyBranches,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::State => copy::SAVED_FIELD_STATE,
            Self::Author => copy::SAVED_FIELD_AUTHOR,
            Self::Label => copy::SAVED_FIELD_LABEL,
            Self::TitleContains => copy::SAVED_FIELD_TITLE,
            Self::RepoPattern => copy::SAVED_FIELD_REPO_PATTERN,
            Self::RepoId => copy::SAVED_FIELD_REPO_ID,
            Self::HeadOid => copy::SAVED_FIELD_HEAD,
            Self::Assignee => copy::SAVED_FIELD_ASSIGNEE,
            Self::ReviewRequested => copy::SAVED_FIELD_REVIEW_REQUESTED,
            Self::CiStatus => copy::SAVED_FIELD_CI,
            Self::HasConflict => copy::SAVED_FIELD_CONFLICT,
            Self::IsStacked => copy::SAVED_FIELD_STACKED,
            Self::StackedOnMyBranches => copy::SAVED_FIELD_STACKED_ON_MINE,
        }
    }

    pub fn placeholder(self) -> &'static str {
        match self {
            Self::State => copy::SAVED_STATE_PLACEHOLDER,
            Self::HasConflict | Self::IsStacked => copy::SAVED_BOOLEAN_PLACEHOLDER,
            _ => copy::SAVED_VALUE_PLACEHOLDER,
        }
    }

    fn of(query: &PrQuery) -> Option<(Self, String)> {
        Some(match query {
            PrQuery::State(state) => {
                let token = STATE_TOKENS.iter().find(|(_, candidate)| candidate == state)?.0;
                (Self::State, token.to_owned())
            }
            PrQuery::HasConflict(value) => (Self::HasConflict, value.to_string()),
            PrQuery::IsStacked(value) => (Self::IsStacked, value.to_string()),
            PrQuery::Author(value) => (Self::Author, value.clone()),
            PrQuery::Label(value) => (Self::Label, value.clone()),
            PrQuery::TitleContains(value) => (Self::TitleContains, value.clone()),
            PrQuery::RepoPattern(value) => (Self::RepoPattern, value.clone()),
            PrQuery::RepoIdEquals(value) => (Self::RepoId, value.clone()),
            PrQuery::HeadOidEquals(value) => (Self::HeadOid, value.clone()),
            PrQuery::Assignee(value) => (Self::Assignee, value.clone()),
            PrQuery::ReviewRequested(value) => (Self::ReviewRequested, value.clone()),
            PrQuery::CiStatus(value) => (Self::CiStatus, value.clone()),
            PrQuery::StackedOnMyBranches(value) => (Self::StackedOnMyBranches, value.clone()),
            PrQuery::And(_) | PrQuery::Or(_) | PrQuery::Not(_) => return None,
        })
    }

    fn query(self, value: &str) -> Result<PrQuery> {
        let text = value.to_owned();
        Ok(match self {
            Self::State => PrQuery::State(
                STATE_TOKENS
                    .iter()
                    .find(|(token, _)| *token == value)
                    .map(|(_, state)| state.clone())
                    .ok_or_else(|| invalid(copy::SAVED_STATE_INVALID))?,
            ),
            Self::HasConflict => PrQuery::HasConflict(boolean(value)?),
            Self::IsStacked => PrQuery::IsStacked(boolean(value)?),
            Self::Author => PrQuery::Author(text),
            Self::Label => PrQuery::Label(text),
            Self::TitleContains => PrQuery::TitleContains(text),
            Self::RepoPattern => PrQuery::RepoPattern(text),
            Self::RepoId => PrQuery::RepoIdEquals(text),
            Self::HeadOid => PrQuery::HeadOidEquals(text),
            Self::Assignee => PrQuery::Assignee(text),
            Self::ReviewRequested => PrQuery::ReviewRequested(text),
            Self::CiStatus => PrQuery::CiStatus(text),
            Self::StackedOnMyBranches => PrQuery::StackedOnMyBranches(text),
        })
    }
}

fn rejection_detail(reason: &SavedPrViewRejectionReason) -> String {
    match reason {
        SavedPrViewRejectionReason::UnsupportedPredicate { predicate } => predicate.clone(),
        SavedPrViewRejectionReason::Undecodable { detail } => detail.clone(),
    }
}

fn invalid(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}

fn boolean(value: &str) -> Result<bool> {
    value.parse::<bool>().map_err(|_| invalid(copy::SAVED_BOOLEAN_INVALID))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clause {
    pub field: ClauseField,
    pub negated: bool,
    pub value: String,
}

impl Clause {
    fn blank() -> Self {
        Self { field: ClauseField::Author, negated: false, value: String::new() }
    }

    fn query(&self) -> Result<PrQuery> {
        let query = self.field.query(self.value.trim())?;
        Ok(if self.negated { PrQuery::Not(Box::new(query)) } else { query })
    }

    fn from_query(query: &PrQuery) -> Option<Self> {
        let (negated, leaf) = match query {
            PrQuery::Not(inner) => (true, inner.as_ref()),
            other => (false, other),
        };
        ClauseField::of(leaf).map(|(field, value)| Self { field, negated, value })
    }

    fn chip_label(&self) -> String {
        copy::saved_chip_label(self.negated, self.field.label(), &self.value)
    }
}

fn combine(any: bool, mut built: Vec<PrQuery>) -> Option<PrQuery> {
    if built.len() > 1 {
        return Some(if any { PrQuery::Or(built) } else { PrQuery::And(built) });
    }
    built.pop()
}

fn leaves(items: &[PrQuery]) -> Option<Vec<Clause>> {
    items.iter().map(Clause::from_query).collect()
}

fn decompose(query: Option<&PrQuery>) -> Option<(bool, Vec<Clause>)> {
    match query {
        None => Some((false, Vec::new())),
        Some(PrQuery::And(items)) => leaves(items).map(|clauses| (false, clauses)),
        Some(PrQuery::Or(items)) => leaves(items).map(|clauses| (true, clauses)),
        Some(single) => Clause::from_query(single).map(|clause| (false, vec![clause])),
    }
}

pub fn filter_chips(filter: &PrInboxFilter) -> Vec<FilterChip> {
    let Some((_, clauses)) = decompose(filter.query.as_ref()) else {
        return vec![FilterChip {
            target: FilterChipTarget::Unsupported,
            label: copy::PR_FILTER_CHIP_UNSUPPORTED.to_owned(),
        }];
    };
    let drafts = (!filter.include_drafts).then(|| FilterChip {
        target: FilterChipTarget::Drafts,
        label: copy::PR_FILTER_CHIP_DRAFTS_EXCLUDED.to_owned(),
    });
    clauses
        .iter()
        .enumerate()
        .map(|(index, clause)| FilterChip {
            target: FilterChipTarget::Clause(index),
            label: clause.chip_label(),
        })
        .chain(drafts)
        .collect()
}

pub fn without_chip(filter: &PrInboxFilter, target: FilterChipTarget) -> Result<PrInboxFilter> {
    let (any, mut clauses) = match decompose(filter.query.as_ref()) {
        Some(decomposed) if target != FilterChipTarget::Unsupported => decomposed,
        _ => return Ok(dashboard_default_filter()),
    };
    let mut include_drafts = filter.include_drafts;
    match target {
        FilterChipTarget::Clause(index) if index < clauses.len() => {
            clauses.remove(index);
        }
        FilterChipTarget::Clause(_) => return Err(invalid(copy::SAVED_CLAUSE_MISSING)),
        FilterChipTarget::Drafts => include_drafts = true,
        FilterChipTarget::Unsupported => {}
    }
    let built = clauses.iter().map(Clause::query).collect::<Result<Vec<PrQuery>>>()?;
    Ok(PrInboxFilter { query: combine(any, built), include_drafts })
}

#[derive(Debug, Clone, PartialEq)]
pub struct ViewEditor {
    id: Option<String>,
    sort_order: i32,
    pub name: String,
    pub raw: Option<String>,
    pub any: bool,
    pub clauses: Vec<Clause>,
    pub menu: Option<usize>,
    pub preview: Option<SavedPrViewMatchPreview>,
}

impl ViewEditor {
    fn seeded(sort_order: i32, filter: &PrInboxFilter) -> Result<Self> {
        let (any, mut clauses) = decompose(filter.query.as_ref())
            .ok_or_else(|| invalid(copy::PR_FILTER_NOT_EDITABLE))?;
        if clauses.is_empty() {
            clauses.push(Clause::blank());
        }
        Ok(Self {
            id: None,
            sort_order,
            name: String::new(),
            raw: None,
            any,
            clauses,
            menu: None,
            preview: None,
        })
    }

    fn filled_clauses(&self) -> Result<Vec<PrQuery>> {
        self.clauses
            .iter()
            .filter(|clause| !clause.value.trim().is_empty())
            .map(Clause::query)
            .collect()
    }

    pub fn filter(&self, include_drafts: bool) -> Result<PrInboxFilter> {
        Ok(PrInboxFilter { query: combine(self.any, self.filled_clauses()?), include_drafts })
    }

    fn existing(view: &SavedPrViewDto) -> Result<Self> {
        let raw = serde_json::to_string(&view.filter)
            .map_err(|error| Error::Validation { reason: error.to_string() })?;
        Ok(Self {
            id: Some(view.id.clone()),
            sort_order: view.sort_order,
            name: view.name.clone(),
            raw: Some(raw),
            any: false,
            clauses: vec![Clause::blank()],
            menu: None,
            preview: None,
        })
    }

    pub fn set_raw(&mut self, raw: bool) -> Result<()> {
        if raw == self.raw.is_some() {
            return Ok(());
        }
        self.raw = match self.raw.take() {
            Some(_) => None,
            None => Some(
                serde_json::to_string(&self.query()?)
                    .map_err(|error| Error::Validation { reason: error.to_string() })?,
            ),
        };
        Ok(())
    }

    pub fn add_clause(&mut self) {
        self.clauses.push(Clause::blank());
    }

    fn clause_mut(&mut self, index: usize) -> Result<&mut Clause> {
        self.clauses.get_mut(index).ok_or_else(|| invalid(copy::SAVED_CLAUSE_MISSING))
    }

    pub fn remove_clause(&mut self, index: usize) -> Result<()> {
        self.clause_mut(index)?;
        self.clauses.remove(index);
        Ok(())
    }

    pub fn set_field(&mut self, index: usize, field: ClauseField) -> Result<()> {
        self.clause_mut(index)?.field = field;
        self.menu = None;
        Ok(())
    }

    pub fn toggle_negated(&mut self, index: usize) -> Result<()> {
        let clause = self.clause_mut(index)?;
        clause.negated = !clause.negated;
        Ok(())
    }

    pub fn query(&self) -> Result<PrQuery> {
        if let Some(raw) = &self.raw {
            return serde_json::from_str(raw)
                .map_err(|error| Error::Validation { reason: error.to_string() });
        }
        let built = self.clauses.iter().map(Clause::query).collect::<Result<Vec<PrQuery>>>()?;
        combine(self.any, built).ok_or_else(|| invalid(copy::SAVED_NO_CLAUSES))
    }

    fn input(&self) -> Result<SavedPrViewInput> {
        let name = self.name.trim();
        if name.is_empty() {
            return Err(invalid(copy::SAVED_NAME_REQUIRED));
        }
        Ok(SavedPrViewInput {
            id: self.id.clone(),
            name: name.to_owned(),
            filter: self.query()?,
            sort_order: self.sort_order,
        })
    }
}

#[derive(Debug, Default)]
pub struct SavedPullRequests {
    snapshot: SavedSnapshot,
    focus: FieldFocus<SavedField>,
    naming: Option<String>,
    confirming: Option<(SavedKind, String)>,
    editor: Option<ViewEditor>,
    draft: Option<ViewEditor>,
    reported: HashSet<String>,
}

impl SavedPullRequests {
    pub fn apply_snapshot(&mut self, snapshot: SavedSnapshot) -> Vec<(String, String)> {
        let filters = snapshot
            .rejected_filters
            .iter()
            .map(|rejected| (SavedKind::Filter, &rejected.id, &rejected.name, &rejected.reason));
        let views = snapshot
            .rejected_views
            .iter()
            .map(|rejected| (SavedKind::View, &rejected.id, &rejected.name, &rejected.reason));
        let mut fresh = Vec::new();
        let mut current = HashSet::new();
        for (kind, id, name, reason) in filters.chain(views) {
            let key = format!("{}-{id}", kind.slug());
            if !self.reported.contains(&key) {
                fresh.push((kind.rejected(name), rejection_detail(reason)));
            }
            current.insert(key);
        }
        self.reported = current;
        self.snapshot = snapshot;
        fresh
    }

    pub fn drop_stale_confirmation(&mut self) -> bool {
        let stale =
            self.confirming.as_ref().is_some_and(|(kind, id)| self.row_name(*kind, id).is_none());
        if stale {
            self.confirming = None;
        }
        stale
    }

    pub fn account_id(&self) -> Option<&str> {
        self.snapshot.account_id.as_deref()
    }

    pub fn focused(&self) -> Option<SavedField> {
        self.focus.current()
    }

    pub fn focus(&mut self, field: Option<SavedField>) {
        self.focus.set(field);
    }

    pub fn text(&self, field: SavedField) -> Option<&str> {
        match (field, self.draft.as_ref().or(self.editor.as_ref())) {
            (SavedField::FilterName, _) => self.naming.as_deref(),
            (SavedField::ViewName, Some(editor)) => Some(&editor.name),
            (SavedField::Raw, Some(editor)) => editor.raw.as_deref(),
            (SavedField::ClauseValue(index), Some(editor)) => {
                editor.clauses.get(index).map(|clause| clause.value.as_str())
            }
            (_, None) => None,
        }
    }

    pub fn set_text(&mut self, field: SavedField, text: String) -> Result<()> {
        let slot = match (field, self.draft.as_mut().or(self.editor.as_mut())) {
            (SavedField::FilterName, _) => self.naming.as_mut(),
            (SavedField::ViewName, Some(editor)) => Some(&mut editor.name),
            (SavedField::Raw, Some(editor)) => editor.raw.as_mut(),
            (SavedField::ClauseValue(index), Some(editor)) => {
                editor.clauses.get_mut(index).map(|clause| &mut clause.value)
            }
            (_, None) => None,
        };
        *slot.ok_or_else(|| invalid(copy::SAVED_FIELD_MISSING))? = text;
        Ok(())
    }

    pub fn rows(&self, kind: SavedKind) -> Vec<SavedRow> {
        match kind {
            SavedKind::Filter => self
                .snapshot
                .filters
                .iter()
                .map(|filter| SavedRow {
                    id: filter.id.clone(),
                    name: filter.name.clone(),
                    detail: if filter.filter.include_drafts {
                        String::new()
                    } else {
                        copy::SAVED_DRAFTS_HIDDEN.to_owned()
                    },
                    editable: false,
                    applicable: true,
                })
                .chain(
                    self.snapshot
                        .rejected_filters
                        .iter()
                        .map(|rejected| SavedRow::rejected(&rejected.id, &rejected.name)),
                )
                .collect(),
            SavedKind::View => self
                .snapshot
                .views
                .iter()
                .map(|entry| SavedRow {
                    id: entry.view.id.clone(),
                    name: entry.view.name.clone(),
                    detail: copy::saved_match_count(entry.matches.matched, entry.matches.truncated),
                    editable: true,
                    applicable: true,
                })
                .chain(
                    self.snapshot
                        .rejected_views
                        .iter()
                        .map(|rejected| SavedRow::rejected(&rejected.id, &rejected.name)),
                )
                .collect(),
        }
    }

    pub fn row_name(&self, kind: SavedKind, id: &str) -> Option<String> {
        self.rows(kind).into_iter().find(|row| row.id == id).map(|row| row.name)
    }

    pub fn filter_for(
        &self,
        kind: SavedKind,
        id: &str,
        include_drafts: bool,
    ) -> Option<PrInboxFilter> {
        match kind {
            SavedKind::Filter => self
                .snapshot
                .filters
                .iter()
                .find(|filter| filter.id == id)
                .map(|filter| filter.filter.clone()),
            SavedKind::View => {
                self.snapshot.views.iter().find(|entry| entry.view.id == id).map(|entry| {
                    PrInboxFilter { query: Some(entry.view.filter.clone()), include_drafts }
                })
            }
        }
    }

    pub fn naming(&self) -> Option<&str> {
        self.naming.as_deref()
    }

    pub fn begin_naming(&mut self) {
        self.naming = Some(String::new());
        self.focus.set(Some(SavedField::FilterName));
    }

    pub fn cancel_naming(&mut self) {
        self.naming = None;
        self.focus.set(None);
    }

    pub fn filter_input(&self, filter: PrInboxFilter) -> Result<SavedPrInboxFilterInput> {
        let name = self
            .naming
            .as_deref()
            .ok_or_else(|| invalid(copy::SAVED_NAME_REQUIRED))?
            .trim()
            .to_owned();
        if name.is_empty() {
            return Err(invalid(copy::SAVED_NAME_REQUIRED));
        }
        let sort_order = i32::try_from(self.snapshot.filters.len())
            .map_err(|_| invalid(copy::SAVED_ORDER_UNREPRESENTABLE))?;
        Ok(SavedPrInboxFilterInput { id: None, name, filter, sort_order })
    }

    pub fn confirming(&self) -> Option<&(SavedKind, String)> {
        self.confirming.as_ref()
    }

    pub fn ask_delete(&mut self, kind: SavedKind, id: String) {
        self.confirming = Some((kind, id));
    }

    pub fn take_confirmed(&mut self) -> Option<(SavedKind, String)> {
        self.confirming.take()
    }

    pub fn editor(&self) -> Option<&ViewEditor> {
        self.editor.as_ref()
    }

    pub fn editor_required(&mut self) -> Result<&mut ViewEditor> {
        self.editor.as_mut().ok_or_else(|| invalid(copy::SAVED_VIEW_MISSING))
    }

    pub fn begin_view(&mut self, seed: &PrInboxFilter) -> Result<()> {
        let sort_order = i32::try_from(self.snapshot.views.len())
            .map_err(|_| invalid(copy::SAVED_ORDER_UNREPRESENTABLE))?;
        self.editor = Some(ViewEditor::seeded(sort_order, seed)?);
        self.focus.set(Some(SavedField::ViewName));
        Ok(())
    }

    pub fn draft(&self) -> Option<&ViewEditor> {
        self.draft.as_ref()
    }

    pub fn open_filters(&mut self, filter: &PrInboxFilter) -> Result<()> {
        self.draft = Some(ViewEditor::seeded(0, filter)?);
        Ok(())
    }

    pub fn close_filters(&mut self) {
        self.draft = None;
    }

    pub fn draft_filter(&self, include_drafts: bool) -> Result<PrInboxFilter> {
        self.draft.as_ref().ok_or_else(|| invalid(copy::SAVED_VIEW_MISSING))?.filter(include_drafts)
    }

    pub fn clause_editor(&mut self) -> Result<&mut ViewEditor> {
        self.draft
            .as_mut()
            .or(self.editor.as_mut())
            .ok_or_else(|| invalid(copy::SAVED_VIEW_MISSING))
    }

    pub fn edit_view(&mut self, id: &str) -> Result<()> {
        let entry = self
            .snapshot
            .views
            .iter()
            .find(|entry| entry.view.id == id)
            .ok_or_else(|| invalid(copy::SAVED_VIEW_MISSING))?;
        self.editor = Some(ViewEditor::existing(&entry.view)?);
        self.focus.set(Some(SavedField::ViewName));
        Ok(())
    }

    pub fn close_editor(&mut self) {
        self.editor = None;
        self.focus.set(None);
    }

    pub fn view_input(&self) -> Result<SavedPrViewInput> {
        self.editor.as_ref().ok_or_else(|| invalid(copy::SAVED_VIEW_MISSING))?.input()
    }
}
