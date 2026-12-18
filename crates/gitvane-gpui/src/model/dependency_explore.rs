use std::collections::BTreeSet;

use shared_types::{
    DependencyBumpPlan, DependencyIdentity, DependencyLocations, DependencyPath,
    DependencyTreeView, DependencyUsageReport, LockRewriteBlocker, UsageKind,
};

use super::LoadGate;
use super::dependency_insights::DependencyStatus;
use crate::copy;
use crate::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExploreKind {
    Tree,
    Paths,
    Locations,
    Usages,
}

#[derive(Debug)]
pub enum ExploreData {
    Tree(DependencyTreeView),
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
    pub index: u32,
    pub depth: usize,
    pub name: String,
    pub version: String,
    pub status: Option<DependencyStatus>,
    pub advisories: usize,
    pub license: Option<String>,
    pub expandable: bool,
    pub expanded: bool,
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLineView {
    pub added: bool,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BumpPlanView {
    pub range: String,
    pub diff: Vec<DiffLineView>,
    pub lockfile_note: &'static str,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FixView {
    pub offered: bool,
    pub busy: bool,
    pub plan: Option<BumpPlanView>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ExploreView {
    pub declared: Vec<(LocationKind, String)>,
    pub tree: Vec<TreeRowView>,
    pub tree_truncated: bool,
    pub paths: Vec<String>,
    pub usages: Vec<UsageGroupView>,
    pub usages_truncated: bool,
    pub fix: FixView,
}

#[derive(Debug)]
enum Slot<T> {
    Idle,
    Loading,
    Ready(T),
}

impl<T> Default for Slot<T> {
    fn default() -> Self {
        Self::Idle
    }
}

impl<T> Slot<T> {
    fn ready(&self) -> Option<&T> {
        match self {
            Self::Ready(value) => Some(value),
            _ => None,
        }
    }
}

#[derive(Debug, Default)]
pub struct ExploreState {
    gate: LoadGate,
    plan_gate: LoadGate,
    identity: Option<DependencyIdentity>,
    tree: Slot<DependencyTreeView>,
    paths: Slot<Vec<DependencyPath>>,
    locations: Slot<DependencyLocations>,
    usages: Slot<DependencyUsageReport>,
    plan: Slot<DependencyBumpPlan>,
    expanded: BTreeSet<u32>,
    root: Option<u32>,
    applying: bool,
}

fn hop_label(identity: &DependencyIdentity) -> String {
    match &identity.version {
        Some(version) => format!("{} {version}", identity.name),
        None => identity.name.clone(),
    }
}

fn bump_diff(preimage: &str, content: &str) -> Vec<DiffLineView> {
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
        .map(|text| DiffLineView { added: false, text: (*text).to_owned() });
    let added = after[prefix..after.len() - suffix]
        .iter()
        .map(|text| DiffLineView { added: true, text: (*text).to_owned() });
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
    pub fn begin(&mut self, identity: DependencyIdentity) -> u64 {
        self.plan_gate.begin();
        self.identity = Some(identity);
        self.tree = Slot::Loading;
        self.paths = Slot::Loading;
        self.locations = Slot::Loading;
        self.usages = Slot::Loading;
        self.plan = Slot::Idle;
        self.expanded.clear();
        self.root = None;
        self.applying = false;
        self.gate.begin()
    }

    pub fn reset(&mut self) {
        self.gate.begin();
        self.plan_gate.begin();
        *self = Self {
            gate: std::mem::take(&mut self.gate),
            plan_gate: std::mem::take(&mut self.plan_gate),
            ..Self::default()
        };
    }

    pub fn apply(&mut self, generation: u64, data: ExploreData) {
        if !self.gate.admits(generation) {
            return;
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
                    named(true).or_else(|| named(false)).and_then(|at| u32::try_from(at).ok())
                });
                self.expanded.extend(self.root);
                self.tree = Slot::Ready(tree);
            }
            ExploreData::Paths(paths) => self.paths = Slot::Ready(paths),
            ExploreData::Locations(locations) => self.locations = Slot::Ready(locations),
            ExploreData::Usages(report) => self.usages = Slot::Ready(report),
        }
    }

    pub fn fail(&mut self, generation: u64, kind: ExploreKind) -> bool {
        let admitted = self.gate.admits(generation);
        if admitted {
            match kind {
                ExploreKind::Tree => self.tree = Slot::Idle,
                ExploreKind::Paths => self.paths = Slot::Idle,
                ExploreKind::Locations => self.locations = Slot::Idle,
                ExploreKind::Usages => self.usages = Slot::Idle,
            }
        }
        admitted
    }

    pub fn toggle(&mut self, index: u32) {
        if !self.expanded.remove(&index) {
            self.expanded.insert(index);
        }
    }

    pub fn location(&self, kind: LocationKind) -> Option<(String, usize)> {
        let locations = self.locations.ready()?;
        let location = match kind {
            LocationKind::Manifest => locations.manifest.as_ref(),
            LocationKind::Lockfile => locations.lockfile.as_ref(),
        }?;
        Some((location.path.clone(), usize::try_from(location.line).ok()?))
    }

