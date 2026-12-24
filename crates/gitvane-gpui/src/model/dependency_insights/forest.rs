use super::*;
use crate::model::dependency_explore::{BranchMembers, TreeInvalid, TreeRowView};
use shared_types::DependencyTreeView;
use std::sync::atomic::{AtomicBool, Ordering};

#[derive(Debug, Default)]
pub(super) struct ForestState {
    pub enabled: bool,
    pub(super) trees: BTreeMap<String, ManifestTree>,
    filter: Option<(Vec<FacetValue>, String)>,
    pub(super) cursor: Option<(String, Vec<usize>)>,
    menu: Option<usize>,
    reveal: bool,
    projections: LoadGate,
}

#[derive(Debug, Default)]
pub(super) struct ManifestTree {
    tree: Option<Arc<PreparedTree>>,
    expanded: Arc<BTreeSet<Vec<usize>>>,
    collapsed: Arc<BTreeSet<Vec<usize>>>,
    projection: ForestProjection,
    dirty: bool,
    cancelled: Arc<AtomicBool>,
    generation: u64,
}

impl ManifestTree {
    pub(super) fn invalidate(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
        self.dirty = true;
    }
}

pub type ForestPreparer = Box<dyn FnOnce(DependencyTreeView) -> Result<Arc<PreparedTree>> + Send>;

pub type ForestProjector = Box<dyn FnOnce() -> Result<Option<ForestProjection>> + Send>;

#[derive(Debug, Default)]
pub struct ForestProjection {
    filtered: bool,
    lines: Vec<ForestLine>,
    keys: BTreeMap<usize, usize>,
    paths: BTreeMap<Vec<usize>, usize>,
}

#[derive(Debug, Clone)]
enum ForestLine {
    Message(String),
    Package { key: usize, row: Box<TreeRowView> },
}

impl ForestProjection {
    fn message(text: String) -> Self {
        Self { lines: vec![ForestLine::Message(text)], ..Self::default() }
    }
}

impl ForestState {
    pub fn reset(&mut self) {
        for tree in self.trees.values_mut() {
            tree.invalidate();
        }
        let projections = std::mem::take(&mut self.projections);
        *self = Self { enabled: self.enabled, projections, ..Self::default() };
    }

    fn line(&self, mut position: usize) -> Option<(&String, &ForestLine)> {
        for (manifest, entry) in &self.trees {
            if position < entry.projection.lines.len() {
                return Some((manifest, &entry.projection.lines[position]));
            }
            position -= entry.projection.lines.len();
        }
        None
    }

    fn current(&self, selected: usize) -> Option<usize> {
        let (mut offset, mut first, mut ancestor) = (0, None, None);
        for (manifest, entry) in &self.trees {
            let projection = &entry.projection;
            if let Some(position) = projection.keys.get(&selected) {
                first = first.or(Some(offset + position));
            }
            if let Some((current_manifest, path)) = &self.cursor
                && manifest == current_manifest
            {
                if let Some(position) = projection.paths.get(path)
                    && matches!(&projection.lines[*position], ForestLine::Package { key, .. } if *key == selected)
                {
                    return Some(offset + position);
                }
                ancestor = (1..path.len())
                    .rev()
                    .find_map(|length| projection.paths.get(&path[..length]))
                    .map(|position| offset + position);
            }
            offset += projection.lines.len();
        }
        first.or(ancestor)
    }
}

impl DependencyInsightsModel {
    pub fn tree_mode(&self) -> bool {
        self.inventory.forest.enabled && !self.inventory.compare
    }

    pub fn set_tree_mode(&mut self, enabled: bool) {
        self.inventory.forest.enabled = enabled;
        self.close_menu();
    }

