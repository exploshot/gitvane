use std::cmp::Reverse;
use std::collections::BTreeSet;
use std::rc::Rc;
use texts::errors::shown;

use gitvane_core::stack_plan::{
    PlanSeed, layer_bases, layer_branch, layer_faults, seeded_draft, stack_name_fault,
};
use shared_errors::Result;
use shared_types::{BranchRef, RefKind};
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

super::enum_metadata! {
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum PlanSourceKind {
        Existing => (
            copy::STACK_PLAN_SOURCE_EXISTING.as_str(),
            StackPlanLayerSource::Existing { branch: String::new() },
        ),
        Commits => (
            copy::STACK_PLAN_SOURCE_COMMITS.as_str(),
            StackPlanLayerSource::Commits { oids: Vec::new() },
        ),
        Empty => (copy::STACK_PLAN_SOURCE_EMPTY.as_str(), StackPlanLayerSource::Empty),
    }
    label: &'static str = 0;
    source: StackPlanLayerSource = 1;
}

impl PlanSourceKind {
    pub const ALL: [Self; 3] = [Self::Existing, Self::Commits, Self::Empty];

    fn of(source: &StackPlanLayerSource) -> Self {
        match source {
            StackPlanLayerSource::Existing { .. } => Self::Existing,
            StackPlanLayerSource::Commits { .. } => Self::Commits,
            StackPlanLayerSource::Empty => Self::Empty,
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

type PlanIssues = (Option<&'static str>, Vec<Option<&'static str>>);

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
    pub issue: Option<&'static str>,
    pub attention: bool,
    pub first: bool,
    pub last: bool,
}

pub struct StackPlanView {
    pub name: String,
    pub name_issue: Option<&'static str>,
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
    name_touched: bool,
    touched_layers: BTreeSet<u64>,
    seed: Option<PlanSeed>,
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
        self.touch_all();
        match std::mem::take(&mut self.open_requested) {
            true => PlanEffect::ResolveTrunk,
            false => PlanEffect::Unchanged,
        }
    }

    pub fn load_failed(&mut self) {
        self.load = PlanLoad::Failed;
        self.open_requested = false;
        self.seed = None;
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

    pub fn seed(&mut self, seed: PlanSeed) {
        self.seed = Some(seed);
    }

    pub fn drop_seed(&mut self) {
        self.seed = None;
    }

    pub fn opened(&mut self, trunk: String, branches: &[BranchRef]) -> Result<()> {
        self.trunk = trunk;
        self.open = true;
        let seeded = self.seed.take().map(|seed| {
            let tip = branches
                .iter()
                .find(|branch| branch.kind == RefKind::LocalBranch && branch.name == seed.branch)
                .map(|branch| branch.target_sha.as_str());
            seeded_draft(self.draft.clone(), &seed, tip)
        });
        if self.draft.is_none() && !matches!(seeded, Some(Ok(_))) {
            self.draft =
                Some(StackPlanDraft { display_name: String::new(), layers: vec![blank_layer(1)] });
        }
        if let Some(draft) = seeded {
            self.draft = Some(draft?);
            self.touch_all();
        }
        Ok(())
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
        self.name_touched = false;
        self.touched_layers.clear();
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

    pub fn issues(&self, context: &PlanContext<'_>) -> PlanIssues {
        match &self.draft {
            Some(draft) => (
                stack_name_fault(&draft.display_name).map(|fault| shown(fault.message())),
                layer_faults(&draft.layers, &context.branches, &context.owned),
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
        self.name_touched = true;
        self.touched_layers.extend(draft.layers.iter().map(|layer| layer.id));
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
                    issue: issue.filter(|_| self.touched_layers.contains(&layer.id)),
                    attention: issue.is_some(),
                    first: position == 0,
                    last: position + 1 == count,
                }
            })
            .collect();
        Some(StackPlanView {
            name: draft.display_name.clone(),
            name_issue: name_issue.filter(|_| self.name_touched),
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
                    return PlanEffect::Unchanged;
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
        let name_edit = matches!(action, StackPlanAction::SetName(_));
        let touched_layer = match &action {
            StackPlanAction::SetSource(index, _)
            | StackPlanAction::SetBranchName(index, _)
            | StackPlanAction::PickBranch(index, _)
            | StackPlanAction::ToggleCommit(index, _) => {
                draft.layers.get(*index).map(|layer| layer.id)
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
                return PlanEffect::Refused(copy::STACK_PLAN_LAST_LAYER.as_str());
            }
            StackPlanAction::RemoveLayer(index) if index < count => {
                let removed = draft.layers.remove(index);
                self.touched_layers.remove(&removed.id);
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
            self.name_touched |= name_edit;
            self.touched_layers.extend(touched_layer);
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