    pub fn usage(&self, index: usize) -> Option<(String, usize)> {
        let usage = self.usages.ready()?.usages.get(index)?;
        Some((usage.path.clone(), usize::try_from(usage.line).ok()?))
    }

    pub fn begin_plan(&mut self) -> Option<u64> {
        if matches!(self.plan, Slot::Loading) || self.applying {
            return None;
        }
        self.plan = Slot::Loading;
        Some(self.plan_gate.begin())
    }

    pub fn apply_plan(&mut self, generation: u64, plan: DependencyBumpPlan) {
        if self.plan_gate.admits(generation) {
            self.plan = Slot::Ready(plan);
        }
    }

    pub fn fail_plan(&mut self, generation: u64) -> bool {
        let admitted = self.plan_gate.admits(generation);
        if admitted {
            self.plan = Slot::Idle;
        }
        admitted
    }

    pub fn dismiss_plan(&mut self) {
        if !self.applying {
            self.plan_gate.begin();
            self.plan = Slot::Idle;
        }
    }

    pub fn begin_apply(&mut self) -> Option<DependencyBumpPlan> {
        if self.applying {
            return None;
        }
        let plan = self.plan.ready()?.clone();
        self.applying = true;
        Some(plan)
    }

    pub fn finish_apply(&mut self, applied: bool) {
        self.applying = false;
        if applied {
            self.plan = Slot::Idle;
        }
    }

    pub fn view(
        &self,
        direct: bool,
        overlay: &dyn Fn(&DependencyIdentity) -> Option<(DependencyStatus, usize)>,
    ) -> ExploreView {
        let locations = self.locations.ready();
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
        let tree = self.tree.ready();
        ExploreView {
            declared,
            tree: tree.map_or_else(Vec::new, |tree| self.tree_rows(tree, overlay)),
            tree_truncated: tree.is_some_and(|tree| tree.truncated),
            paths: self
                .paths
                .ready()
                .into_iter()
                .flatten()
                .filter(|path| path.hops.len() > 1)
                .take(theme::DEPENDENCY_EXPLORE_PATHS_SHOWN)
                .map(|path| {
                    path.hops
                        .iter()
                        .map(hop_label)
                        .collect::<Vec<_>>()
                        .join(copy::DEPENDENCY_PATH_SEPARATOR)
                })
                .collect(),
            usages: self.usages.ready().map_or_else(Vec::new, usage_groups),
            usages_truncated: self.usages.ready().is_some_and(|report| report.truncated),
            fix: FixView {
                offered: direct,
                busy: self.applying || matches!(self.plan, Slot::Loading),
                plan: self.plan.ready().map(|plan| BumpPlanView {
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

    fn tree_rows(
        &self,
        tree: &DependencyTreeView,
        overlay: &dyn Fn(&DependencyIdentity) -> Option<(DependencyStatus, usize)>,
    ) -> Vec<TreeRowView> {
        let Some(root) = self.root else {
            return Vec::new();
        };
        let mut rows = Vec::new();
        let mut path: Vec<u32> = Vec::new();
        let mut stack = vec![(root, 0usize)];
        while let Some((index, depth)) = stack.pop() {
            let Some(node) = usize::try_from(index).ok().and_then(|at| tree.nodes.get(at)) else {
                continue;
            };
            path.truncate(depth);
            let cyclic = path.contains(&index);
            path.push(index);
            let expandable = !node.children.is_empty() && !cyclic;
            let expanded = expandable && self.expanded.contains(&index);
            let found = overlay(&node.identity);
            rows.push(TreeRowView {
                index,
                depth,
                name: node.identity.name.clone(),
                version: node.version.clone(),
                status: found.map(|(status, _)| status),
                advisories: found.map_or(0, |(_, count)| count),
                license: node.license.clone(),
                expandable,
                expanded,
            });
            if rows.len() >= theme::DEPENDENCY_TREE_ROWS_MAX {
                break;
            }
            if expanded {
                stack.extend(node.children.iter().rev().map(|&child| (child, depth + 1)));
            }
        }
        rows
    }
}

fn usage_groups(report: &DependencyUsageReport) -> Vec<UsageGroupView> {
    [(copy::DEPENDENCY_USAGE_IMPORTS, false), (copy::DEPENDENCY_USAGE_PATHS, true)]
        .into_iter()
        .filter_map(|(title, paths)| {
            let matching: Vec<UsageRowView> = report
                .usages
                .iter()
                .enumerate()
                .filter(|(_, usage)| (usage.kind == UsageKind::Path) == paths)
                .map(|(index, usage)| UsageRowView {
                    index,
                    location: copy::dependency_declared_line(&usage.path, usage.line),
                    text: usage.text.clone(),
                })
                .collect();
            let hidden = matching.len().saturating_sub(theme::DEPENDENCY_EXPLORE_USAGES_SHOWN);
            (!matching.is_empty()).then(|| UsageGroupView {
                title,
                rows: matching.into_iter().take(theme::DEPENDENCY_EXPLORE_USAGES_SHOWN).collect(),
                hidden,
            })
        })
        .collect()
}