    pub fn begin_forest(&mut self) -> Vec<(u64, String, String, ForestPreparer)> {
        if !self.tree_mode() || self.inventory.matching {
            return Vec::new();
        }
        let Some(data) = self.inventory.data() else { return Vec::new() };
        let (facts, by_identity) = (Arc::clone(&data.facts), Arc::clone(&data.by_identity));
        let manifests = data.manifests.clone();
        let head = data.loaded.revision.clone();
        let state = &mut self.inventory;
        let mut loads = Vec::new();
        for manifest in manifests {
            if let std::collections::btree_map::Entry::Vacant(slot) =
                state.forest.trees.entry(manifest.clone())
            {
                slot.insert(ManifestTree {
                    projection: ForestProjection::message(format!(
                        "{manifest}: {}",
                        copy::DEPENDENCY_TREE_LOADING
                    )),
                    ..ManifestTree::default()
                });
                let (facts, by_identity) = (Arc::clone(&facts), Arc::clone(&by_identity));
                let prepare: ForestPreparer = Box::new(move |tree| {
                    PreparedTree::new(tree, &facts, &by_identity).map(Arc::new)
                });
                loads.push((state.loads.current(), head.clone(), manifest, prepare));
            }
        }
        loads
    }

    pub fn apply_forest(
        &mut self,
        generation: u64,
        manifest: String,
        result: Result<Arc<PreparedTree>>,
    ) {
        if !self.inventory.loads.admits(generation) {
            return;
        }
        let Some(entry) = self.inventory.forest.trees.get_mut(&manifest) else { return };
        match result {
            Ok(tree) => {
                entry.tree = Some(tree);
                entry.invalidate();
            }
            Err(error) => {
                entry.projection = ForestProjection::message(format!("{manifest}: {error}"))
            }
        }
    }

    pub fn begin_forest_projection(&mut self) -> Vec<(String, u64, ForestProjector)> {
        if !self.tree_mode() || self.inventory.matching {
            return Vec::new();
        }
        let Some(data) = self.inventory.data() else { return Vec::new() };
        let (nodes, facts, manifests) =
            (Arc::clone(&data.nodes), Arc::clone(&data.facts), data.manifests.clone());
        let query = self.inventory.normalised_query();
        let facets = self.inventory.facets.clone();
        let filtered = self.inventory.filtered();
        let forest = &mut self.inventory.forest;
        if forest
            .filter
            .as_ref()
            .is_none_or(|(old_facets, old_query)| *old_facets != facets || *old_query != query)
        {
            for entry in forest.trees.values_mut() {
                entry.invalidate();
            }
            forest.filter = Some((facets.clone(), query.clone()));
        }
        let mut jobs = Vec::new();
        for (manifest, entry) in &mut forest.trees {
            let Some(tree) = entry.tree.as_ref().filter(|_| entry.dirty) else { continue };
            let prepared = Arc::clone(tree);
            let (nodes, facts, manifests, facets, query) = (
                Arc::clone(&nodes),
                Arc::clone(&facts),
                manifests.clone(),
                facets.clone(),
                query.clone(),
            );
            let (expanded, collapsed) = (entry.expanded.clone(), entry.collapsed.clone());
            entry.dirty = false;
            entry.cancelled = Arc::default();
            let cancelled = Arc::clone(&entry.cancelled);
            let project: ForestProjector = Box::new(move || {
                if cancelled.load(Ordering::Relaxed) {
                    return Ok(None);
                }
                let filter =
                    FacetFilter { selected: &facets, query: &query, manifests: &manifests };
                project_manifest(
                    &prepared,
                    (&nodes, &facts),
                    filtered.then_some(filter),
                    &expanded,
                    &collapsed,
                    &cancelled,
                )
            });
            entry.generation = forest.projections.begin();
            jobs.push((manifest.clone(), entry.generation, project));
        }
        jobs
    }

    pub fn apply_forest_projection(
        &mut self,
        manifest: String,
        generation: u64,
        result: Result<Option<ForestProjection>>,
    ) {
        let Some(entry) = self.inventory.forest.trees.get_mut(&manifest) else { return };
        if entry.generation == generation && !entry.cancelled.load(Ordering::Relaxed) {
            match result {
                Ok(Some(projection)) => {
                    entry.projection = projection;
                    self.inventory.menu = None;
                    self.inventory.forest.menu = None;
                }
                Ok(None) => {}
                Err(error) => {
                    entry.projection = ForestProjection::message(format!("{manifest}: {error}"));
                }
            }
        }
    }

