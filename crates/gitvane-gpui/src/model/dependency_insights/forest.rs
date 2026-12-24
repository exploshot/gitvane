use super::*;
use crate::model::dependency_explore::{TreeFilter, TreeInvalid, TreeRowView, tree_rows};
use shared_types::DependencyTreeView;

#[derive(Debug, Default)]
pub(super) struct ForestState {
    pub enabled: bool,
    trees: BTreeMap<String, ManifestTree>,
    expanded: BTreeMap<String, BTreeSet<Vec<usize>>>,
    collapsed: BTreeMap<String, BTreeSet<Vec<usize>>>,
    cache: Option<ForestProjection>,
    pending: Option<Arc<InventoryShape>>,
    projections: LoadGate,
    cursor: Option<(String, Vec<usize>)>,
}

#[derive(Debug)]
enum ManifestTree {
    Loading,
    Ready(Arc<DependencyTreeView>),
    Unavailable(String),
}

pub type ForestProjector = Box<dyn FnOnce() -> Result<ForestProjection> + Send>;

#[derive(Debug)]
pub struct ForestProjection {
    shape: Arc<InventoryShape>,
    lines: Arc<Vec<ForestLine>>,
}

#[derive(Debug, Clone)]
enum ForestLine {
    Message(String),
    Package { key: usize, manifest: String, row: TreeRowView },
}

impl ForestState {
    fn invalidate(&mut self) {
        self.projections.begin();
        self.cache = None;
        self.pending = None;
    }

    pub fn reset(&mut self) {
        let enabled = self.enabled;
        let mut projections = std::mem::take(&mut self.projections);
        projections.begin();
        *self = Self { enabled, projections, ..Self::default() };
    }
}

impl DependencyInsightsModel {
    pub fn tree_mode(&self) -> bool {
        self.inventory.forest.enabled && !self.inventory.compare
    }

    pub fn set_tree_mode(&mut self, enabled: bool) {
        self.inventory.forest.enabled = enabled;
        self.inventory.menu = None;
    }

    pub fn begin_forest(&mut self) -> Vec<(u64, String, String)> {
        if !self.tree_mode() {
            return Vec::new();
        }
        let Some(data) = self.inventory.data() else { return Vec::new() };
        let manifests = data.manifests.clone();
        let head = data.loaded.revision.clone();
        let state = &mut self.inventory;
        let mut loads = Vec::new();
        for manifest in manifests {
            if !state.forest.trees.contains_key(&manifest) {
                state.forest.trees.insert(manifest.clone(), ManifestTree::Loading);
                loads.push((state.loads.current(), head.clone(), manifest));
            }
        }
        if !loads.is_empty() {
            state.forest.invalidate();
        }
        loads
    }

    pub fn apply_forest(
        &mut self,
        generation: u64,
        manifest: String,
        result: Result<DependencyTreeView>,
    ) {
        if self.inventory.loads.admits(generation) {
            self.inventory.forest.trees.insert(
                manifest,
                match result {
                    Ok(tree) => ManifestTree::Ready(Arc::new(tree)),
                    Err(error) => ManifestTree::Unavailable(error.to_string()),
                },
            );
            self.inventory.forest.invalidate();
        }
    }

    pub fn begin_forest_projection(&mut self) -> Option<(u64, ForestProjector)> {
        if !self.tree_mode() {
            return None;
        }
        let data = self.inventory.data()?;
        let shape = self.shape(data);
        let forest = &self.inventory.forest;
        if forest.cache.as_ref().is_some_and(|cache| Arc::ptr_eq(&cache.shape, &shape))
            || forest.pending.as_ref().is_some_and(|pending| Arc::ptr_eq(pending, &shape))
        {
            return None;
        }
        let query = self.inventory.normalised_query();
        let filter = FacetFilter {
            selected: &self.inventory.facets,
            query: &query,
            manifests: &data.manifests,
        };
        let jobs: Vec<_> = data
            .manifests
            .iter()
            .map(|manifest| {
                let input = match forest.trees.get(manifest) {
                    Some(ManifestTree::Ready(tree)) => self
                        .prepare_manifest(data, Arc::clone(tree), &filter)
                        .map_err(|error| error.to_string()),
                    Some(ManifestTree::Unavailable(reason)) => Err(reason.clone()),
                    _ => Err(copy::DEPENDENCY_TREE_LOADING.to_owned()),
                };
                (manifest.clone(), input)
            })
            .collect();
        let forest = &mut self.inventory.forest;
        forest.pending = Some(Arc::clone(&shape));
        let generation = forest.projections.begin();
        Some((
            generation,
            Box::new(move || {
                let mut lines = Vec::new();
                for (manifest, input) in jobs {
                    match input.and_then(|input| {
                        project_manifest(input).map_err(|error| error.to_string())
                    }) {
                        Ok(rows) if rows.is_empty() => {}
                        Ok(rows) => {
                            lines.push(ForestLine::Message(manifest));
                            lines.extend(rows);
                        }
                        Err(reason) => {
                            lines.push(ForestLine::Message(format!("{manifest}: {reason}")))
                        }
                    }
                }
                Ok(ForestProjection { shape, lines: Arc::new(lines) })
            }),
        ))
    }

