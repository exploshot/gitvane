use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use shared_types::{
    DependencyBumpPlan, DependencyIdentity, DependencyLocations, DependencyPath,
    DependencyTreeNode, DependencyTreeView, DependencyUsageReport, LockRewriteBlocker, UsageKind,
};

use super::LoadGate;
use super::dependency_insights::DependencyStatus;
use crate::copy;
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
    pub branch_advisories: u64,
    pub branch_severity: Option<super::dependency_insights::SeverityBand>,
    pub branch_unchecked: bool,
    pub branch_licenses: Option<String>,
    pub depth: usize,
    pub name: String,
    pub version: String,
    pub status: DependencyStatus,
    pub advisories: u32,
    pub license: Option<String>,
    pub branch: String,
    pub expandable: bool,
    pub expanded: bool,
}

#[derive(Debug)]
pub(super) struct TreeInvalid;

#[derive(Debug, Clone)]
pub(super) struct BranchTotals {
    summary: String,
    advisories: u64,
    licenses: Option<String>,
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
    Found {
        groups: Vec<UsageGroupView>,
        total: usize,
        truncated: bool,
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
    resolved: Vec<(DependencyStatus, u32)>,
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
}

fn hop_label(identity: &DependencyIdentity) -> String {
    match &identity.version {
        Some(version) => format!("{} {version}", identity.name),
        None => identity.name.clone(),
    }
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

fn lockfile_note(blocker: LockRewriteBlocker) -> &'static str {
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
        resolved: Vec<(DependencyStatus, u32)>,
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

    pub(super) fn refresh(
        &mut self,
        resolved: Vec<(DependencyStatus, u32)>,
    ) -> Option<Vec<String>> {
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

    pub fn path_lines(&self) -> impl Iterator<Item = String> + '_ {
        self.paths
            .as_ref()
            .into_iter()
            .flatten()
            .filter(|path| path.hops.len() >= theme::DEPENDENCY_PATH_MIN_HOPS)
            .take(theme::DEPENDENCY_EXPLORE_PATHS_SHOWN)
            .map(|path| {
                path.hops
                    .iter()
                    .map(hop_label)
                    .collect::<Vec<_>>()
                    .join(copy::DEPENDENCY_PATH_SEPARATOR)
            })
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
            tree_truncated: self.rows_capped
                || self.tree.as_ref().is_some_and(|tree| tree.truncated),
            usages: match &self.usages {
                Some(report) => UsagesView::Found {
                    groups: usage_groups(report),
                    total: report.usages.len(),
                    truncated: report.truncated,
                },
                None if self.failed || self.identity.is_none() => UsagesView::Absent,
                None => UsagesView::Loading,
            },
            fix: FixView {
                offered: direct,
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
                    lockfile_note: lockfile_note(plan.lockfile),
                }),
            },
        }
    }
}

pub(super) fn tree_rows(
    tree: &DependencyTreeView,
    roots: &[usize],
    expanded: &BTreeSet<Vec<usize>>,
    resolved: &[(DependencyStatus, u32)],
    totals: &mut BTreeMap<usize, BranchTotals>,
    limit: usize,
) -> Result<(Vec<TreeRowView>, bool), TreeInvalid> {
    let mut rows = Vec::new();
    let mut stack: Vec<_> = roots.iter().rev().map(|&root| vec![root]).collect();
    while let Some(path) = stack.pop() {
        if rows.len() >= limit {
            return Ok((rows, true));
        }
        let &index = path.last().ok_or(TreeInvalid)?;
        let node = tree.nodes.get(index).ok_or(TreeInvalid)?;
        let &(status, advisories) = resolved.get(index).ok_or(TreeInvalid)?;
        let cyclic = path.iter().rev().skip(1).any(|&ancestor| ancestor == index);
        let expandable = !node.children.is_empty() && !cyclic;
        let open = expandable && expanded.contains(&path);
        if open {
            for &child in node.children.iter().rev() {
                let child = usize::try_from(child).map_err(|_| TreeInvalid)?;
                stack.push(path.iter().copied().chain([child]).collect());
            }
        }
        let branch = match totals.entry(index) {
            std::collections::btree_map::Entry::Occupied(entry) => entry.get().clone(),
            std::collections::btree_map::Entry::Vacant(entry) => {
                entry.insert(branch_totals(tree, index, resolved)?).clone()
            }
        };
        let mut row = TreeRowView::new(node, (status, advisories), branch);
        row.depth = path.len() - 1;
        row.path = path;
        row.expandable = expandable;
        row.expanded = open;
        rows.push(row);
    }
    Ok((rows, false))
}