    pub fn take_forest_reveal(&mut self) -> Option<usize> {
        let forest = &self.inventory.forest;
        if !forest.reveal {
            return None;
        }
        let (manifest, path) = forest.cursor.as_ref()?;
        forest.trees.get(manifest)?.projection.paths.get(path)?;
        let position = forest.current(self.inventory.selected.as_ref()?.key)?;
        self.inventory.forest.reveal = false;
        Some(position)
    }

    pub fn shared_forest_tree(&self, manifest: &str) -> Option<Arc<DependencyTreeView>> {
        self.inventory
            .forest
            .trees
            .get(manifest)?
            .tree
            .as_ref()
            .map(|prepared| Arc::clone(&prepared.tree))
    }

    pub(super) fn forest_body(
        &self,
        data: &InventoryData,
        window: impl FnOnce(usize) -> Range<usize>,
    ) -> DependencyInventoryBody {
        let forest = &self.inventory.forest;
        let total = forest.trees.values().map(|tree| tree.projection.lines.len()).sum();
        let range = window(total);
        let current =
            self.inventory.selected.as_ref().and_then(|selected| forest.current(selected.key));
        let lines = range
            .clone()
            .map(|position| {
                let Some((_, line)) = forest.line(position) else {
                    return DependencyLineView::Message(copy::DEPENDENCY_TREE_INVALID.to_owned());
                };
                match line {
                    ForestLine::Message(text) => DependencyLineView::Message(text.clone()),
                    ForestLine::Package { key, row: tree } => {
                        let (Some(node), Some(facts)) =
                            (data.nodes.get(*key), data.facts.get(*key))
                        else {
                            return DependencyLineView::Message(
                                copy::DEPENDENCY_TREE_INVALID.to_owned(),
                            );
                        };
                        let mut row = inventory_row_view(*key, node, facts, &self.inventory);
                        row.selected = current == Some(position);
                        if !tree.expanded {
                            let Ok(count) = usize::try_from(tree.branch_advisories) else {
                                return DependencyLineView::Message(
                                    copy::DEPENDENCY_TREE_INVALID.to_owned(),
                                );
                            };
                            row.advisories = count;
                            row.severity = tree.branch_severity;
                            row.advisories_unchecked |= tree.branch_unchecked;
                        }
                        row.menu_open = row.menu_open && forest.menu == Some(position);
                        DependencyLineView::Tree {
                            position,
                            row: Box::new(row),
                            tree: tree.clone(),
                        }
                    }
                }
            })
            .collect();
        DependencyInventoryBody::Rows {
            lines,
            total,
            first: range.start,
            shown: forest.trees.values().map(|tree| tree.projection.keys.len()).sum(),
        }
    }

    pub fn toggle_inventory_tree(&mut self, position: usize) {
        let forest = &mut self.inventory.forest;
        let Some((manifest, ForestLine::Package { row, .. })) = forest.line(position) else {
            return;
        };
        if !row.expandable {
            return;
        }
        let (manifest, path, open) = (manifest.clone(), row.path.clone(), row.expanded);
        let Some(entry) = self.inventory.forest.trees.get_mut(&manifest) else { return };
        let filtered = entry.projection.filtered;
        let toggles =
            Arc::make_mut(if filtered { &mut entry.collapsed } else { &mut entry.expanded });
        if open == filtered {
            toggles.insert(path);
        } else {
            toggles.remove(&path);
        }
        entry.invalidate();
    }

    pub fn open_inventory_tree_menu(&mut self, position: usize) {
        if let Some((_, ForestLine::Package { key, .. })) = self.inventory.forest.line(position) {
            self.inventory.menu = Some(*key);
            self.inventory.forest.menu = Some(position);
        }
    }

    pub fn select_inventory_tree(&mut self, position: usize) -> Option<DependencySelection> {
        let (manifest, ForestLine::Package { key, row }) = self.inventory.forest.line(position)?
        else {
            return None;
        };
        let (manifest, key, mut path, reference) =
            (manifest.clone(), *key, row.path.clone(), row.reference);
        if reference {
            let entry = self.inventory.forest.trees.get_mut(&manifest)?;
            let prepared = entry.tree.as_ref()?;
            path = prepared.rows.get(*path.last()?)?.path.clone();
            for length in 1..path.len() {
                Arc::make_mut(&mut entry.expanded).insert(path[..length].to_vec());
                Arc::make_mut(&mut entry.collapsed).remove(&path[..length]);
            }
            entry.invalidate();
        }
        let selection = self.select_package(key);
        self.inventory.forest.cursor = Some((manifest, path));
        self.inventory.forest.reveal = reference;
        selection
    }

