use super::*;
use crate::model::dependency_explore::{
    BranchTotals, Fold, NodeState, TreeInvalid, TreeRowView, child_guides, family_split,
    problems_within,
};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};

type IdentityPath = Vec<DependencyIdentity>;

#[derive(Debug, Default)]
pub(super) struct ForestState {
    pub enabled: bool,
    pub(super) all: bool,
    pub(super) trees: BTreeMap<String, ManifestTree>,
    filter: Option<(Vec<FacetValue>, String)>,
    pub(super) cursor: Option<(String, IdentityPath)>,
    menu: Option<(String, IdentityPath)>,
    reveal: bool,
    projections: LoadGate,
}

#[derive(Debug, Default)]
pub(super) struct ManifestTree {
    tree: Option<Arc<PreparedTree>>,
    revision: String,
    requested: bool,
    opened: Opened,
    projection: ForestProjection,
    dirty: bool,
    cancelled: Arc<AtomicBool>,
    generation: u64,
}

impl ManifestTree {
    fn set_open(&mut self, path: IdentityPath, auto: bool, open: bool) {
        let opened = &mut self.opened;
        let toggles =
            Arc::make_mut(if auto { &mut opened.collapsed } else { &mut opened.expanded });
        if open == auto {
            toggles.remove(&path);
        } else {
            toggles.insert(path);
        }
    }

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
    keys: HashMap<DependencyIdentity, usize>,
    paths: HashMap<IdentityPath, usize>,
    prepared: Option<Arc<PreparedTree>>,
    retained: Arc<Vec<bool>>,
}

#[derive(Debug, Clone)]
enum ForestLine {
    Message(String),
    Package { key: usize, row: Box<TreeRowView> },
    Family { parent: IdentityPath, row: Box<TreeRowView> },
}

impl ForestProjection {
    fn message(text: String) -> Self {
        Self { lines: vec![ForestLine::Message(text)], ..Self::default() }
    }

    fn failed(manifest: &str, error: &Error) -> Self {
        Self::message(format!("{manifest}: {error}"))
    }
}

impl ForestState {
    pub(super) fn close_menu(&mut self) {
        self.menu = None;
    }

    pub(super) fn reload(&mut self) {
        for tree in self.trees.values_mut() {
            tree.invalidate();
            tree.requested = false;
        }
    }