    pub fn apply_forest_projection(&mut self, generation: u64, result: Result<ForestProjection>) {
        let forest = &mut self.inventory.forest;
        if forest.projections.admits(generation) {
            forest.cache = Some(match result {
                Ok(projection) => projection,
                Err(error) => {
                    let Some(shape) = forest.pending.take() else { return };
                    ForestProjection {
                        shape,
                        lines: Arc::new(vec![ForestLine::Message(error.to_string())]),
                    }
                }
            });
            forest.pending = None;
        }
    }

    fn forest_lines(
        &self,
        data: &InventoryData,
        shape: &Arc<InventoryShape>,
    ) -> Arc<Vec<ForestLine>> {
        match self.inventory.forest.cache.as_ref().filter(|cache| Arc::ptr_eq(&cache.shape, shape))
        {
            Some(cache) => Arc::clone(&cache.lines),
            None => Arc::new(
                data.manifests
                    .iter()
                    .map(|manifest| {
                        ForestLine::Message(format!(
                            "{manifest}: {}",
                            copy::DEPENDENCY_TREE_LOADING
                        ))
                    })
                    .collect(),
            ),
        }
    }

    fn prepare_manifest(
        &self,
        data: &InventoryData,
        tree: Arc<DependencyTreeView>,
        filter: &FacetFilter,
    ) -> Result<PreparedTree> {
        let invalid = || invalid(copy::DEPENDENCY_TREE_INVALID);
        let keys = tree
            .nodes
            .iter()
            .map(|node| {
                data.by_name
                    .get(&node.identity.name)
                    .and_then(|keys| {
                        keys.iter().copied().find(|&key| {
                            data.nodes
                                .get(key)
                                .is_some_and(|candidate| candidate.identity == node.identity)
                        })
                    })
                    .ok_or_else(invalid)
            })
            .collect::<Result<Vec<_>>>()?;
        let resolved = tree
            .nodes
            .iter()
            .map(|node| data.node_status(&node.identity))
            .collect::<Result<Vec<_>>>()?;
        let filtered =
            !self.inventory.facets.is_empty() || !self.inventory.normalised_query().is_empty();
        let mut matching = Vec::new();
        for (index, &key) in keys.iter().enumerate() {
            if filter.passes(
                data.nodes.get(key).ok_or_else(invalid)?,
                data.facts.get(key).ok_or_else(invalid)?,
            ) {
                matching.push(index);
            }
        }
        let forest = &self.inventory.forest;
        Ok(PreparedTree {
            expanded: forest
                .expanded
                .get(&tree.manifest)
                .into_iter()
                .flat_map(|paths| paths.iter().cloned())
                .collect(),
            collapsed: forest
                .collapsed
                .get(&tree.manifest)
                .cloned()
                .into_iter()
                .flatten()
                .collect(),
            tree,
            keys,
            resolved,
            matching: filtered.then_some(matching),
        })
    }

    pub(super) fn forest_body(
        &self,
        data: &InventoryData,
        shape: &Arc<InventoryShape>,
        window: impl FnOnce(usize) -> Range<usize>,
    ) -> DependencyInventoryBody {
        let lines = self.forest_lines(data, shape);
        if lines.is_empty() {
            return DependencyInventoryBody::Rows {
                lines: vec![DependencyLineView::Message(
                    copy::DEPENDENCY_INVENTORY_EMPTY.to_owned(),
                )],
                total: 1,
                first: 0,
                shown: 0,
            };
        }
        let total = lines.len();
        let range = window(total);
        let shown = lines
            .iter()
            .filter_map(|line| match line {
                ForestLine::Package { key, .. } => Some(*key),
                ForestLine::Message(_) => None,
            })
            .collect::<BTreeSet<_>>()
            .len();
        let visible = lines
            .iter()
            .enumerate()
            .skip(range.start)
            .take(range.len())
            .map(|(position, line)| (position, line.clone()))
            .map(|(position, line)| match line {
                ForestLine::Message(text) => DependencyLineView::Message(text),
                ForestLine::Package { key, row: tree, manifest } => {
                    let (Some(node), Some(facts)) = (data.nodes.get(key), data.facts.get(key))
                    else {
                        return DependencyLineView::Message(
                            copy::DEPENDENCY_TREE_INVALID.to_owned(),
                        );
                    };
                    let mut row = inventory_row_view(key, node, facts, &self.inventory);
                    row.selected = row.selected
                        && self.inventory.forest.cursor.as_ref().is_none_or(
                            |(selected_manifest, path)| {
                                *selected_manifest == manifest && *path == tree.path
                            },
                        );
                    DependencyLineView::Tree { position, row: Box::new(row), tree: Box::new(tree) }
                }
            })
            .collect();
        DependencyInventoryBody::Rows { lines: visible, total, first: range.start, shown }
    }