    pub(super) fn step_forest(
        &mut self,
        step: DependencyStep,
    ) -> Option<(usize, DependencySelection)> {
        let forest = &self.inventory.forest;
        let current =
            self.inventory.selected.as_ref().and_then(|selected| forest.current(selected.key));
        let total = forest.trees.values().map(|entry| entry.projection.lines.len()).sum();
        let package =
            |position| matches!(forest.line(position), Some((_, ForestLine::Package { .. })));
        let position = match (current, step) {
            (None, _) => (0..total).find(|&position| package(position))?,
            (Some(current), DependencyStep::Open) => current,
            (Some(current), DependencyStep::Next) => {
                (current + 1..total).find(|&position| package(position)).or(Some(current))?
            }
            (Some(current), DependencyStep::Previous) => {
                (0..current).rev().find(|&position| package(position)).or(Some(current))?
            }
        };
        self.select_inventory_tree(position).map(|selection| (position, selection))
    }

    pub fn tree_horizontal(&mut self, expand: bool) -> Option<(usize, DependencySelection)> {
        if !self.tree_mode() {
            return None;
        }
        let forest = &self.inventory.forest;
        let position = forest.current(self.inventory.selected.as_ref()?.key)?;
        let (manifest, ForestLine::Package { row, .. }) = forest.line(position)? else {
            return None;
        };
        if row.expandable && row.expanded != expand {
            self.toggle_inventory_tree(position);
            return None;
        }
        let target = if expand && row.expanded {
            position + 1
        } else if !expand && row.depth > 0 {
            let entry = forest.trees.get(manifest)?;
            let local = *entry.projection.paths.get(&row.path)?;
            position - local + entry.projection.paths.get(&row.path[..row.path.len() - 1])?
        } else {
            return None;
        };
        self.select_inventory_tree(target).map(|selection| (target, selection))
    }
}

#[derive(Debug)]
pub struct PreparedTree {
    tree: Arc<DependencyTreeView>,
    keys: Vec<usize>,
    rows: Vec<TreeRowView>,
}

impl PreparedTree {
    fn new(
        tree: DependencyTreeView,
        facts: &[NodeFacts],
        by_identity: &HashMap<DependencyIdentity, usize>,
    ) -> Result<Self> {
        let invalid = || invalid(copy::DEPENDENCY_TREE_INVALID);
        let keys = tree
            .nodes
            .iter()
            .map(|node| by_identity.get(&node.identity).copied().ok_or_else(invalid))
            .collect::<Result<Vec<_>>>()?;
        let resolved = keys
            .iter()
            .map(|&key| {
                let facts = facts.get(key).ok_or_else(invalid)?;
                Ok((facts.status, u32::try_from(facts.findings.len()).map_err(|_| invalid())?))
            })
            .collect::<Result<Vec<_>>>()?;
        let mut uses = vec![0; tree.nodes.len()];
        for (index, node) in tree.nodes.iter().enumerate() {
            for &child in &node.children {
                if child as usize <= index {
                    return Err(invalid());
                }
                *uses.get_mut(child as usize).ok_or_else(invalid)? += 1;
            }
        }
        let mut descendants = vec![BranchMembers::default(); tree.nodes.len()];
        let mut rows: Vec<TreeRowView> = Vec::with_capacity(tree.nodes.len());
        for index in (0..tree.nodes.len()).rev() {
            let children = &tree.nodes[index].children;
            let mut members =
                match children.iter().max_by_key(|&&child| descendants[child as usize].nodes.len())
                {
                    Some(&child) if uses[child as usize] == 1 => {
                        std::mem::take(&mut descendants[child as usize])
                    }
                    Some(&child) => descendants[child as usize].clone(),
                    None => BranchMembers::default(),
                };
            let mut severity = facts[keys[index]].severity;
            let mut unchecked = facts[keys[index]].unchecked;
            for &child in children {
                let child = child as usize;
                for &member in &descendants[child].nodes {
                    members.insert(member, &tree, &resolved).map_err(|TreeInvalid| invalid())?;
                }
                let row = &rows[tree.nodes.len() - child - 1];
                severity = severity.max(row.branch_severity);
                unchecked |= row.branch_unchecked;
                uses[child] -= 1;
                if uses[child] == 0 {
                    descendants[child] = BranchMembers::default();
                }
            }
            members.insert(index, &tree, &resolved).map_err(|TreeInvalid| invalid())?;
            let mut row = TreeRowView::new(&tree.nodes[index], resolved[index], members.totals());
            row.branch_severity = severity;
            row.branch_unchecked = unchecked;
            rows.push(row);
            descendants[index] = members;
        }
        drop(descendants);
        rows.reverse();
        let mut stack: Vec<_> = tree.roots.iter().rev().map(|&root| vec![root as usize]).collect();
        while let Some(path) = stack.pop() {
            let index = *path.last().ok_or_else(invalid)?;
            let row = rows.get_mut(index).ok_or_else(invalid)?;
            if !row.path.is_empty() {
                continue;
            }
            row.path = path.clone();
            stack.extend(
                tree.nodes[index]
                    .children
                    .iter()
                    .rev()
                    .map(|&child| path.iter().copied().chain([child as usize]).collect()),
            );
        }
        Ok(Self { tree: Arc::new(tree), keys, rows })
    }
}