    pub(super) fn reconcile(&mut self, data: &InventoryData) {
        self.trees.retain(|manifest, _| data.manifests.contains(manifest));
        for entry in self.trees.values_mut() {
            entry.invalidate();
            if entry.revision != data.loaded.revision {
                entry.tree = None;
            }
        }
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

    fn current(&self, selected: &DependencyIdentity) -> Option<usize> {
        let (mut offset, mut first, mut ancestor) = (0, None, None);
        for (manifest, entry) in &self.trees {
            let projection = &entry.projection;
            if let Some(position) = projection.keys.get(selected) {
                let own = *manifest == selected.manifest_path;
                first =
                    if own { Some(offset + position) } else { first.or(Some(offset + position)) };
            }
            if let Some((current_manifest, path)) = &self.cursor
                && manifest == current_manifest
            {
                if let Some(position) = projection.paths.get(path)
                    && path.last() == Some(selected)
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

    pub fn toggle_only_problems(&mut self) {
        let forest = &mut self.inventory.forest;
        forest.all = !forest.all;
        forest.trees.values_mut().for_each(ManifestTree::invalidate);
        self.close_menu();
    }

    pub(super) fn only_problems(&self) -> Option<bool> {
        let any = self
            .inventory
            .data()
            .is_some_and(|data| data.facts.iter().any(|facts| facts.need().is_problem()));
        (self.tree_mode() && any).then_some(!self.inventory.forest.all)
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
        let nodes = Arc::clone(&data.nodes);
        let state = &mut self.inventory;
        let mut loads = Vec::new();
        for manifest in manifests {
            let entry = state.forest.trees.entry(manifest.clone()).or_insert_with(|| {
                let mut projection = ForestProjection::message(manifest.clone());
                projection.lines.extend(
                    nodes
                        .iter()
                        .filter(|node| {
                            node.manifest == manifest
                                && matches!(node.relation, DependencyRelation::Direct)
                        })
                        .map(|_| ForestLine::Message(copy::DEPENDENCY_TREE_LOADING.to_owned())),
                );
                ManifestTree { projection, ..ManifestTree::default() }
            });
            if entry.tree.is_some() || entry.requested {
                continue;
            }
            entry.requested = true;
            entry.revision = head.clone();
            let (nodes, facts, by_identity) =
                (Arc::clone(&nodes), Arc::clone(&facts), Arc::clone(&by_identity));
            let prepare: ForestPreparer = Box::new(move |tree| {
                PreparedTree::new(Arc::new(tree), &nodes, &facts, &by_identity).map(Arc::new)
            });
            loads.push((state.loads.current(), head.clone(), manifest, prepare));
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
            Err(error) => entry.projection = ForestProjection::failed(&manifest, &error),
        }
    }

    pub fn begin_forest_projection(&mut self) -> Vec<(String, u64, bool, ForestProjector)> {
        if !self.tree_mode() || self.inventory.matching {
            return Vec::new();
        }
        let Some(data) = self.inventory.data() else { return Vec::new() };
        let (nodes, facts, manifests, by_identity) = (
            Arc::clone(&data.nodes),
            Arc::clone(&data.facts),
            data.manifests.clone(),
            Arc::clone(&data.by_identity),
        );
        let query = self.inventory.normalised_query();
        let facets = self.inventory.facets.clone();
        let filtered = self.inventory.filtered();
        let only = !filtered && self.only_problems() == Some(true);
        let forest = &mut self.inventory.forest;
        let typing = forest.filter.as_ref().is_some_and(|(_, old_query)| *old_query != query);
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
            let refresh = !Arc::ptr_eq(&facts, &prepared.facts);
            let by_identity = Arc::clone(&by_identity);
            let (nodes, facts, manifests, facets, query) = (
                Arc::clone(&nodes),
                Arc::clone(&facts),
                manifests.clone(),
                facets.clone(),
                query.clone(),
            );
            let opened = entry.opened.clone();
            entry.dirty = false;
            entry.cancelled = Arc::default();
            let cancelled = Arc::clone(&entry.cancelled);
            let project: ForestProjector = Box::new(move || {
                if cancelled.load(Ordering::Relaxed) {
                    return Ok(None);
                }
                let filter =
                    FacetFilter { selected: &facets, query: &query, manifests: &manifests };
                let prepared = if refresh {
                    Arc::new(PreparedTree::new(
                        Arc::clone(&prepared.tree),
                        &nodes,
                        &facts,
                        &by_identity,
                    )?)
                } else {
                    prepared
                };
                project_manifest(
                    &prepared,
                    filtered.then_some(filter),
                    only,
                    &opened,
                    &cancelled,
                    None,
                )
            });
            entry.generation = forest.projections.begin();
            jobs.push((manifest.clone(), entry.generation, typing, project));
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
                    entry.tree = projection.prepared.clone();
                    entry.projection = projection;
                }
                Ok(None) => {}
                Err(error) => entry.projection = ForestProjection::failed(&manifest, &error),
            }
        }
        if self.inventory.forest.reveal
            && self.inventory.forest.cursor.is_none()
            && let Some(key) = self.inventory.selected.as_ref().map(|selected| selected.key)
        {
            self.reveal_forest_package(key);
        }
        self.retain_forest_menu();
    }

    fn retain_forest_menu(&mut self) {
        if self.tree_mode()
            && self.inventory.forest.menu.as_ref().is_some_and(|(manifest, path)| {
                self.inventory
                    .forest
                    .trees
                    .get(manifest)
                    .is_none_or(|entry| !entry.projection.paths.contains_key(path))
            })
        {
            self.close_menu();
        }
    }

    pub fn take_forest_reveal(&mut self) -> Option<usize> {
        let forest = &self.inventory.forest;
        if !forest.reveal {
            return None;
        }
        let (manifest, path) = forest.cursor.as_ref()?;
        forest.trees.get(manifest)?.projection.paths.get(path)?;
        let position = forest.current(&self.inventory.selected.as_ref()?.identity)?;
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
        window: impl FnOnce(usize) -> Range<usize>,
    ) -> DependencyInventoryBody {
        let forest = &self.inventory.forest;
        let total = forest.trees.values().map(|tree| tree.projection.lines.len()).sum();
        if total == 0 {
            return if self.inventory.filtered() {
                DependencyInventoryBody::NoMatches
            } else {
                DependencyInventoryBody::Loading
            };
        }
        let range = window(total);
        let current = self
            .inventory
            .selected
            .as_ref()
            .and_then(|selected| forest.current(&selected.identity));
        let lines = range
            .clone()
            .map(|position| {
                let Some((manifest, line)) = forest.line(position) else {
                    return DependencyLineView::Message(copy::DEPENDENCY_TREE_INVALID.to_owned());
                };
                match line {
                    ForestLine::Message(text) => DependencyLineView::Message(text.clone()),
                    ForestLine::Family { row, .. } => {
                        DependencyLineView::Family { position, tree: row.clone() }
                    }
                    ForestLine::Package { key, row: tree } => {
                        let projection = &forest.trees[manifest].projection;
                        let Some(prepared) = projection.prepared.as_ref() else {
                            return DependencyLineView::Message(
                                copy::DEPENDENCY_TREE_INVALID.to_owned(),
                            );
                        };
                        let (Some(node), Some(facts)) =
                            (prepared.nodes.get(*key), prepared.facts.get(*key))
                        else {
                            return DependencyLineView::Message(
                                copy::DEPENDENCY_TREE_INVALID.to_owned(),
                            );
                        };
                        let mut row = inventory_row_view(*key, node, facts, &self.inventory);
                        row.selected = current == Some(position);
                        row.menu_open = self.tree_mode()
                            && self.inventory.menu.is_some()
                            && forest.menu.as_ref().is_some_and(|(owner, path)| {
                                owner == manifest
                                    && prepared.identity_path(&tree.path).as_ref() == Some(path)
                            });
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
            shown: forest
                .trees
                .values()
                .flat_map(|tree| tree.projection.keys.keys())
                .collect::<HashSet<_>>()
                .len(),
        }
    }

    pub fn toggle_inventory_tree(&mut self, position: usize) {
        let pending_filtered = self.inventory.filtered();
        let forest = &mut self.inventory.forest;
        let Some((manifest, line)) = forest.line(position) else {
            return;
        };
        let manifest = manifest.clone();
        let line = line.clone();
        let Some(entry) = self.inventory.forest.trees.get_mut(&manifest) else { return };
        let Some(prepared) = entry.projection.prepared.clone() else { return };
        let filtered = entry.projection.filtered;
        match line {
            ForestLine::Message(_) => return,
            ForestLine::Family { parent, .. } => {
                let families = Arc::make_mut(&mut entry.opened.families);
                if !families.remove(&parent) {
                    families.insert(parent);
                }
            }
            ForestLine::Package { row, .. } => {
                if !row.expandable {
                    return;
                }
                let Some(path) = prepared.identity_path(&row.path) else { return };
                let auto = filtered || row.inside > 0;
                let open = entry.opened.open(&path, auto);
                entry.set_open(path.clone(), auto, !open);
                if pending_filtered != filtered {
                    entry.set_open(path, pending_filtered || row.inside > 0, !open);
                }
            }
        }
        entry.invalidate();
        let retained = Arc::clone(&entry.projection.retained);
        match project_manifest(
            &prepared,
            None,
            false,
            &entry.opened,
            &AtomicBool::new(false),
            Some((filtered, retained)),
        ) {
            Ok(Some(projection)) => entry.projection = projection,
            Ok(None) => {}
            Err(error) => entry.projection = ForestProjection::failed(&manifest, &error),
        }
        self.retain_forest_menu();
    }

    pub fn open_inventory_tree_menu(&mut self, position: usize) {
        let Some((manifest, ForestLine::Package { key, row })) =
            self.inventory.forest.line(position)
        else {
            return;
        };
        let projection = &self.inventory.forest.trees[manifest].projection;
        let Some(prepared) = projection.prepared.as_ref() else { return };
        let Some(node) = prepared.nodes.get(*key) else { return };
        let Some(path) = prepared.identity_path(&row.path) else { return };
        let menu =
            self.inventory.data().and_then(|data| data.by_identity.get(&node.identity).copied());
        let manifest = manifest.clone();
        self.inventory.menu = menu;
        self.inventory.forest.menu = Some((manifest, path));
    }

    pub fn select_inventory_tree(&mut self, position: usize) -> Option<DependencySelection> {
        let (manifest, ForestLine::Package { key, row }) = self.inventory.forest.line(position)?
        else {
            return None;
        };
        let entry = self.inventory.forest.trees.get(manifest)?;
        let prepared = entry.projection.prepared.as_ref()?;
        let identity = &prepared.nodes.get(*key)?.identity;
        let key = *self.inventory.data()?.by_identity.get(identity)?;
        let (manifest, path, reference) = (manifest.clone(), row.path.clone(), row.reference);
        let path = if reference { prepared.rows.get(*path.last()?)?.path.clone() } else { path };
        let path = prepared.identity_path(&path)?;
        let selection = self.select_package(key);
        self.reveal_forest_path(manifest, path, reference);
        selection
    }

    fn reveal_forest_path(&mut self, manifest: String, path: IdentityPath, reveal: bool) {
        if reveal && let Some(entry) = self.inventory.forest.trees.get_mut(&manifest) {
            for length in 1..path.len() {
                Arc::make_mut(&mut entry.opened.expanded).insert(path[..length].to_vec());
                Arc::make_mut(&mut entry.opened.collapsed).remove(&path[..length]);
            }
            entry.invalidate();
        }
        self.inventory.forest.cursor = Some((manifest, path));
        self.inventory.forest.reveal = reveal;
    }

    pub(super) fn reveal_forest_package(&mut self, key: usize) {
        self.inventory.forest.reveal = true;
        let clean = self
            .inventory
            .data()
            .and_then(|data| data.facts.get(key))
            .is_some_and(|facts| !facts.need().is_problem());
        if clean && self.only_problems() == Some(true) {
            self.toggle_only_problems();
        }
        let own = self
            .inventory
            .data()
            .and_then(|data| data.nodes.get(key))
            .and_then(|node| self.inventory.forest.trees.get_key_value(&node.manifest));
        let target =
            own.into_iter().chain(&self.inventory.forest.trees).find_map(|(manifest, entry)| {
                let tree = entry.tree.as_ref().or(entry.projection.prepared.as_ref())?;
                let identity = &self.inventory.data()?.nodes.get(key)?.identity;
                let index = tree.tree.nodes.iter().position(|node| node.identity == *identity)?;
                Some((manifest.clone(), tree.identity_path(&tree.rows.get(index)?.path)?))
            });
        if let Some((manifest, path)) = target {
            self.reveal_forest_path(manifest, path, true);
        }
    }

    pub(super) fn step_forest(
        &mut self,
        step: DependencyStep,
    ) -> Option<(usize, DependencySelection)> {
        self.close_menu();
        let forest = &self.inventory.forest;
        let current = self
            .inventory
            .selected
            .as_ref()
            .and_then(|selected| forest.current(&selected.identity));
        let total = forest.trees.values().map(|entry| entry.projection.lines.len()).sum();
        let package =
            |position| matches!(forest.line(position), Some((_, ForestLine::Package { .. })));
        let position = match (current, step) {
            (None, _) => (0..total).find(|&position| package(position))?,
            (Some(_), DependencyStep::Open) => return None,
            (Some(current), DependencyStep::Next) => {
                (current + 1..total).find(|&position| package(position))?
            }
            (Some(current), DependencyStep::Previous) => {
                (0..current).rev().find(|&position| package(position))?
            }
        };
        self.select_inventory_tree(position).map(|selection| (position, selection))
    }

    pub fn tree_horizontal(&mut self, expand: bool) -> Option<(usize, DependencySelection)> {
        if !self.tree_mode() {
            return None;
        }
        self.close_menu();
        let forest = &self.inventory.forest;
        let position = forest.current(&self.inventory.selected.as_ref()?.identity)?;
        let (manifest, ForestLine::Package { row, .. }) = forest.line(position)? else {
            return None;
        };
        let entry = forest.trees.get(manifest)?;
        let path = entry.projection.prepared.as_ref()?.identity_path(&row.path)?;
        let open = entry.opened.open(&path, entry.projection.filtered || row.inside > 0);
        if row.expandable && open != expand {
            self.toggle_inventory_tree(position);
            return None;
        }
        let target = if expand && row.expandable && open {
            position + 1
        } else if !expand && row.depth > 0 {
            let local = *entry.projection.paths.get(&path)?;
            position - local + entry.projection.paths.get(&path[..path.len() - 1])?
        } else {
            return None;
        };
        self.select_inventory_tree(target).map(|selection| (target, selection))
    }
}

#[derive(Debug)]
pub struct PreparedTree {
    tree: Arc<DependencyTreeView>,
    nodes: Arc<Vec<DependencyNode>>,
    facts: Arc<Vec<NodeFacts>>,
    keys: Vec<usize>,
    resolved: Vec<NodeState>,
    order: Vec<usize>,
    rows: Vec<TreeRowView>,
}

impl PreparedTree {
    fn identity_path(&self, path: &[usize]) -> Option<IdentityPath> {
        path.iter().map(|&index| Some(self.tree.nodes.get(index)?.identity.clone())).collect()
    }

    fn new(
        tree: Arc<DependencyTreeView>,
        nodes: &Arc<Vec<DependencyNode>>,
        facts: &Arc<Vec<NodeFacts>>,
        by_identity: &HashMap<DependencyIdentity, usize>,
    ) -> Result<Self> {
        let invalid = || invalid(copy::DEPENDENCY_TREE_INVALID.as_str());
        let keys = tree
            .nodes
            .iter()
            .map(|node| by_identity.get(&node.identity).copied().ok_or_else(invalid))
            .collect::<Result<Vec<_>>>()?;
        let resolved = keys
            .iter()
            .zip(&tree.nodes)
            .map(|(&key, shown)| {
                let node = nodes.get(key).ok_or_else(invalid)?;
                let facts = facts.get(key).ok_or_else(invalid)?;
                facts.node_state(node, &shown.version).map_err(|_| invalid())
            })
            .collect::<Result<Vec<_>>>()?;
        let mut edges = tree.nodes.iter().flat_map(|node| &node.children);
        if edges.any(|&child| child as usize >= tree.nodes.len()) {
            return Err(invalid());
        }
        let order = postorder(&tree);
        let mut rows: Vec<TreeRowView> = tree
            .nodes
            .iter()
            .zip(&resolved)
            .zip(branches(&tree, &order, &resolved))
            .map(|((node, state), branch)| TreeRowView::new(node, state.clone(), branch))
            .collect();
        for &root in &tree.roots {
            let index = root as usize;
            rows.get_mut(index).ok_or_else(invalid)?.path = vec![index];
        }
        let mut stack: Vec<_> = tree.roots.iter().rev().map(|&root| vec![root as usize]).collect();
        while let Some(path) = stack.pop() {
            let index = *path.last().ok_or_else(invalid)?;
            let row = rows.get_mut(index).ok_or_else(invalid)?;
            if !row.path.is_empty() && row.path != path {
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
        let (nodes, facts) = (Arc::clone(nodes), Arc::clone(facts));
        Ok(Self { tree, nodes, facts, keys, resolved, order, rows })
    }
}

fn postorder(tree: &DependencyTreeView) -> Vec<usize> {
    let mut seen = vec![false; tree.nodes.len()];
    let mut order = Vec::with_capacity(tree.nodes.len());
    let mut stack: Vec<_> = (0..tree.nodes.len()).rev().map(|index| (index, false)).collect();
    while let Some((index, walked)) = stack.pop() {
        if walked {
            order.push(index);
        } else if !std::mem::replace(&mut seen[index], true) {
            stack.push((index, true));
            stack.extend(tree.nodes[index].children.iter().map(|&child| (child as usize, false)));
        }
    }
    order
}

fn until_stable(order: &[usize], mut grow: impl FnMut(usize) -> bool) {
    while order.iter().fold(false, |grown, &index| grow(index) | grown) {}
}

fn branches(
    tree: &DependencyTreeView,
    order: &[usize],
    resolved: &[NodeState],
) -> Vec<BranchTotals> {
    let words = tree.nodes.len().div_ceil(u64::BITS as usize);
    let bit = |index: usize| (index / u64::BITS as usize, 1_u64 << (index % u64::BITS as usize));
    let mut troubled = vec![0; words];
    for (index, _) in resolved.iter().enumerate().filter(|(_, state)| state.troubled) {
        let (word, mask) = bit(index);
        troubled[word] |= mask;
    }
    let mut reached = vec![vec![0_u64; words]; tree.nodes.len()];
    for (index, own) in reached.iter_mut().enumerate() {
        let (word, mask) = bit(index);
        own[word] |= mask;
    }
    until_stable(order, |index| {
        let mut own = std::mem::take(&mut reached[index]);
        let mut grown = false;
        for &child in &tree.nodes[index].children {
            for (word, other) in own.iter_mut().zip(&reached[child as usize]) {
                grown |= *other & !*word != 0;
                *word |= other;
            }
        }
        reached[index] = own;
        grown
    });
    reached
        .iter()
        .map(|own| BranchTotals {
            problems: own.iter().zip(&troubled).map(|(a, b)| (a & b).count_ones() as usize).sum(),
            members: own.iter().map(|word| word.count_ones() as usize).sum(),
        })
        .collect()
}

#[derive(Debug, Default, Clone)]
struct Opened {
    expanded: Arc<HashSet<IdentityPath>>,
    collapsed: Arc<HashSet<IdentityPath>>,
    families: Arc<HashSet<IdentityPath>>,
}

impl Opened {
    fn open(&self, path: &IdentityPath, auto: bool) -> bool {
        if auto { !self.collapsed.contains(path) } else { self.expanded.contains(path) }
    }
}

struct Pending {
    path: Vec<usize>,
    guides: Vec<bool>,
    last: bool,
    family: Option<(usize, usize)>,
}

fn project_manifest(
    prepared: &Arc<PreparedTree>,
    filter: Option<FacetFilter<'_>>,
    only_problems: bool,
    opened: &Opened,
    cancelled: &AtomicBool,
    retained_rows: Option<(bool, Arc<Vec<bool>>)>,
) -> Result<Option<ForestProjection>> {
    let tree = &prepared.tree;
    let (nodes, facts) = (&prepared.nodes, &prepared.facts);
    let invalid = || invalid(copy::DEPENDENCY_TREE_INVALID.as_str());
    let filtered =
        filter.is_some() || retained_rows.as_ref().is_some_and(|(filtered, _)| *filtered);
    let mut retained = match retained_rows {
        Some((_, retained)) => retained,
        None => Arc::new(vec![true; tree.nodes.len()]),
    };
    if only_problems && filter.is_none() {
        let retained = Arc::make_mut(&mut retained);
        for (index, row) in prepared.rows.iter().enumerate() {
            retained[index] = row.troubled || row.inside > 0;
        }
    }
    if let Some(filter) = &filter {
        let retained = Arc::make_mut(&mut retained);
        for (index, &key) in prepared.keys.iter().enumerate() {
            if cancelled.load(Ordering::Relaxed) {
                return Ok(None);
            }
            retained[index] = filter.passes(
                nodes.get(key).ok_or_else(invalid)?,
                facts.get(key).ok_or_else(invalid)?,
                &tree.manifest,
            );
        }
        until_stable(&prepared.order, |index| {
            let grown = !retained[index]
                && tree.nodes[index].children.iter().any(|&child| retained[child as usize]);
            retained[index] |= grown;
            grown
        });
    }
    let mut projection = ForestProjection {
        filtered,
        prepared: Some(Arc::clone(prepared)),
        lines: vec![ForestLine::Message(tree.manifest.clone())],
        ..ForestProjection::default()
    };
    let mut stack = Vec::new();
    let roots = tree.roots.iter().map(|&root| root as usize);
    for root in roots.rev().filter(|&root| retained.get(root) == Some(&true)) {
        stack.push(Pending { path: vec![root], guides: Vec::new(), last: true, family: None });
    }
    while let Some(Pending { path, guides, last, family }) = stack.pop() {
        if cancelled.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let depth = path.len() - 1;
        if let Some((count, inside)) = family {
            let parent = prepared.identity_path(&path).ok_or_else(invalid)?;
            let open = opened.families.contains(&parent);
            let mut row = TreeRowView::folded(Fold::Family(count), open, inside);
            (row.depth, row.guides, row.last) = (depth + 1, guides, last);
            projection.lines.push(ForestLine::Family { parent, row: Box::new(row) });
            continue;
        }
        let index = *path.last().ok_or_else(invalid)?;
        let mut row = prepared.rows.get(index).ok_or_else(invalid)?.clone();
        let (rest, members) = family_split(
            tree,
            tree.nodes[index]
                .children
                .iter()
                .map(|&child| child as usize)
                .filter(|&child| retained.get(child) == Some(&true)),
        )
        .map_err(|TreeInvalid| invalid())?;
        row.reference = row.path != path;
        row.expandable = !row.reference && !(rest.is_empty() && members.is_empty());
        let identity_path = prepared.identity_path(&path).ok_or_else(invalid)?;
        let auto = filtered || row.inside > 0;
        row.expanded = row.expandable && opened.open(&identity_path, auto);
        (row.depth, row.last) = (depth, last);
        if row.expanded {
            let nested = child_guides(depth, &guides, last);
            let child = |child: usize, last: bool| Pending {
                path: path.iter().copied().chain([child]).collect(),
                guides: nested.clone(),
                last,
                family: None,
            };
            if !members.is_empty() {
                let open = opened.families.contains(&identity_path);
                if open {
                    for (position, &member) in members.iter().enumerate().rev() {
                        stack.push(child(member, position + 1 == members.len()));
                    }
                }
                stack.push(Pending {
                    path: path.clone(),
                    guides: nested.clone(),
                    last: !open,
                    family: Some((
                        members.len(),
                        problems_within(tree, &members, &prepared.resolved)
                            .map_err(|TreeInvalid| invalid())?,
                    )),
                });
            }
            for (position, &next) in rest.iter().enumerate().rev() {
                stack.push(child(next, position + 1 == rest.len() && members.is_empty()));
            }
        }
        row.guides = guides;
        row.path = path;
        row.status = facts.get(prepared.keys[index]).ok_or_else(invalid)?.shown();
        let position = projection.lines.len();
        projection.keys.entry(tree.nodes[index].identity.clone()).or_insert(position);
        projection.paths.insert(identity_path, position);
        projection
            .lines
            .push(ForestLine::Package { key: prepared.keys[index], row: Box::new(row) });
    }
    if tree.truncated {
        projection.lines.push(ForestLine::Message(copy::DEPENDENCY_TREE_TRUNCATED.to_owned()));
    } else if filtered && projection.paths.is_empty() {
        projection.lines.clear();
    }
    projection.retained = retained;
    Ok(Some(projection))
}