fn branch_totals(
    tree: &DependencyTreeView,
    root: usize,
    resolved: &[(DependencyStatus, u32)],
) -> Result<BranchTotals, TreeInvalid> {
    let mut members = BranchMembers::default();
    let mut pending = vec![root];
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
pub(super) struct BranchMembers<'a> {
    pub(super) nodes: std::collections::HashSet<usize>,
    advisories: u64,
    licensed: usize,
    licenses: BTreeSet<&'a str>,
}

impl<'a> BranchMembers<'a> {
    pub(super) fn insert(
        &mut self,
        index: usize,
        tree: &'a DependencyTreeView,
        resolved: &[(DependencyStatus, u32)],
    ) -> Result<(), TreeInvalid> {
        if self.nodes.insert(index) {
            let node = tree.nodes.get(index).ok_or(TreeInvalid)?;
            self.advisories += u64::from(resolved.get(index).ok_or(TreeInvalid)?.1);
            if let Some(license) = &node.license {
                self.licensed += 1;
                self.licenses.insert(license);
            }
        }
        Ok(())
    }

    pub(super) fn totals(&self) -> BranchTotals {
        BranchTotals {
            summary: copy::dependency_branch_totals(
                self.advisories,
                self.licensed,
                self.nodes.len() - self.licensed,
            ),
            advisories: self.advisories,
            licenses: (!self.licenses.is_empty()).then(|| {
                self.licenses
                    .iter()
                    .map(|license| {
                        shared_types::text_safety::bounded_line(
                            license,
                            shared_types::MAX_DEPENDENCY_LICENSE_BYTES,
                        )
                    })
                    .collect::<Vec<_>>()
                    .join(copy::DEPENDENCY_LICENSE_SEPARATOR)
            }),
        }
    }
}

impl TreeRowView {
    pub(super) fn new(
        node: &DependencyTreeNode,
        (status, advisories): (DependencyStatus, u32),
        branch: BranchTotals,
    ) -> Self {
        Self {
            path: Vec::new(),
            reference: false,
            branch_advisories: branch.advisories,
            branch_severity: None,
            branch_unchecked: false,
            branch_licenses: branch.licenses,
            branch: branch.summary,
            depth: 0,
            name: shared_types::text_safety::bounded_line(
                &node.identity.name,
                shared_types::MAX_DEPENDENCY_NAME_BYTES,
            ),
            version: shared_types::text_safety::bounded_line(
                &node.version,
                shared_types::MAX_DEPENDENCY_VERSION_BYTES,
            ),
            status,
            advisories,
            license: node.license.as_deref().map(|license| {
                shared_types::text_safety::bounded_line(
                    license,
                    shared_types::MAX_DEPENDENCY_LICENSE_BYTES,
                )
            }),
            expandable: false,
            expanded: false,
        }
    }
}

fn usage_groups(report: &DependencyUsageReport) -> Vec<UsageGroupView> {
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
            let rows: Vec<_> =
                matching.by_ref().take(theme::DEPENDENCY_EXPLORE_USAGES_SHOWN).collect();
            let hidden = matching.count();
            (!rows.is_empty()).then_some(UsageGroupView { title, rows, hidden })
        })
        .collect()
}