fn project_manifest(
    prepared: &PreparedTree,
    (nodes, facts): (&[DependencyNode], &[NodeFacts]),
    filter: Option<FacetFilter<'_>>,
    expanded: &BTreeSet<Vec<usize>>,
    collapsed: &BTreeSet<Vec<usize>>,
    cancelled: &AtomicBool,
) -> Result<Option<ForestProjection>> {
    let tree = &prepared.tree;
    let invalid = || invalid(copy::DEPENDENCY_TREE_INVALID);
    let mut retained = vec![true; tree.nodes.len()];
    if let Some(filter) = &filter {
        for index in (0..tree.nodes.len()).rev() {
            if cancelled.load(Ordering::Relaxed) {
                return Ok(None);
            }
            let key = prepared.keys[index];
            retained[index] = filter
                .passes(nodes.get(key).ok_or_else(invalid)?, facts.get(key).ok_or_else(invalid)?)
                || tree.nodes[index].children.iter().any(|&child| retained[child as usize]);
        }
    }
    let mut projection = ForestProjection {
        filtered: filter.is_some(),
        lines: vec![ForestLine::Message(tree.manifest.clone())],
        ..ForestProjection::default()
    };
    let mut stack: Vec<_> = tree.roots.iter().rev().map(|&root| vec![root as usize]).collect();
    while let Some(path) = stack.pop() {
        if cancelled.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let index = *path.last().ok_or_else(invalid)?;
        if !*retained.get(index).ok_or_else(invalid)? {
            continue;
        }
        let mut row = prepared.rows.get(index).ok_or_else(invalid)?.clone();
        let children = &tree.nodes[index].children;
        row.reference = row.path != path;
        row.expandable = !row.reference && children.iter().any(|&child| retained[child as usize]);
        row.expanded = row.expandable
            && if filter.is_some() { !collapsed.contains(&path) } else { expanded.contains(&path) };
        row.depth = path.len() - 1;
        if row.expanded {
            stack.extend(
                children
                    .iter()
                    .rev()
                    .map(|&child| path.iter().copied().chain([child as usize]).collect()),
            );
        }
        row.path = path;
        row.status = facts.get(prepared.keys[index]).ok_or_else(invalid)?.status;
        let position = projection.lines.len();
        projection.keys.entry(prepared.keys[index]).or_insert(position);
        projection.paths.insert(row.path.clone(), position);
        projection
            .lines
            .push(ForestLine::Package { key: prepared.keys[index], row: Box::new(row) });
    }
    if tree.truncated {
        projection.lines.push(ForestLine::Message(copy::DEPENDENCY_TREE_TRUNCATED.to_owned()));
    }
    Ok(Some(projection))
}
