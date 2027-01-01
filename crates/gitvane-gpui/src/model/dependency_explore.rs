use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use shared_types::{
    DependencyBumpPlan, DependencyIdentity, DependencyLocations, DependencyPath,
    DependencyTreeNode, DependencyTreeView, DependencyUsageReport, LicenseConcern,
    LockRewriteBlocker, UsageKind,
};

use super::LoadGate;
use super::dependency_insights::{DependencyStatus, licence_label};
use crate::copy;
use crate::symbols;
use crate::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum ExploreKind {
    Tree,
    Paths,
    Locations,
    Usages,
}

#[derive(Debug)]
pub enum ExploreData {
    Tree(Arc<DependencyTreeView>),
    Paths(Vec<DependencyPath>),
    Locations(DependencyLocations),
    Usages(DependencyUsageReport),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocationKind {
    Manifest,
    Lockfile,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeRowView {
    pub(super) path: Vec<usize>,
    pub reference: bool,
    pub troubled: bool,
    pub inside: usize,
    pub members: usize,
    pub guides: Vec<bool>,
    pub last: bool,
    pub family: Option<usize>,
    pub more: Option<usize>,
    pub depth: usize,
    pub name: String,
    pub version: String,
    pub status: DependencyStatus,
    pub advisories: u32,
    pub license: Option<String>,
    pub expandable: bool,
    pub expanded: bool,
}

#[derive(Debug, Clone)]
pub struct NodeState {
    pub status: DependencyStatus,
    pub advisories: u32,
    pub troubled: bool,
    pub licence_gap: Option<&'static LicenseConcern>,
    pub license: Option<String>,
}

#[derive(Debug)]
pub(super) struct TreeInvalid;

#[derive(Debug, Clone, Copy)]
pub(super) struct BranchTotals {
    problems: usize,
    members: usize,
}

const FAMILY_STEP: usize = usize::MAX;
const MORE_STEP: usize = usize::MAX - 1;

pub(super) fn family_split(
    tree: &DependencyTreeView,
    children: impl Iterator<Item = usize>,
) -> Result<(Vec<usize>, Vec<usize>), TreeInvalid> {
    let (mut rest, mut family) = (Vec::new(), Vec::new());
    for child in children {
        let name = &tree.nodes.get(child).ok_or(TreeInvalid)?.identity.name;
        if name.starts_with(symbols::DEPENDENCY_FAMILY_PREFIX) { &mut family } else { &mut rest }
            .push(child);
    }
    Ok((rest, family))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageRowView {
    pub index: usize,
    pub location: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsageGroupView {
    pub title: &'static str,
    pub rows: Vec<UsageRowView>,
    pub hidden: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum UsagesView {
    #[default]
    Absent,
    Loading,
    VersionUnclear,
    Found {
        groups: Vec<UsageGroupView>,
        total: usize,
        truncated: bool,
        skipped: u32,
        not_declared: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BumpDiffLine {
    pub added: bool,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BumpPlanView {
    pub range: String,
    pub diff: Vec<BumpDiffLine>,
    pub lockfile_note: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FixView {
    pub offered: bool,
    pub latest_offered: bool,
    pub open: bool,
    pub versions: Vec<String>,
    pub wanted_offered: bool,
    pub busy: bool,
    pub plan: Option<BumpPlanView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ExploreView {
    pub declared: Vec<(LocationKind, String)>,
    pub tree: Vec<TreeRowView>,
    pub tree_truncated: bool,
    pub brought: usize,
    pub usages: UsagesView,
    pub fix: FixView,
}

#[derive(Debug, Default)]
pub struct ExploreState {
    gate: LoadGate,
    plan_gate: LoadGate,
    identity: Option<DependencyIdentity>,
    tree: Option<Arc<DependencyTreeView>>,
    pending_tree: Option<Arc<DependencyTreeView>>,
    resolved: Vec<NodeState>,
    paths: Option<Vec<DependencyPath>>,
    locations: Option<DependencyLocations>,
    usages: Option<DependencyUsageReport>,
    plan: Option<DependencyBumpPlan>,
    planning: bool,
    expanded: BTreeSet<Vec<usize>>,
    root: Option<usize>,
    rows: Vec<TreeRowView>,
    rows_capped: bool,
    failed: bool,
    applying: bool,
    fixing: bool,
    fix_versions: Vec<String>,
    totals: BTreeMap<usize, BranchTotals>,
    all_usages: bool,
}

fn bump_diff(preimage: &str, content: &str) -> Vec<BumpDiffLine> {
    let before: Vec<&str> = preimage.lines().collect();
    let after: Vec<&str> = content.lines().collect();
    let prefix = before.iter().zip(&after).take_while(|(old, new)| old == new).count();
    let suffix = before[prefix..]
        .iter()
        .rev()
        .zip(after[prefix..].iter().rev())
        .take_while(|(old, new)| old == new)
        .count();
    let removed = before[prefix..before.len() - suffix]
        .iter()
        .map(|text| BumpDiffLine { added: false, text: (*text).to_owned() });
    let added = after[prefix..after.len() - suffix]
        .iter()
        .map(|text| BumpDiffLine { added: true, text: (*text).to_owned() });
    removed.chain(added).take(theme::DEPENDENCY_BUMP_DIFF_LINES_MAX).collect()
}

fn lockfile_note(blocker: LockRewriteBlocker) -> ::texts::Text {
    match blocker {
        LockRewriteBlocker::LockfileAbsent => copy::DEPENDENCY_LOCKFILE_ABSENT,
        LockRewriteBlocker::FormatUnsupported => copy::DEPENDENCY_LOCKFILE_UNSUPPORTED,
        LockRewriteBlocker::ResolutionChanges => copy::DEPENDENCY_LOCKFILE_RESOLUTION,
    }
}

impl ExploreState {
    fn restart(&mut self, identity: Option<DependencyIdentity>) -> u64 {
        let (mut gate, mut plan_gate) =
            (std::mem::take(&mut self.gate), std::mem::take(&mut self.plan_gate));
        plan_gate.begin();
        let generation = gate.begin();
        *self = Self { gate, plan_gate, identity, ..Self::default() };
        generation
    }

    pub fn begin(&mut self, identity: DependencyIdentity) -> u64 {
        self.restart(Some(identity))
    }

    pub fn reset(&mut self) {
        self.restart(None);
    }

    pub(super) fn defer_tree(&mut self, generation: u64, tree: Arc<DependencyTreeView>) {
        if self.gate.admits(generation) {
            self.pending_tree = Some(tree);
        }
    }

    pub(super) fn take_pending_tree(&mut self) -> Option<(u64, ExploreData)> {
        self.pending_tree.take().map(|tree| (self.gate.current(), ExploreData::Tree(tree)))
    }

    pub fn apply(
        &mut self,
        generation: u64,
        data: ExploreData,
        resolved: Vec<NodeState>,
    ) -> Option<Vec<String>> {
        if !self.gate.admits(generation) {
            return None;
        }
        match data {
            ExploreData::Tree(tree) => {
                self.root = self.identity.as_ref().and_then(|identity| {
                    let named = |exact: bool| {
                        tree.nodes.iter().position(|node| {
                            node.identity.name == identity.name
                                && (!exact || Some(&node.version) == identity.version.as_ref())
                        })
                    };
                    named(true).or_else(|| named(false))
                });
                self.expanded.extend(self.root.map(|root| vec![root]));
                self.totals.clear();
                self.resolved = resolved;
                self.tree = Some(tree);
                return self.rebuild_rows();
            }
            ExploreData::Paths(paths) => self.paths = Some(paths),
            ExploreData::Locations(locations) => self.locations = Some(locations),
            ExploreData::Usages(report) => self.usages = Some(report),
        }
        None
    }

    pub fn fail(&mut self, generation: u64) -> bool {
        self.gate.admits(generation) && self.first_failure()
    }

    fn first_failure(&mut self) -> bool {
        !std::mem::replace(&mut self.failed, true)
    }

    pub fn toggle(&mut self, position: usize) -> Option<Vec<String>> {
        let Some(path) = self.rows.get(position).map(|row| row.path.clone()) else {
            return self.invalid_tree();
        };
        if !self.expanded.remove(&path) {
            self.expanded.insert(path);
        }
        self.rebuild_rows()
    }

    pub(super) fn tree(&self) -> Option<&DependencyTreeView> {
        self.tree.as_deref()
    }

    pub(super) fn refresh(&mut self, resolved: Vec<NodeState>) -> Option<Vec<String>> {
        self.resolved = resolved;
        self.totals.clear();
        self.rebuild_rows()
    }

    fn rebuild_rows(&mut self) -> Option<Vec<String>> {
        let built = match (self.tree.as_ref(), self.root) {
            (Some(tree), Some(root)) => tree_rows(
                tree,
                &[root],
                &self.expanded,
                &self.resolved,
                &mut self.totals,
                theme::DEPENDENCY_TREE_ROWS_MAX,
            ),
            _ => Err(TreeInvalid),
        };
        match built {
            Ok((rows, capped)) => {
                self.rows = rows;
                self.rows_capped = capped;
                None
            }
            Err(TreeInvalid) => self.invalid_tree(),
        }
    }

    fn invalid_tree(&mut self) -> Option<Vec<String>> {
        self.rows.clear();
        self.rows_capped = false;
        self.first_failure().then(|| vec![copy::DEPENDENCY_TREE_INVALID.to_owned()])
    }

    pub fn shortest_path(&self) -> Vec<String> {
        self.paths
            .iter()
            .flatten()
            .min_by_key(|path| path.hops.len())
            .into_iter()
            .flat_map(|path| path.hops.iter().map(|hop| hop.name.clone()))
            .collect()
    }

    pub fn location(&self, kind: LocationKind) -> Option<(String, usize)> {
        let locations = self.locations.as_ref()?;
        let location = match kind {
            LocationKind::Manifest => locations.manifest.as_ref(),
            LocationKind::Lockfile => locations.lockfile.as_ref(),
        }?;
        Some((location.path.clone(), usize::try_from(location.line).ok()?))
    }

    pub fn usage(&self, index: usize) -> Option<(String, usize)> {
        let usage = self.usages.as_ref()?.usages.get(index)?;
        Some((usage.path.clone(), usize::try_from(usage.line).ok()?))
    }

    pub fn show_all_usages(&mut self) {
        self.all_usages = true;
    }

    pub fn open_fix(&mut self, versions: Vec<String>) {
        self.fixing = true;
        self.fix_versions = versions;
    }

    pub fn begin_plan(&mut self) -> Option<u64> {
        if self.planning || self.applying {
            return None;
        }
        self.fixing = true;
        self.planning = true;
        Some(self.plan_gate.begin())
    }

    pub fn apply_plan(&mut self, generation: u64, plan: DependencyBumpPlan) {
        if self.plan_gate.admits(generation) {
            self.plan = Some(plan);
            self.planning = false;
        }
    }

    pub fn fail_plan(&mut self, generation: u64) -> bool {
        let admitted = self.plan_gate.admits(generation);
        if admitted {
            self.planning = false;
            self.fixing = !self.fix_versions.is_empty();
        }
        admitted
    }

    pub fn dismiss_plan(&mut self) {
        if !self.applying {
            self.fixing = false;
            self.fix_versions.clear();
            self.plan_gate.begin();
            self.plan = None;
            self.planning = false;
        }
    }

    pub fn begin_apply(&mut self) -> Option<DependencyBumpPlan> {
        if self.applying {
            return None;
        }
        let plan = self.plan.as_ref()?.clone();
        self.applying = true;
        Some(plan)
    }

    pub fn finish_apply(&mut self, applied: bool) {
        self.applying = false;
        if applied {
            self.fixing = false;
            self.fix_versions.clear();
            self.plan = None;
        }
    }

    pub fn view(&self, direct: bool) -> ExploreView {
        let locations = self.locations.as_ref();
        let declared = [
            (LocationKind::Manifest, locations.and_then(|found| found.manifest.as_ref())),
            (LocationKind::Lockfile, locations.and_then(|found| found.lockfile.as_ref())),
        ]
        .into_iter()
        .filter_map(|(kind, location)| {
            location.map(|location| {
                (kind, copy::dependency_declared_line(&location.path, location.line))
            })
        })
        .collect();
        ExploreView {
            declared,
            tree: self.rows.clone(),
            brought: self
                .tree
                .as_ref()
                .zip(self.root)
                .and_then(|(tree, root)| tree.nodes.get(root))
                .map_or(0, |node| node.children.len()),
            tree_truncated: self.rows_capped
                || self.tree.as_ref().is_some_and(|tree| tree.truncated),
            usages: match &self.usages {
                Some(report) if report.version_unclear => UsagesView::VersionUnclear,
                Some(report) => UsagesView::Found {
                    groups: usage_groups(report, self.all_usages),
                    total: report.usages.len(),
                    truncated: report.truncated,
                    skipped: report.skipped_files,
                    not_declared: report.not_declared,
                },
                None if self.failed || self.identity.is_none() => UsagesView::Absent,
                None => UsagesView::Loading,
            },
            fix: FixView {
                offered: direct,
                latest_offered: false,
                open: self.fixing,
                versions: self.fix_versions.clone(),
                wanted_offered: false,
                busy: self.applying || self.planning,
                plan: self.plan.as_ref().map(|plan| BumpPlanView {
                    range: copy::dependency_fix_range(&plan.from, &plan.to),
                    diff: plan
                        .files
                        .first()
                        .and_then(|file| Some(bump_diff(file.preimage.as_deref()?, &file.content)))
                        .into_iter()
                        .flatten()
                        .collect(),
                    lockfile_note: lockfile_note(plan.lockfile).as_str(),
                }),
            },
        }
    }
}

struct Pending {
    path: Vec<usize>,
    guides: Vec<bool>,
    last: bool,
    folded: Option<(Fold, usize)>,
}

#[derive(Debug, Clone, Copy)]
pub(super) enum Fold {
    Family(usize),
    More(usize),
}

pub(super) fn child_guides(depth: usize, guides: &[bool], last: bool) -> Vec<bool> {
    if depth == 0 { Vec::new() } else { guides.iter().copied().chain([!last]).collect() }
}

pub(super) fn tree_rows(
    tree: &DependencyTreeView,
    roots: &[usize],
    expanded: &BTreeSet<Vec<usize>>,
    resolved: &[NodeState],
    totals: &mut BTreeMap<usize, BranchTotals>,
    limit: usize,
) -> Result<(Vec<TreeRowView>, bool), TreeInvalid> {
    let mut rows = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let root =
        |&root: &usize| Pending { path: vec![root], guides: Vec::new(), last: true, folded: None };
    let mut stack: Vec<_> = roots.iter().rev().map(root).collect();
    while let Some(Pending { path, guides, last, folded }) = stack.pop() {
        if rows.len() >= limit {
            return Ok((rows, true));
        }
        let depth = path.len() - 1;
        let open = expanded.contains(&path);
        if let Some((folded, inside)) = folded {
            let mut row = TreeRowView::folded(folded, open, inside);
            (row.depth, row.guides, row.last, row.path) = (depth, guides, last, path);
            rows.push(row);
            continue;
        }
        let &index = path.last().ok_or(TreeInvalid)?;
        let node = tree.nodes.get(index).ok_or(TreeInvalid)?;
        let state = resolved.get(index).ok_or(TreeInvalid)?;
        let reference = !seen.insert(index);
        let expandable = !node.children.is_empty() && !reference;
        let open = expandable && open;
        let children = node.children.iter().map(|&child| child as usize);
        if open {
            let (mut rest, members) = family_split(tree, children)?;
            let mut troubled = std::collections::HashSet::new();
            for &child in &rest {
                if cached_totals(totals, tree, child, resolved)?.problems > 0 {
                    troubled.insert(child);
                }
            }
            rest.sort_by_key(|child| !troubled.contains(child));
            let nested = child_guides(depth, &guides, last);
            let step = |step: usize| path.iter().copied().chain([step]).collect::<Vec<_>>();
            let pending = |path: Vec<usize>, last: bool, folded: Option<(Fold, usize)>| Pending {
                path,
                guides: nested.clone(),
                last,
                folded,
            };
            let family_key = step(FAMILY_STEP);
            let unfolded = expanded.contains(&family_key);
            let more_key = step(MORE_STEP);
            let all = expanded.contains(&more_key);
            let hidden = rest.len().saturating_sub(theme::DEPENDENCY_TREE_CHILDREN_SHOWN);
            let shown = if all { rest.len() } else { rest.len() - hidden };
            let mut items = Vec::new();
            items.extend(rest.iter().take(shown).map(|&child| (step(child), None)));
            if hidden > 0 {
                let inside = problems_within(tree, &rest[rest.len() - hidden..], resolved)?;
                items.push((more_key, Some((Fold::More(hidden), inside))));
            }
            if !members.is_empty() {
                let inside = problems_within(tree, &members, resolved)?;
                items.push((family_key, Some((Fold::Family(members.len()), inside))));
                if unfolded {
                    items.extend(members.iter().map(|&child| (step(child), None)));
                }
            }
            let count = items.len();
            for (position, (key, folded)) in items.into_iter().enumerate().rev() {
                stack.push(pending(key, position + 1 == count, folded));
            }
        }
        let branch = cached_totals(totals, tree, index, resolved)?;
        let mut row = TreeRowView::new(node, state.clone(), branch);
        (row.depth, row.guides, row.last, row.path) = (depth, guides, last, path);
        row.reference = reference;
        row.expandable = expandable;
        row.expanded = open;
        rows.push(row);
    }
    Ok((rows, false))
}

fn cached_totals(
    totals: &mut BTreeMap<usize, BranchTotals>,
    tree: &DependencyTreeView,
    index: usize,
    resolved: &[NodeState],
) -> Result<BranchTotals, TreeInvalid> {
    Ok(match totals.entry(index) {
        std::collections::btree_map::Entry::Occupied(entry) => *entry.get(),
        std::collections::btree_map::Entry::Vacant(entry) => {
            *entry.insert(branch_totals(tree, &[index], resolved)?)
        }
    })
}

pub(super) fn problems_within(
    tree: &DependencyTreeView,
    roots: &[usize],
    resolved: &[NodeState],
) -> Result<usize, TreeInvalid> {
    Ok(branch_totals(tree, roots, resolved)?.problems)
}

fn branch_totals(
    tree: &DependencyTreeView,
    roots: &[usize],
    resolved: &[NodeState],
) -> Result<BranchTotals, TreeInvalid> {
    let mut members = BranchMembers::default();
    let mut pending = roots.to_vec();
    while let Some(index) = pending.pop() {
        if members.nodes.contains(&index) {
            continue;
        }
        members.insert(index, tree, resolved)?;
        pending.extend(
            tree.nodes.get(index).ok_or(TreeInvalid)?.children.iter().map(|&child| child as usize),
        );
    }
    Ok(members.totals())
}

#[derive(Clone, Default)]
pub(super) struct BranchMembers {
    pub(super) nodes: std::collections::HashSet<usize>,
    problems: usize,
}

impl BranchMembers {
    pub(super) fn insert(
        &mut self,
        index: usize,
        tree: &DependencyTreeView,
        resolved: &[NodeState],
    ) -> Result<(), TreeInvalid> {
        if self.nodes.insert(index) {
            tree.nodes.get(index).ok_or(TreeInvalid)?;
            self.problems += usize::from(resolved.get(index).ok_or(TreeInvalid)?.troubled);
        }
        Ok(())
    }

    pub(super) fn totals(&self) -> BranchTotals {
        BranchTotals { problems: self.problems, members: self.nodes.len() }
    }
}

impl TreeRowView {
    pub(super) fn new(node: &DependencyTreeNode, state: NodeState, branch: BranchTotals) -> Self {
        Self {
            path: Vec::new(),
            reference: false,
            troubled: state.troubled,
            inside: branch.problems.saturating_sub(usize::from(state.troubled)),
            members: branch.members.saturating_sub(1),
            guides: Vec::new(),
            last: true,
            family: None,
            more: None,
            depth: 0,
            name: shared_types::text_safety::bounded_line(
                &node.identity.name,
                shared_types::MAX_DEPENDENCY_NAME_BYTES,
            ),
            version: shared_types::text_safety::bounded_line(
                &node.version,
                shared_types::MAX_DEPENDENCY_VERSION_BYTES,
            ),
            status: state.status,
            advisories: state.advisories,
            license: node.license.as_deref().or(state.license.as_deref()).and_then(|license| {
                licence_label(Some(license), state.licence_gap).or_else(|| {
                    Some(shared_types::text_safety::bounded_line(
                        license,
                        shared_types::MAX_DEPENDENCY_LICENSE_BYTES,
                    ))
                })
            }),
            expandable: false,
            expanded: false,
        }
    }

    pub(super) fn folded(folded: Fold, expanded: bool, inside: usize) -> Self {
        let (family, more) = match folded {
            Fold::Family(count) => (Some(count), None),
            Fold::More(count) => (None, Some(count)),
        };
        Self {
            path: Vec::new(),
            reference: false,
            troubled: false,
            inside,
            members: 0,
            guides: Vec::new(),
            last: true,
            family,
            more,
            depth: 0,
            name: String::new(),
            version: String::new(),
            status: super::dependency_insights::status_copy(None),
            advisories: 0,
            license: None,
            expandable: true,
            expanded,
        }
    }
}

fn usage_groups(report: &DependencyUsageReport, all: bool) -> Vec<UsageGroupView> {
    let limit = if all { usize::MAX } else { theme::DEPENDENCY_EXPLORE_USAGES_SHOWN };
    [(copy::DEPENDENCY_USAGE_IMPORTS, false), (copy::DEPENDENCY_USAGE_PATHS, true)]
        .into_iter()
        .filter_map(|(title, paths)| {
            let mut matching = report
                .usages
                .iter()
                .enumerate()
                .filter(|(_, usage)| (usage.kind == UsageKind::Path) == paths)
                .map(|(index, usage)| UsageRowView {
                    index,
                    location: copy::dependency_declared_line(&usage.path, usage.line),
                    text: usage.text.clone(),
                });
            let rows: Vec<_> = matching.by_ref().take(limit).collect();
            let hidden = matching.count();
            (!rows.is_empty()).then_some(UsageGroupView { title: title.as_str(), rows, hidden })
        })
        .collect()
}
