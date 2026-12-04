use std::cmp::Reverse;
use std::collections::BTreeSet;
use std::rc::Rc;

use git_engine::validated_branch_name;
use gitvane_core::stack_plan::{StackNameFault, layer_bases, layer_branch, stack_name_fault};
use store::{StackPlanDraft, StackPlanLayer, StackPlanLayerSource};

use crate::copy;

pub const PLAN_COMMIT_CANDIDATES: usize = 32;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacedCommit {
    pub index: usize,
    pub short: String,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanCommit {
    pub oid: String,
    pub placed: Option<PlacedCommit>,
}

pub struct PlanContext<'a> {
    pub branches: Vec<&'a str>,
    pub commits: Vec<PlanCommit>,
    pub owned: BTreeSet<&'a str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanSourceKind {
    Existing,
    Commits,
    Empty,
}

impl PlanSourceKind {
    pub const ALL: [Self; 3] = [Self::Existing, Self::Commits, Self::Empty];

    pub fn label(self) -> &'static str {
        match self {
            Self::Existing => copy::STACK_PLAN_SOURCE_EXISTING,
            Self::Commits => copy::STACK_PLAN_SOURCE_COMMITS,
            Self::Empty => copy::STACK_PLAN_SOURCE_EMPTY,
        }
    }

    fn of(source: &StackPlanLayerSource) -> Self {
        match source {
            StackPlanLayerSource::Existing { .. } => Self::Existing,
            StackPlanLayerSource::Commits { .. } => Self::Commits,
            StackPlanLayerSource::Empty => Self::Empty,
        }
    }

    fn source(self) -> StackPlanLayerSource {
        match self {
            Self::Existing => StackPlanLayerSource::Existing { branch: String::new() },
            Self::Commits => StackPlanLayerSource::Commits { oids: Vec::new() },
            Self::Empty => StackPlanLayerSource::Empty,
        }
    }
}