    pub fn toggle_inventory_tree(&mut self, position: usize) {
        let Some(data) = self.inventory.data() else { return };
        let lines = self.forest_lines(data, &self.shape(data));
        if let Some(ForestLine::Package { manifest, row, .. }) = lines.get(position) {
            if !row.expandable {
                return;
            }
            let filtered =
                !self.inventory.facets.is_empty() || !self.inventory.normalised_query().is_empty();
            let toggles = if filtered {
                &mut self.inventory.forest.collapsed
            } else {
                &mut self.inventory.forest.expanded
            };
            let expanded = toggles.entry(manifest.clone()).or_default();
            if !expanded.remove(&row.path) {
                expanded.insert(row.path.clone());
            }
            self.inventory.forest.invalidate();
        }
    }

    pub fn select_inventory_tree(&mut self, position: usize) -> Option<DependencySelection> {
        let data = self.inventory.data()?;
        let lines = self.forest_lines(data, &self.shape(data));
        let ForestLine::Package { key, manifest, row } = lines.get(position)? else { return None };
        self.inventory.forest.cursor = Some((manifest.clone(), row.path.clone()));
        self.select_package(*key)
    }

    pub(super) fn step_forest(
        &mut self,
        step: DependencyStep,
    ) -> Option<(usize, DependencySelection)> {
        let data = self.inventory.data()?;
        let lines = self.forest_lines(data, &self.shape(data));
        let positions: Vec<_> = lines
            .iter()
            .enumerate()
            .filter_map(|(index, line)| matches!(line, ForestLine::Package { .. }).then_some(index))
            .collect();
        let current = positions.iter().position(|&position| matches!(&lines[position], ForestLine::Package { manifest, row, .. } if self.inventory.forest.cursor.as_ref().is_some_and(|(selected, path)| selected == manifest && *path == row.path)));
        let next = stepped_index(current, step, positions.len());
        if current == Some(next) {
            return None;
        }
        let position = *positions.get(next)?;
        self.select_inventory_tree(position).map(|selection| (position, selection))
    }

    pub fn tree_horizontal(&mut self, expand: bool) -> Option<(usize, DependencySelection)> {
        if !self.tree_mode() {
            return None;
        }
        let cursor = self.inventory.forest.cursor.as_ref()?;
        let data = self.inventory.data()?;
        let lines = self.forest_lines(data, &self.shape(data));
        let position = lines.iter().position(|line| matches!(line, ForestLine::Package { manifest, row, .. } if *manifest == cursor.0 && row.path == cursor.1))?;
        let ForestLine::Package { row, manifest, .. } = lines.get(position)? else { return None };
        if row.expandable && row.expanded != expand {
            self.toggle_inventory_tree(position);
            return None;
        }
        let target = if expand && row.expanded {
            position + 1
        } else if !expand && row.depth > 0 {
            lines[..position].iter().rposition(|line| matches!(line, ForestLine::Package { row: parent, manifest: parent_manifest, .. } if parent_manifest == manifest && parent.path == row.path[..row.path.len() - 1]))?
        } else {
            return None;
        };
        self.select_inventory_tree(target).map(|selection| (target, selection))
    }
}

struct PreparedTree {
    tree: Arc<DependencyTreeView>,
    keys: Vec<usize>,
    resolved: Vec<(DependencyStatus, u32)>,
    matching: Option<Vec<usize>>,
    expanded: BTreeSet<Vec<usize>>,
    collapsed: BTreeSet<Vec<usize>>,
}

fn project_manifest(input: PreparedTree) -> Result<Vec<ForestLine>> {
    let invalid = || invalid(copy::DEPENDENCY_TREE_INVALID);
    let tree = &input.tree;
    let retained = if let Some(matching) = &input.matching {
        let mut parents = vec![Vec::new(); tree.nodes.len()];
        for (index, node) in tree.nodes.iter().enumerate() {
            for &child in &node.children {
                parents.get_mut(child as usize).ok_or_else(invalid)?.push(index);
            }
        }
        let mut pending = matching.clone();
        let mut retained = BTreeSet::new();
        while let Some(index) = pending.pop() {
            if retained.insert(index) {
                pending.extend(parents.get(index).ok_or_else(invalid)?.iter().copied());
            }
        }
        Some(retained)
    } else {
        None
    };
    let roots = tree
        .roots
        .iter()
        .map(|&root| usize::try_from(root).map_err(|_| invalid()))
        .collect::<Result<Vec<_>>>()?;
    let (rows, _) = tree_rows(
        tree,
        &roots,
        &input.expanded,
        &input.resolved,
        &mut BTreeMap::new(),
        retained.as_ref().map(|retained| TreeFilter { retained, collapsed: &input.collapsed }),
        usize::MAX,
    )
    .map_err(|TreeInvalid| invalid())?;
    let mut lines = rows
        .into_iter()
        .map(|row| {
            let index = *row.path.last().ok_or_else(invalid)?;
            Ok(ForestLine::Package {
                key: *input.keys.get(index).ok_or_else(invalid)?,
                manifest: tree.manifest.clone(),
                row,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    if tree.truncated {
        lines.push(ForestLine::Message(copy::DEPENDENCY_TREE_TRUNCATED.to_owned()));
    }
    Ok(lines)
}
