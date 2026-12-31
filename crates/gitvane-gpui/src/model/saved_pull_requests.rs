use std::collections::HashMap;

use gitvane_core::dashboard_pull_requests::{DashboardPullRequestFilter, dashboard_default_filter};
use serde_json::Value;
use shared_errors::{Error, Result};
use shared_types::pr_query::PrQuery;
use shared_types::pull_request_inbox::{
    PrInboxFilter, SavedPrInboxFilterDto, SavedPrInboxFilterInput, SavedPrInboxFilterRejectionDto,
};
use shared_types::saved_pr_view_ipc::{
    SavedPrViewDto, SavedPrViewInput, SavedPrViewMatchPreview, SavedPrViewRejectionDto,
    SavedPrViewRejectionReason,
};

use super::pr_qualifiers::{
    Built, KEY_APPROVED_BY, KEY_ASSIGNEE, KEY_AUTHOR, KEY_BASE, KEY_CI, KEY_CLOSED, KEY_COMMENTS,
    KEY_CREATED, KEY_HEAD, KEY_HEAD_OID, KEY_INVOLVES, KEY_IS, KEY_LABEL, KEY_MERGED, KEY_REPO,
    KEY_REPO_ID, KEY_REVIEW, KEY_REVIEW_REQUESTED, KEY_REVIEWED_BY, KEY_STACKED_ON, KEY_TEXT,
    KEY_UPDATED, STATE_VALUES, decompose as atom_of, qualifier,
};
use super::{PrFacet, PrListSort, PullRequestStateFilter, StackKey};
use super::{form_focus::FieldFocus, invalid};
use crate::copy;
use crate::element_ids::{KEY_DOWN, KEY_ENTER, KEY_ESCAPE, KEY_UP};

pub const SAVED_NAME_MAX_CHARS: usize = 120;
const OR_KEY: &str = "or";
const AND_KEY: &str = "and";

#[derive(Debug, Clone)]
pub struct SavedViewEntry {
    pub view: SavedPrViewDto,
    pub matches: Result<SavedPrViewMatchPreview>,
}