#[derive(Debug, Clone)]
pub enum StackPlanAction {
    Open,
    Close,
    SetName(String),
    AddLayer,
    RemoveLayer(usize),
    MoveUp(usize),
    MoveDown(usize),
    SetSource(usize, PlanSourceKind),
    SetBranchName(usize, String),
    SetTitle(usize, String),
    TogglePicker(usize),
    PickBranch(usize, String),
    ToggleCommit(usize, String),
    RequestDiscard,
    CancelDiscard,
    ConfirmDiscard,
    Create,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanIssue {
    NameMissing,
    NameTooLong,
    NameInvalid,
    BranchMissing,
    BranchInvalid,
    BranchDuplicate,
    BranchExists,
    BranchGone,
    BranchInStack,
    CommitsMissing,
}

impl PlanIssue {
    pub fn line(self) -> &'static str {
        match self {
            Self::NameMissing => copy::STACK_PLAN_NAME_MISSING,
            Self::NameTooLong => copy::STACK_PLAN_NAME_TOO_LONG,
            Self::NameInvalid => copy::STACK_PLAN_NAME_INVALID,
            Self::BranchMissing => copy::STACK_PLAN_BRANCH_MISSING,
            Self::BranchInvalid => copy::STACK_PLAN_BRANCH_INVALID,
            Self::BranchDuplicate => copy::STACK_PLAN_BRANCH_DUPLICATE,
            Self::BranchExists => copy::STACK_PLAN_BRANCH_EXISTS,
            Self::BranchGone => copy::STACK_PLAN_BRANCH_GONE,
            Self::BranchInStack => copy::STACK_PLAN_BRANCH_IN_STACK,
            Self::CommitsMissing => copy::STACK_PLAN_COMMITS_MISSING,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum PlanField {
    Name,
    Layer(u64),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlanEffect {
    Unchanged,
    Edited,
    Load,
    ResolveTrunk,
    Discard,
    Create,
    Refused(&'static str),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveNext {
    Again,
    Create,
    Idle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum PlanLoad {
    #[default]
    Idle,
    Loading,
    Loaded,
    Failed,
}

pub struct PlanCommitRow {
    pub oid: String,
    pub label: String,
    pub selected: bool,
}

pub struct PlanLayerView {
    pub id: u64,
    pub number: usize,
    pub kind: PlanSourceKind,
    pub branch_name: String,
    pub title: String,
    pub base: String,
    pub picked_branch: String,
    pub branch_choices: Rc<[String]>,
    pub picker_open: bool,
    pub commits: Vec<PlanCommitRow>,
    pub issue: Option<PlanIssue>,
    pub issue_shown: bool,
    pub first: bool,
    pub last: bool,
}

pub struct StackPlanView {
    pub name: String,
    pub name_issue: Option<PlanIssue>,
    pub layers: Vec<PlanLayerView>,
    pub ready: bool,
    pub creating: bool,
    pub confirming_discard: bool,
}

#[derive(Debug, Default)]
pub struct StackPlanModel {
    draft: Option<StackPlanDraft>,
    open: bool,
    persisted: bool,
    confirming_discard: bool,
    picker: Option<usize>,
    trunk: String,
    load: PlanLoad,
    open_requested: bool,
    saving: bool,
    dirty: bool,
    create_after_save: bool,
    creating: bool,
    touched: BTreeSet<PlanField>,
}

fn stack_name_issue(name: &str) -> Option<PlanIssue> {
    stack_name_fault(name).map(|fault| match fault {
        StackNameFault::Missing => PlanIssue::NameMissing,
        StackNameFault::TooLong => PlanIssue::NameTooLong,
        StackNameFault::Controls => PlanIssue::NameInvalid,
    })
}

fn layer_issue(
    layer: &StackPlanLayer,
    position: usize,
    layers: &[StackPlanLayer],
    context: &PlanContext<'_>,
) -> Option<PlanIssue> {
    let branch = layer_branch(layer);
    if branch.is_empty() {
        return Some(PlanIssue::BranchMissing);
    }
    let existing = matches!(layer.source, StackPlanLayerSource::Existing { .. });
    let known = context.branches.contains(&branch);
    let duplicate = layers
        .iter()
        .enumerate()
        .any(|(other, candidate)| other != position && layer_branch(candidate) == branch);
    if duplicate {
        Some(PlanIssue::BranchDuplicate)
    } else if !existing && validated_branch_name(branch).is_err() {
        Some(PlanIssue::BranchInvalid)
    } else if existing && !known {
        Some(PlanIssue::BranchGone)
    } else if !existing && known {
        Some(PlanIssue::BranchExists)
    } else if context.owned.contains(branch) {
        Some(PlanIssue::BranchInStack)
    } else if matches!(&layer.source, StackPlanLayerSource::Commits { oids } if oids.is_empty()) {
        Some(PlanIssue::CommitsMissing)
    } else {
        None
    }
}

impl StackPlanModel {
    pub fn has_draft(&self) -> bool {
        self.persisted
    }

    pub fn begin_load(&mut self) -> bool {
        let idle = self.load == PlanLoad::Idle;
        if idle {
            self.load = PlanLoad::Loading;
        }
        idle
    }

    pub fn loaded(&mut self, draft: Option<StackPlanDraft>) -> PlanEffect {
        self.load = PlanLoad::Loaded;
        self.persisted = draft.is_some();
        self.draft = draft;
        match std::mem::take(&mut self.open_requested) {
            true => PlanEffect::ResolveTrunk,
            false => PlanEffect::Unchanged,
        }
    }

    pub fn load_failed(&mut self) {
        self.load = PlanLoad::Failed;
        self.open_requested = false;
    }

    fn request_open(&mut self) -> PlanEffect {
        if self.load == PlanLoad::Loaded {
            return PlanEffect::ResolveTrunk;
        }
        self.open_requested = true;
        if self.load == PlanLoad::Failed {
            self.load = PlanLoad::Idle;
        }
        PlanEffect::Load
    }

    pub fn opened(&mut self, trunk: String) {
        self.trunk = trunk;
        self.open = true;
        if self.draft.is_none() {
            self.draft =
                Some(StackPlanDraft { display_name: String::new(), layers: vec![blank_layer(1)] });
        }
    }

    fn close(&mut self) {
        self.open = false;
        self.picker = None;
        self.confirming_discard = false;
    }

    pub fn finish_discard(&mut self) {
        self.close();
        self.draft = None;
        self.persisted = false;
        self.touched.clear();
    }

    pub fn begin_create(&mut self) -> bool {
        let starting = !self.creating;
        if starting {
            self.creating = true;
        }
        starting
    }

    pub fn finish_create(&mut self, created: bool) {
        self.creating = false;
        if created {
            self.finish_discard();
        }
    }

    pub fn begin_save(&mut self) -> Option<StackPlanDraft> {
        if self.saving || !self.dirty {
            return None;
        }
        let draft = self.draft.clone()?;
        self.saving = true;
        self.dirty = false;
        Some(draft)
    }

    pub fn finish_save(&mut self) -> SaveNext {
        self.saving = false;
        self.persisted = true;
        if self.dirty {
            SaveNext::Again
        } else if std::mem::take(&mut self.create_after_save) {
            SaveNext::Create
        } else {
            SaveNext::Idle
        }
    }

    pub fn save_failed(&mut self) {
        self.saving = false;
        self.dirty = true;
        self.create_after_save = false;
    }

    pub fn defer_create(&mut self) {
        self.create_after_save = true;
    }

    pub fn issues(&self, context: &PlanContext<'_>) -> (Option<PlanIssue>, Vec<Option<PlanIssue>>) {
        match &self.draft {
            Some(draft) => (
                stack_name_issue(&draft.display_name),
                draft
                    .layers
                    .iter()
                    .enumerate()
                    .map(|(position, layer)| layer_issue(layer, position, &draft.layers, context))
                    .collect(),
            ),
            None => (None, Vec::new()),
        }
    }

    pub fn ready(&self, context: &PlanContext<'_>) -> bool {
        let (name, layers) = self.issues(context);
        self.draft.is_some() && name.is_none() && layers.iter().all(Option::is_none)
    }

    fn fill_titles(&mut self) {
        if let Some(draft) = &mut self.draft {
            for layer in &mut draft.layers {
                if layer.title.trim().is_empty() {
                    layer.title = layer_branch(layer).to_owned();
                }
            }
        }
    }

    fn touch_all(&mut self) {
        let Some(draft) = &self.draft else {
            return;
        };
        self.touched.insert(PlanField::Name);
        self.touched.extend(draft.layers.iter().map(|layer| PlanField::Layer(layer.id)));
    }

    pub fn view(&self, context: &PlanContext<'_>) -> Option<StackPlanView> {
        let draft = self.draft.as_ref().filter(|_| self.open)?;
        let (name_issue, issues) = self.issues(context);
        let ready = name_issue.is_none() && issues.iter().all(Option::is_none);
        let bases = layer_bases(&self.trunk, &draft.layers);
        let count = draft.layers.len();
        let choices: Rc<[String]> =
            context.branches.iter().map(|name| (*name).to_owned()).collect();
        let layers = draft
            .layers
            .iter()
            .enumerate()
            .zip(issues)
            .zip(bases)
            .map(|(((position, layer), issue), base)| {
                let picked: &[String] = match &layer.source {
                    StackPlanLayerSource::Commits { oids } => oids,
                    StackPlanLayerSource::Existing { .. } | StackPlanLayerSource::Empty => &[],
                };
                PlanLayerView {
                    id: layer.id,
                    number: position + 1,
                    kind: PlanSourceKind::of(&layer.source),
                    branch_name: layer.branch_name.clone(),
                    title: layer.title.clone(),
                    base: base.to_owned(),
                    picked_branch: match &layer.source {
                        StackPlanLayerSource::Existing { branch } => branch.clone(),
                        StackPlanLayerSource::Commits { .. } | StackPlanLayerSource::Empty => {
                            String::new()
                        }
                    },
                    branch_choices: Rc::clone(&choices),
                    picker_open: self.picker == Some(position),
                    commits: context
                        .commits
                        .iter()
                        .map(|commit| PlanCommitRow {
                            oid: commit.oid.clone(),
                            label: commit.label(),
                            selected: picked.contains(&commit.oid),
                        })
                        .collect(),
                    issue,
                    issue_shown: self.touched.contains(&PlanField::Layer(layer.id)),
                    first: position == 0,
                    last: position + 1 == count,
                }
            })
            .collect();
        Some(StackPlanView {
            name: draft.display_name.clone(),
            name_issue: name_issue.filter(|_| self.touched.contains(&PlanField::Name)),
            layers,
            ready,
            creating: self.creating,
            confirming_discard: self.confirming_discard,
        })
    }

    pub fn apply(&mut self, action: StackPlanAction, context: &PlanContext<'_>) -> PlanEffect {
        match action {
            StackPlanAction::Open => self.request_open(),
            StackPlanAction::Close => {
                self.close();
                PlanEffect::Unchanged
            }
            StackPlanAction::RequestDiscard => {
                self.confirming_discard = true;
                PlanEffect::Unchanged
            }
            StackPlanAction::CancelDiscard => {
                self.confirming_discard = false;
                PlanEffect::Unchanged
            }
            StackPlanAction::ConfirmDiscard => {
                self.confirming_discard = false;
                PlanEffect::Discard
            }
            StackPlanAction::Create => {
                if !self.ready(context) {
                    self.touch_all();
                    return PlanEffect::Refused(copy::STACK_PLAN_NOT_READY);
                }
                self.fill_titles();
                self.dirty = true;
                PlanEffect::Create
            }
            edit => self.edit(edit, context),
        }
    }

    fn edit(&mut self, action: StackPlanAction, context: &PlanContext<'_>) -> PlanEffect {
        let Some(draft) = &mut self.draft else {
            return PlanEffect::Unchanged;
        };
        let count = draft.layers.len();
        let touching = match &action {
            StackPlanAction::SetName(_) => Some(PlanField::Name),
            StackPlanAction::SetSource(index, _)
            | StackPlanAction::SetBranchName(index, _)
            | StackPlanAction::PickBranch(index, _)
            | StackPlanAction::ToggleCommit(index, _) => {
                draft.layers.get(*index).map(|layer| PlanField::Layer(layer.id))
            }
            _ => None,
        };
        let edited = match action {
            StackPlanAction::SetName(name) => {
                draft.display_name = name;
                true
            }
            StackPlanAction::AddLayer => {
                let next = draft.layers.iter().fold(1, |next, layer| next.max(layer.id + 1));
                draft.layers.push(blank_layer(next));
                true
            }
            StackPlanAction::RemoveLayer(_) if count == 1 => {
                return PlanEffect::Refused(copy::STACK_PLAN_LAST_LAYER);
            }
            StackPlanAction::RemoveLayer(index) if index < count => {
                let removed = draft.layers.remove(index);
                self.touched.remove(&PlanField::Layer(removed.id));
                self.picker = None;
                true
            }
            StackPlanAction::MoveUp(index) if index > 0 && index < count => {
                draft.layers.swap(index - 1, index);
                self.picker = None;
                true
            }
            StackPlanAction::MoveDown(index) if index + 1 < count => {
                draft.layers.swap(index, index + 1);
                self.picker = None;
                true
            }
            StackPlanAction::TogglePicker(index) => {
                self.picker = (self.picker != Some(index)).then_some(index);
                false
            }
            StackPlanAction::SetSource(index, kind) => {
                self.picker = None;
                edit_layer(draft, index, |layer| {
                    let changed = PlanSourceKind::of(&layer.source) != kind;
                    if changed {
                        layer.source = kind.source();
                        layer.branch_name.clear();
                    }
                    changed
                })
            }
            StackPlanAction::SetBranchName(index, name) => edit_layer(draft, index, |layer| {
                layer.branch_name = name;
                true
            }),
            StackPlanAction::SetTitle(index, title) => edit_layer(draft, index, |layer| {
                layer.title = title;
                true
            }),
            StackPlanAction::PickBranch(index, branch) => {
                self.picker = None;
                edit_layer(draft, index, |layer| {
                    if layer.title.trim().is_empty() {
                        layer.title.clone_from(&branch);
                    }
                    layer.branch_name.clone_from(&branch);
                    layer.source = StackPlanLayerSource::Existing { branch };
                    true
                })
            }
            StackPlanAction::ToggleCommit(index, oid) => edit_layer(draft, index, |layer| {
                let StackPlanLayerSource::Commits { oids } = &mut layer.source else {
                    return false;
                };
                match oids.iter().position(|picked| *picked == oid) {
                    Some(position) => {
                        oids.remove(position);
                    }
                    None => oids.push(oid),
                }
                oids.sort_by_key(|picked| context.history_index(picked).map(Reverse));
                if layer.title.trim().is_empty()
                    && let Some(first) = oids.first()
                    && let Some(placed) = context.placed(first)
                {
                    layer.title.clone_from(&placed.summary);
                }
                true
            }),
            StackPlanAction::Open
            | StackPlanAction::Close
            | StackPlanAction::RequestDiscard
            | StackPlanAction::CancelDiscard
            | StackPlanAction::ConfirmDiscard
            | StackPlanAction::Create
            | StackPlanAction::RemoveLayer(_)
            | StackPlanAction::MoveUp(_)
            | StackPlanAction::MoveDown(_) => false,
        };
        self.dirty |= edited;
        if edited {
            self.touched.extend(touching);
        }
        match edited {
            true => PlanEffect::Edited,
            false => PlanEffect::Unchanged,
        }
    }

    pub fn picked_oids(&self) -> Vec<&str> {
        let layers = self.draft.iter().flat_map(|draft| draft.layers.iter());
        layers
            .filter_map(|layer| match &layer.source {
                StackPlanLayerSource::Commits { oids } => Some(oids),
                StackPlanLayerSource::Existing { .. } | StackPlanLayerSource::Empty => None,
            })
            .flatten()
            .map(String::as_str)
            .collect()
    }
}

fn edit_layer(
    draft: &mut StackPlanDraft,
    index: usize,
    edit: impl FnOnce(&mut StackPlanLayer) -> bool,
) -> bool {
    draft.layers.get_mut(index).is_some_and(edit)
}

impl PlanContext<'_> {
    fn placed(&self, oid: &str) -> Option<&PlacedCommit> {
        self.commits.iter().find(|commit| commit.oid == oid)?.placed.as_ref()
    }

    fn history_index(&self, oid: &str) -> Option<usize> {
        self.placed(oid).map(|placed| placed.index)
    }
}

impl PlanCommit {
    fn label(&self) -> String {
        match &self.placed {
            Some(placed) => format!("{} {}", placed.short, placed.summary),
            None => self.oid.clone(),
        }
    }
}

fn blank_layer(id: u64) -> StackPlanLayer {
    StackPlanLayer {
        id,
        branch_name: String::new(),
        title: String::new(),
        source: StackPlanLayerSource::Empty,
    }
}