#[derive(Debug, Clone, Default)]
pub struct SavedSnapshot {
    pub filters: Vec<SavedPrInboxFilterDto>,
    pub rejected_filters: Vec<SavedPrInboxFilterRejectionDto>,
    pub accounts: Vec<String>,
    pub owners: HashMap<String, String>,
    pub views: Vec<SavedViewEntry>,
    pub rejected_views: Vec<SavedPrViewRejectionDto>,
    pub views_truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SavedAction {
    LoadMore(shared_types::pull_request_inbox::PrInboxBucket),
    ToggleStack(StackKey),
    OpenChecks(String),
    ToggleDrafts,
    ClearFilter,
    BeginNaming,
    SubmitNaming,
    CancelNaming,
    Type(SavedField, String),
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
    MoveView(String, ViewMove),
    RemoveInvalid(usize),
    RepairInvalid(usize),
    ToggleFilters,
    ToggleDeferred,
    CloseFilters,
    ApplyFilter,
    RemoveChip(FilterChipTarget),
    SaveFilterAsView,
    SetScope(DashboardPullRequestFilter),
    OpenHeaderMenu(PrFacet),
    SetSort(PrListSort),
    SetState(PullRequestStateFilter),
    CloseHeaderMenu,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewMove {
    Up,
    Down,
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

super::enum_metadata! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum SavedKind {
        Filter => (copy::SAVED_FILTER_SLUG.as_str(),),
        View => (copy::SAVED_VIEW_SLUG.as_str(),),
    }
    slug: &'static str = 0;
}

impl SavedKind {
    pub fn rejected(self, name: &str) -> String {
        match self {
            Self::Filter => copy::saved_filter_rejected(name),
            Self::View => copy::saved_view_rejected(name),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedRow {
    pub id: String,
    pub name: String,
    pub detail: String,
    pub count: Option<String>,
    pub applicable: bool,
    pub editable: bool,
    pub rejected: bool,
    pub can_move_up: bool,
    pub can_move_down: bool,
}

impl SavedRow {
    fn listed(id: &str, name: &str, detail: String, editable: bool) -> Self {
        Self {
            id: id.to_owned(),
            name: name.to_owned(),
            detail,
            count: None,
            applicable: true,
            editable,
            rejected: false,
            can_move_up: false,
            can_move_down: false,
        }
    }

    fn rejected(id: &str, name: &str, reason: &SavedPrViewRejectionReason) -> Self {
        Self {
            applicable: false,
            rejected: true,
            ..Self::listed(id, name, rejection_detail(reason), false)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SavedField {
    List,
    FilterName,
    ViewName,
    Raw,
    ClauseValue(usize),
    InvalidClause(usize),
}

super::enum_metadata! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum ClauseField {
        State => (copy::SAVED_FIELD_STATE.as_str(),),
        Author => (copy::PR_FACET_AUTHOR.as_str(),),
        Label => (copy::PR_FACET_LABEL.as_str(),),
        TitleContains => (copy::SAVED_FIELD_TITLE.as_str(),),
        RepoPattern => (copy::SAVED_FIELD_REPO_PATTERN.as_str(),),
        RepoId => (copy::SAVED_FIELD_REPO_ID.as_str(),),
        HeadOid => (copy::SAVED_FIELD_HEAD.as_str(),),
        Assignee => (copy::PR_FACET_ASSIGNEE.as_str(),),
        ReviewRequested => (copy::PR_GROUP_REVIEW.as_str(),),
        CiStatus => (copy::SAVED_FIELD_CI.as_str(),),
        HasConflict => (copy::SAVED_FIELD_CONFLICT.as_str(),),
        IsStacked => (copy::SAVED_FIELD_STACKED.as_str(),),
        IsDraft => (copy::SAVED_FIELD_DRAFT.as_str(),),
        StackedOnMyBranches => (copy::SAVED_FIELD_STACKED_ON_MINE.as_str(),),
        ReviewedBy => (copy::SAVED_FIELD_REVIEWED_BY.as_str(),),
        ApprovedBy => (copy::SAVED_FIELD_APPROVED_BY.as_str(),),
        Involves => (copy::SAVED_FIELD_INVOLVES.as_str(),),
        Base => (copy::SAVED_FIELD_BASE.as_str(),),
        Head => (copy::SAVED_FIELD_HEAD_BRANCH.as_str(),),
        Review => (copy::SAVED_FIELD_REVIEW.as_str(),),
        HasAssignee => (copy::SAVED_FIELD_HAS_ASSIGNEE.as_str(),),
        HasLabel => (copy::SAVED_FIELD_HAS_LABEL.as_str(),),
        Created => (copy::SAVED_FIELD_CREATED.as_str(),),
        Updated => (copy::SAVED_FIELD_UPDATED.as_str(),),
        Merged => (copy::SAVED_FIELD_MERGED.as_str(),),
        Closed => (copy::SAVED_FIELD_CLOSED.as_str(),),
        Comments => (copy::SAVED_FIELD_COMMENTS.as_str(),),
    }
    label: &'static str = 0;
}

enum Shape {
    Flag(fn(bool) -> PrQuery),
    Named(&'static str),
}

impl ClauseField {
    pub const ORDERED: [Self; 27] = [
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
        Self::IsDraft,
        Self::StackedOnMyBranches,
        Self::ReviewedBy,
        Self::ApprovedBy,
        Self::Involves,
        Self::Base,
        Self::Head,
        Self::Review,
        Self::HasAssignee,
        Self::HasLabel,
        Self::Created,
        Self::Updated,
        Self::Merged,
        Self::Closed,
        Self::Comments,
    ];

    fn shape(self) -> Shape {
        match self {
            Self::HasConflict => Shape::Flag(PrQuery::HasConflict),
            Self::IsStacked => Shape::Flag(PrQuery::IsStacked),
            Self::IsDraft => Shape::Flag(PrQuery::IsDraft),
            Self::HasAssignee => Shape::Flag(PrQuery::HasAssignee),
            Self::HasLabel => Shape::Flag(PrQuery::HasLabel),
            Self::State => Shape::Named(KEY_IS),
            Self::Author => Shape::Named(KEY_AUTHOR),
            Self::Label => Shape::Named(KEY_LABEL),
            Self::TitleContains => Shape::Named(KEY_TEXT),
            Self::RepoPattern => Shape::Named(KEY_REPO),
            Self::RepoId => Shape::Named(KEY_REPO_ID),
            Self::HeadOid => Shape::Named(KEY_HEAD_OID),
            Self::Assignee => Shape::Named(KEY_ASSIGNEE),
            Self::ReviewRequested => Shape::Named(KEY_REVIEW_REQUESTED),
            Self::CiStatus => Shape::Named(KEY_CI),
            Self::StackedOnMyBranches => Shape::Named(KEY_STACKED_ON),
            Self::ReviewedBy => Shape::Named(KEY_REVIEWED_BY),
            Self::ApprovedBy => Shape::Named(KEY_APPROVED_BY),
            Self::Involves => Shape::Named(KEY_INVOLVES),
            Self::Base => Shape::Named(KEY_BASE),
            Self::Head => Shape::Named(KEY_HEAD),
            Self::Review => Shape::Named(KEY_REVIEW),
            Self::Created => Shape::Named(KEY_CREATED),
            Self::Updated => Shape::Named(KEY_UPDATED),
            Self::Merged => Shape::Named(KEY_MERGED),
            Self::Closed => Shape::Named(KEY_CLOSED),
            Self::Comments => Shape::Named(KEY_COMMENTS),
        }
    }

    pub fn placeholder(self) -> ::texts::Text {
        match self {
            Self::State => copy::SAVED_STATE_PLACEHOLDER,
            Self::HasConflict
            | Self::IsStacked
            | Self::IsDraft
            | Self::HasAssignee
            | Self::HasLabel => copy::SAVED_BOOLEAN_PLACEHOLDER,
            Self::Created | Self::Updated | Self::Merged | Self::Closed => {
                copy::SAVED_DATE_PLACEHOLDER
            }
            Self::Comments => copy::SAVED_COUNT_PLACEHOLDER,
            _ => copy::SAVED_VALUE_PLACEHOLDER,
        }
    }

    pub(super) fn of(query: &PrQuery) -> Option<(Self, String)> {
        let flag = match query {
            PrQuery::HasConflict(value) => Some((Self::HasConflict, *value)),
            PrQuery::IsStacked(value) => Some((Self::IsStacked, *value)),
            PrQuery::IsDraft(value) => Some((Self::IsDraft, *value)),
            PrQuery::HasAssignee(value) => Some((Self::HasAssignee, *value)),
            PrQuery::HasLabel(value) => Some((Self::HasLabel, *value)),
            _ => None,
        };
        if let Some((field, value)) = flag {
            return Some((field, value.to_string()));
        }
        let atom = atom_of(query).filter(|atom| !atom.flipped)?;
        Self::ORDERED
            .into_iter()
            .find(
                |field| matches!(field.shape(), Shape::Named(name) if name == atom.qualifier.name),
            )
            .filter(|field| *field != Self::State || STATE_VALUES.contains(&atom.value.as_str()))
            .map(|field| (field, atom.value))
    }

    pub(super) fn query(self, value: &str) -> Result<PrQuery> {
        match self.shape() {
            Shape::Flag(make) => Ok(make(boolean(value)?)),
            Shape::Named(name) => match qualifier(name).map(|row| row.build_checked(value)) {
                Some(Built::Query(query))
                    if self != Self::State || STATE_VALUES.contains(&value) =>
                {
                    Ok(query)
                }
                _ if self == Self::State => Err(invalid(copy::SAVED_STATE_INVALID.as_str())),
                _ => Err(invalid(copy::SAVED_VALUE_INVALID.as_str())),
            },
        }
    }
}

fn rejection_detail(reason: &SavedPrViewRejectionReason) -> String {
    match reason {
        SavedPrViewRejectionReason::UnsupportedPredicate { predicate } => predicate.clone(),
        SavedPrViewRejectionReason::Undecodable { detail } => detail.clone(),
    }
}

pub(super) fn checked_name(name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() {
        return Err(invalid(copy::SAVED_NAME_REQUIRED.as_str()));
    }
    if name.chars().count() > SAVED_NAME_MAX_CHARS {
        return Err(invalid(&copy::saved_name_too_long(SAVED_NAME_MAX_CHARS)));
    }
    Ok(name.to_owned())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InvalidLabel {
    Field(String),
    Unnamed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidClause {
    pub label: InvalidLabel,
    pub json: String,
}

impl InvalidClause {
    fn of(member: &Value) -> Self {
        let field = member.as_object().and_then(|object| object.keys().next());
        let label = match field {
            Some(name) => InvalidLabel::Field(name.clone()),
            None => InvalidLabel::Unnamed,
        };
        Self { label, json: member.to_string() }
    }

    fn refusal(&self) -> Error {
        match &self.label {
            InvalidLabel::Field(name) => invalid(&copy::saved_unsupported_condition(name)),
            InvalidLabel::Unnamed => invalid(copy::SAVED_INVALID_CLAUSE.as_str()),
        }
    }

    fn unnamed(json: &str) -> Self {
        Self { label: InvalidLabel::Unnamed, json: json.to_owned() }
    }
}

pub(super) fn boolean(value: &str) -> Result<bool> {
    value.parse::<bool>().map_err(|_| invalid(copy::SAVED_BOOLEAN_INVALID.as_str()))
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
        FilterChipTarget::Clause(_) => return Err(invalid(copy::SAVED_CLAUSE_MISSING.as_str())),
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
    previewed: Option<(PrQuery, SavedPrViewMatchPreview)>,
    pub invalid: Vec<InvalidClause>,
}

impl ViewEditor {
    fn seeded(sort_order: i32, filter: &PrInboxFilter) -> Result<Self> {
        let (any, mut clauses) = decompose(filter.query.as_ref())
            .ok_or_else(|| invalid(copy::PR_FILTER_NOT_EDITABLE.as_str()))?;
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
            previewed: None,
            invalid: Vec::new(),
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
            previewed: None,
            invalid: Vec::new(),
        })
    }

    fn repairing(rejected: &SavedPrViewRejectionDto) -> Result<(Self, Vec<Error>)> {
        let text = rejected
            .filter_json
            .as_deref()
            .ok_or_else(|| invalid(copy::SAVED_RAW_UNAVAILABLE.as_str()))?;
        let mut editor = Self {
            id: Some(rejected.id.clone()),
            sort_order: rejected.sort_order,
            name: rejected.name.clone(),
            raw: None,
            any: false,
            clauses: Vec::new(),
            menu: None,
            previewed: None,
            invalid: Vec::new(),
        };
        let root = match serde_json::from_str::<Value>(text) {
            Ok(Value::Object(map)) => map,
            Ok(_) => {
                editor.raw = Some(text.to_owned());
                editor.invalid.push(InvalidClause::unnamed(text));
                return Ok((editor, Vec::new()));
            }
            Err(error) => return Err(Error::Validation { reason: error.to_string() }),
        };
        editor.any = root.contains_key(OR_KEY);
        let members = match root.get(AND_KEY).or_else(|| root.get(OR_KEY)).cloned() {
            Some(Value::Array(members)) => members,
            Some(other) => {
                editor.invalid.push(InvalidClause::of(&other));
                Vec::new()
            }
            None => vec![Value::Object(root)],
        };
        let mut reasons = Vec::new();
        for member in members {
            let entry = InvalidClause::of(&member);
            match serde_json::from_value::<PrQuery>(member) {
                Ok(query) => match Clause::from_query(&query) {
                    Some(clause) => editor.clauses.push(clause),
                    None => {
                        reasons.push(entry.refusal());
                        editor.invalid.push(entry);
                    }
                },
                Err(error) => {
                    reasons.push(Error::Validation { reason: error.to_string() });
                    editor.invalid.push(entry);
                }
            }
        }
        Ok((editor, reasons))
    }

    pub fn remove_invalid(&mut self, index: usize) -> Result<()> {
        if index >= self.invalid.len() {
            return Err(invalid(copy::SAVED_CLAUSE_MISSING.as_str()));
        }
        self.invalid.remove(index);
        Ok(())
    }

    pub fn repair_invalid(&mut self, index: usize) -> Result<()> {
        let entry =
            self.invalid.get(index).ok_or_else(|| invalid(copy::SAVED_CLAUSE_MISSING.as_str()))?;
        let query = serde_json::from_str::<PrQuery>(&entry.json)
            .map_err(|error| Error::Validation { reason: error.to_string() })?;
        let clause = Clause::from_query(&query).ok_or_else(|| entry.refusal())?;
        self.invalid.remove(index);
        self.clauses.push(clause);
        Ok(())
    }

    pub fn record_preview(&mut self, query: PrQuery, found: SavedPrViewMatchPreview) {
        self.previewed = Some((query, found));
    }

    pub fn current_preview(&self) -> Option<SavedPrViewMatchPreview> {
        let (query, found) = self.previewed.as_ref()?;
        matches!(self.query(), Ok(ref current) if current == query).then_some(*found)
    }

    pub fn can_save(&self) -> bool {
        self.invalid.is_empty() && self.current_preview().is_some()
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
        self.clauses.get_mut(index).ok_or_else(|| invalid(copy::SAVED_CLAUSE_MISSING.as_str()))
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
        combine(self.any, built).ok_or_else(|| invalid(copy::SAVED_NO_CLAUSES.as_str()))
    }

    fn input(&self) -> Result<SavedPrViewInput> {
        if !self.invalid.is_empty() {
            return Err(invalid(copy::SAVED_INVALID_CLAUSES_PENDING.as_str()));
        }
        let filter = self.query()?;
        if !matches!(self.previewed, Some((ref previewed, _)) if *previewed == filter) {
            return Err(invalid(copy::SAVED_PREVIEW_REQUIRED.as_str()));
        }
        Ok(SavedPrViewInput {
            id: self.id.clone(),
            name: checked_name(&self.name)?,
            filter,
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
    draft_includes_drafts: bool,
    applied: Option<(SavedKind, String)>,
    active: usize,
}

impl SavedPullRequests {
    pub fn apply_snapshot(&mut self, snapshot: SavedSnapshot) -> Vec<(String, String, String)> {
        let filters = snapshot
            .rejected_filters
            .iter()
            .map(|rejected| (SavedKind::Filter, &rejected.id, &rejected.name, &rejected.reason));
        let views = snapshot
            .rejected_views
            .iter()
            .map(|rejected| (SavedKind::View, &rejected.id, &rejected.name, &rejected.reason));
        let notices = filters
            .chain(views)
            .map(|(kind, id, name, reason)| {
                (format!("{}-{id}", kind.slug()), kind.rejected(name), rejection_detail(reason))
            })
            .collect();
        self.snapshot = snapshot;
        self.active = 0;
        notices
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
        self.snapshot.accounts.first().map(String::as_str)
    }

    pub fn account_for_view(&self, id: Option<&str>) -> Option<&str> {
        match id {
            Some(id) => self.snapshot.owners.get(id).map(String::as_str),
            None => self.account_id(),
        }
    }

    pub fn editing_view_id(&self) -> Option<&str> {
        self.editor.as_ref().and_then(|editor| editor.id.as_deref())
    }

    pub fn focused(&self) -> Option<SavedField> {
        self.focus.current()
    }

    pub fn focus(&mut self, field: Option<SavedField>) {
        self.focus.set(field);
    }

    pub fn claims_key(&self, key: &str) -> bool {
        match self.focused() {
            Some(SavedField::List) => [KEY_DOWN, KEY_UP, KEY_ENTER, KEY_ESCAPE].contains(&key),
            field => field.is_some(),
        }
    }

    pub fn release_list(&mut self) {
        if self.focused() == Some(SavedField::List) {
            self.focus(None);
        }
    }

    pub fn reclaim_list(&mut self) {
        if self.focused().is_none() && !self.rows(SavedKind::View).is_empty() {
            self.focus(Some(SavedField::List));
        }
    }

    pub fn text(&self, field: SavedField) -> Option<&str> {
        match (field, self.draft.as_ref().or(self.editor.as_ref())) {
            (SavedField::List, _) => None,
            (SavedField::FilterName, _) => self.naming.as_deref(),
            (SavedField::ViewName, Some(editor)) => Some(&editor.name),
            (SavedField::Raw, Some(editor)) => editor.raw.as_deref(),
            (SavedField::ClauseValue(index), Some(editor)) => {
                editor.clauses.get(index).map(|clause| clause.value.as_str())
            }
            (SavedField::InvalidClause(index), Some(editor)) => {
                editor.invalid.get(index).map(|entry| entry.json.as_str())
            }
            (_, None) => None,
        }
    }

    pub fn set_text(&mut self, field: SavedField, text: String) -> Result<()> {
        let text = match field {
            SavedField::FilterName | SavedField::ViewName => {
                text.chars().take(SAVED_NAME_MAX_CHARS).collect()
            }
            _ => text,
        };
        let slot = match (field, self.draft.as_mut().or(self.editor.as_mut())) {
            (SavedField::List, _) => None,
            (SavedField::FilterName, _) => self.naming.as_mut(),
            (SavedField::ViewName, Some(editor)) => Some(&mut editor.name),
            (SavedField::Raw, Some(editor)) => editor.raw.as_mut(),
            (SavedField::ClauseValue(index), Some(editor)) => {
                editor.clauses.get_mut(index).map(|clause| &mut clause.value)
            }
            (SavedField::InvalidClause(index), Some(editor)) => {
                editor.invalid.get_mut(index).map(|entry| &mut entry.json)
            }
            (_, None) => None,
        };
        *slot.ok_or_else(|| invalid(copy::SAVED_FIELD_MISSING.as_str()))? = text;
        Ok(())
    }

    pub fn rows(&self, kind: SavedKind) -> Vec<SavedRow> {
        match kind {
            SavedKind::Filter => self
                .snapshot
                .filters
                .iter()
                .map(|filter| {
                    let detail = if filter.filter.include_drafts {
                        String::new()
                    } else {
                        copy::SAVED_DRAFTS_HIDDEN.to_owned()
                    };
                    SavedRow::listed(&filter.id, &filter.name, detail, false)
                })
                .chain(self.snapshot.rejected_filters.iter().map(|rejected| {
                    SavedRow::rejected(&rejected.id, &rejected.name, &rejected.reason)
                }))
                .collect(),
            SavedKind::View => self.view_rows(),
        }
    }

    fn view_rows(&self) -> Vec<SavedRow> {
        let evaluable = self.snapshot.views.iter().map(|entry| {
            let count = match &entry.matches {
                Ok(matches) => copy::saved_match_count(matches.matched, matches.truncated),
                Err(_) => copy::SAVED_MATCH_UNAVAILABLE.to_owned(),
            };
            let row = SavedRow {
                count: Some(count),
                ..SavedRow::listed(&entry.view.id, &entry.view.name, String::new(), true)
            };
            (entry.view.sort_order, row)
        });
        let rejected = self.snapshot.rejected_views.iter().map(|rejected| {
            let editable = rejected.filter_json.is_some();
            let row = SavedRow {
                editable,
                ..SavedRow::rejected(&rejected.id, &rejected.name, &rejected.reason)
            };
            (rejected.sort_order, row)
        });
        let mut ordered: Vec<(Option<usize>, i32, SavedRow)> = evaluable
            .chain(rejected)
            .map(|(order, row)| (self.owner_rank(&row.id), order, row))
            .collect();
        ordered.sort_by(|(left_rank, left_order, left), (right_rank, right_order, right)| {
            left_rank
                .cmp(right_rank)
                .then_with(|| left_order.cmp(right_order))
                .then_with(|| left.id.cmp(&right.id))
        });
        let reorderable = !self.snapshot.views_truncated;
        let ranks: Vec<Option<usize>> = ordered.iter().map(|(rank, ..)| *rank).collect();
        ordered
            .into_iter()
            .enumerate()
            .map(|(index, (rank, _, row))| SavedRow {
                can_move_up: reorderable
                    && index.checked_sub(1).is_some_and(|before| ranks.get(before) == Some(&rank)),
                can_move_down: reorderable && ranks.get(index + 1) == Some(&rank),
                ..row
            })
            .collect()
    }

    fn owner_rank(&self, view_id: &str) -> Option<usize> {
        let owner = self.snapshot.owners.get(view_id)?;
        self.snapshot.accounts.iter().position(|account| account == owner)
    }

    pub fn moved_order(&self, id: &str, direction: ViewMove) -> Result<Vec<String>> {
        let owner = self
            .snapshot
            .owners
            .get(id)
            .ok_or_else(|| invalid(copy::SAVED_VIEW_MISSING.as_str()))?;
        let mut ids: Vec<String> = self
            .view_rows()
            .into_iter()
            .map(|row| row.id)
            .filter(|candidate| self.snapshot.owners.get(candidate) == Some(owner))
            .collect();
        if self.snapshot.views_truncated || ids.len() < 2 {
            return Err(invalid(copy::SAVED_NOT_REORDERABLE.as_str()));
        }
        let from = ids
            .iter()
            .position(|candidate| candidate == id)
            .ok_or_else(|| invalid(copy::SAVED_VIEW_MISSING.as_str()))?;
        let to = match direction {
            ViewMove::Up => from.checked_sub(1),
            ViewMove::Down => Some(from + 1).filter(|target| *target < ids.len()),
        }
        .ok_or_else(|| invalid(copy::SAVED_MOVE_OUT_OF_RANGE.as_str()))?;
        let moved = ids.remove(from);
        ids.insert(to, moved);
        Ok(ids)
    }

    pub fn applied(&self) -> Option<&(SavedKind, String)> {
        self.applied.as_ref()
    }

    pub fn set_applied(&mut self, applied: Option<(SavedKind, String)>) {
        self.applied = applied;
    }

    pub fn view_count(&self) -> usize {
        self.snapshot.views.len() + self.snapshot.rejected_views.len()
    }

    pub fn active_index(&self) -> usize {
        self.active
    }

    pub fn move_cursor_to(&mut self, id: &str) {
        if let Some(index) = self.view_rows().iter().position(|row| row.id == id) {
            self.active = index;
        }
    }

    pub fn step_active(&mut self, direction: ViewMove) {
        let last = self.view_count().saturating_sub(1);
        self.active = match direction {
            ViewMove::Up => self.active.saturating_sub(1),
            ViewMove::Down => (self.active + 1).min(last),
        };
    }

    pub fn active_row(&self) -> Option<SavedRow> {
        self.view_rows().into_iter().nth(self.active)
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

    pub fn dialog_open(&self) -> bool {
        self.naming.is_some() || self.editor.is_some() || self.confirming.is_some()
    }

    pub fn begin_naming(&mut self) {
        self.editor = None;
        self.confirming = None;
        self.naming = Some(String::new());
        self.focus.set(Some(SavedField::FilterName));
    }

    pub fn cancel_naming(&mut self) {
        self.naming = None;
        self.focus.set(None);
    }

    pub fn filter_input(&self, filter: PrInboxFilter) -> Result<SavedPrInboxFilterInput> {
        let name = checked_name(
            self.naming.as_deref().ok_or_else(|| invalid(copy::SAVED_NAME_REQUIRED.as_str()))?,
        )?;
        let sort_order = i32::try_from(self.snapshot.filters.len())
            .map_err(|_| invalid(copy::SAVED_ORDER_UNREPRESENTABLE.as_str()))?;
        Ok(SavedPrInboxFilterInput { id: None, name, filter, sort_order })
    }

    pub fn confirming(&self) -> Option<&(SavedKind, String)> {
        self.confirming.as_ref()
    }

    pub fn ask_delete(&mut self, kind: SavedKind, id: String) {
        self.editor = None;
        self.naming = None;
        self.confirming = Some((kind, id));
    }

    pub fn take_confirmed(&mut self) -> Option<(SavedKind, String)> {
        self.confirming.take()
    }

    pub fn editor(&self) -> Option<&ViewEditor> {
        self.editor.as_ref()
    }

    pub fn editor_required(&mut self) -> Result<&mut ViewEditor> {
        self.editor.as_mut().ok_or_else(|| invalid(copy::SAVED_VIEW_MISSING.as_str()))
    }

    pub fn begin_view(&mut self, seed: &PrInboxFilter) -> Result<()> {
        let sort_order = i32::try_from(self.snapshot.views.len())
            .map_err(|_| invalid(copy::SAVED_ORDER_UNREPRESENTABLE.as_str()))?;
        self.editor = Some(ViewEditor::seeded(sort_order, seed)?);
        self.naming = None;
        self.confirming = None;
        self.focus.set(Some(SavedField::ViewName));
        Ok(())
    }

    pub fn draft(&self) -> Option<&ViewEditor> {
        self.draft.as_ref()
    }

    pub fn open_filters(&mut self, filter: &PrInboxFilter) -> Result<()> {
        self.draft = Some(ViewEditor::seeded(0, filter)?);
        self.draft_includes_drafts = filter.include_drafts;
        Ok(())
    }

    pub fn draft_includes_drafts(&self) -> bool {
        self.draft_includes_drafts
    }

    pub fn toggle_draft_drafts(&mut self) {
        self.draft_includes_drafts = !self.draft_includes_drafts;
    }

    pub fn close_filters(&mut self) {
        self.draft = None;
    }

    pub fn draft_filter(&self) -> Result<PrInboxFilter> {
        self.draft
            .as_ref()
            .ok_or_else(|| invalid(copy::SAVED_VIEW_MISSING.as_str()))?
            .filter(self.draft_includes_drafts)
    }

    pub fn clause_editor(&mut self) -> Result<&mut ViewEditor> {
        self.draft
            .as_mut()
            .or(self.editor.as_mut())
            .ok_or_else(|| invalid(copy::SAVED_VIEW_MISSING.as_str()))
    }

    pub fn edit_view(&mut self, id: &str) -> Result<Vec<Error>> {
        let (editor, reasons) = match self.snapshot.views.iter().find(|entry| entry.view.id == id) {
            Some(entry) => (ViewEditor::existing(&entry.view)?, Vec::new()),
            None => ViewEditor::repairing(
                self.snapshot
                    .rejected_views
                    .iter()
                    .find(|rejected| rejected.id == id)
                    .ok_or_else(|| invalid(copy::SAVED_VIEW_MISSING.as_str()))?,
            )?,
        };
        self.editor = Some(editor);
        self.focus.set(Some(SavedField::ViewName));
        Ok(reasons)
    }

    pub fn close_editor(&mut self) {
        self.editor = None;
        self.focus.set(None);
    }

    pub fn view_input(&self) -> Result<SavedPrViewInput> {
        self.editor.as_ref().ok_or_else(|| invalid(copy::SAVED_VIEW_MISSING.as_str()))?.input()
    }
}
