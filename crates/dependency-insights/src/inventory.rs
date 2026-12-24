use std::collections::{BTreeMap, BTreeSet, VecDeque, btree_map::Entry};
use std::sync::Arc;

use shared_errors::Result;
use shared_types::dependency_insights::*;

use crate::cargo::StandardCargoDocumentParser;
use crate::compare::{IdentityKey, compare_dependencies_with, identity_key};
use crate::revision::{MAX_REVISION_BYTES, MAX_REVISION_DOCUMENTS, collect, invalid};

pub const MAX_WALK_DEPTH: u32 = 32;
pub const MAX_NODE_PARENTS: usize = 16;
const MISSING_LOCKFILE: &str = "lockfile graph is absent from the revision documents";

pub(crate) struct LockNode {
    pub name: String,
    pub version: String,
    pub source: PackageSource,
    pub dependencies: Vec<Arc<str>>,
}

pub(crate) type LockGraph = BTreeMap<Arc<str>, LockNode>;

#[derive(Default)]
pub(crate) struct LockGraphs {
    graphs: BTreeMap<String, LockGraph>,
    pub(crate) licenses: BTreeMap<crate::locate::LicenseKey, String>,
    truncated: bool,
}

impl LockGraphs {
    pub(crate) fn record(
        &mut self,
        rows: &[DependencyInsight],
        build: impl FnOnce(&mut bool) -> Result<LockGraph>,
    ) -> Result<()> {
        if let Some(resolved) = rows.iter().find_map(|row| row.resolved.as_ref())
            && let Entry::Vacant(slot) = self.graphs.entry(resolved.lockfile_path.clone())
        {
            slot.insert(build(&mut self.truncated)?);
        }
        Ok(())
    }

    pub(crate) fn mark_private(
        &mut self,
        rows: &[DependencyInsight],
        private: impl Fn(&str) -> bool,
    ) {
        let lockfile = rows.iter().find_map(|row| row.resolved.as_ref());
        let graph = lockfile.and_then(|lockfile| self.graphs.get_mut(&lockfile.lockfile_path));
        for node in graph.into_iter().flat_map(|graph| graph.values_mut()) {
            if matches!(node.source, PackageSource::Registry | PackageSource::Unsupported)
                && private(&node.name)
            {
                node.source = PackageSource::PrivateRegistry;
            }
        }
    }
}

struct Reached<'g> {
    node: &'g LockNode,
    identity: DependencyIdentity,
    depth: u32,
    parents: Vec<(&'g str, DependencyIdentity)>,
}

type Pending<'g> = (&'g str, &'g LockNode, DependencyIdentity, u32);

type Documents = BTreeMap<String, Vec<u8>>;

pub struct LockInventory {
    pub inventory: DependencyInventory,
    pub direct: Vec<DependencyInsight>,
    pub omitted: bool,
    pub notices: Vec<DependencyNotice>,
}

pub fn inventory_with_direct(
    mut documents: Documents,
    ecosystems: &[Ecosystem],
    revision_oid: &str,
) -> Result<LockInventory> {
    let mut truncated = truncate(&mut documents);
    let mut graphs = LockGraphs::default();
    let (rows, notices) =
        collect(&documents, ecosystems, &mut StandardCargoDocumentParser, Some(&mut graphs))?;
    truncated |= graphs.truncated;
    let mut nodes = Vec::new();
    let mut groups: BTreeMap<&str, Vec<&DependencyInsight>> = BTreeMap::new();
    for row in &rows {
        let Some(resolved) = &row.resolved else { continue };
        nodes.push(DependencyNode {
            identity: row.identity.clone(),
            resolved_version: resolved.version.clone(),
            relation: DependencyRelation::Direct,
            manifest: row.identity.manifest_path.clone(),
            lockfile: Some(resolved.lockfile_path.clone()),
            span: None,
            license: None,
        });
        groups.entry(resolved.lockfile_path.as_str()).or_default().push(row);
    }
    for (path, group) in groups {
        let graph = graphs.graphs.get(path).ok_or_else(|| invalid(MISSING_LOCKFILE))?;
        let limit = MAX_DEPENDENCY_INSIGHTS.saturating_sub(nodes.len());
        nodes.extend(walk(graph, path, &group, limit, &mut truncated));
    }
    for node in &mut nodes {
        if node.identity.ecosystem == Ecosystem::CratesIo
            && node.identity.source == PackageSource::Path
        {
            node.license = node
                .lockfile
                .as_ref()
                .and_then(|lockfile| {
                    graphs.licenses.get(&(
                        lockfile.clone(),
                        node.identity.name.clone(),
                        node.resolved_version.clone(),
                    ))
                })
                .cloned();
        }
    }
    let inventory = DependencyInventory {
        revision_oid: revision_oid.to_owned(),
        ecosystems: ecosystems.to_vec(),
        nodes,
        truncated,
    };
    Ok(LockInventory { inventory, direct: rows, omitted: truncated, notices })
}

pub fn diff_inventories(
    (base, base_rows): (&DependencyInventory, &[DependencyInsight]),
    (head, head_rows): (&DependencyInventory, &[DependencyInsight]),
    incomplete: Option<DependencyReadLimit>,
) -> Result<DependencyInventoryDiff> {
    let comparison = compare_dependencies_with(base_rows, head_rows, incomplete)?;
    let base_nodes = by_identity(base);
    let head_nodes = by_identity(head);
    let (base_advisories, head_advisories) = (advisories(base_rows), advisories(head_rows));
    let keys: BTreeSet<_> = base_nodes.keys().chain(head_nodes.keys()).collect();
    let mut changed = Vec::new();
    for key in keys {
        let bases: Vec<&DependencyNode> =
            base_nodes.get(key).into_iter().flatten().copied().collect();
        let heads: Vec<&DependencyNode> =
            head_nodes.get(key).into_iter().flatten().copied().collect();
        let (removed, added) = (unmatched(&bases, &heads), unmatched(&heads, &bases));
        let pairs: Vec<_> = if bases.is_empty() || heads.is_empty() {
            if incomplete.is_some() {
                continue;
            }
            removed
                .into_iter()
                .map(|node| (Some(node), None))
                .chain(added.into_iter().map(|node| (None, Some(node))))
                .collect()
        } else if pairable(&removed, &added) {
            removed
                .into_iter()
                .zip(added)
                .map(|(before, after)| (Some(before), Some(after)))
                .collect()
        } else {
            continue;
        };
        if pairs.is_empty() {
            continue;
        }
        let introduced = affecting(&comparison.introduced, head_advisories.get(key));
        let fixed = affecting(&comparison.fixed, base_advisories.get(key));
        changed.extend(pairs.into_iter().filter_map(|(before, after)| {
            let version = |node: Option<&DependencyNode>| node.map(|n| n.resolved_version.clone());
            after.or(before).map(|node| DependencyDelta {
                identity: node.identity.clone(),
                from: version(before),
                to: version(after),
                introduced: introduced.clone(),
                fixed: fixed.clone(),
            })
        }));
    }
    Ok(DependencyInventoryDiff { comparison, changed })
}

fn advisories(rows: &[DependencyInsight]) -> BTreeMap<IdentityKey, Vec<&str>> {
    let mut grouped: BTreeMap<IdentityKey, Vec<&str>> = BTreeMap::new();
    for row in rows {
        grouped.entry(identity_key(&row.identity)).or_default().extend(
            row.findings
                .iter()
                .filter(|finding| !finding.withdrawn)
                .map(|finding| finding.identifier.primary.as_str()),
        );
    }
    grouped
}

fn affecting(
    identifiers: &[AdvisoryIdentifier],
    present: Option<&Vec<&str>>,
) -> Vec<AdvisoryIdentifier> {
    identifiers
        .iter()
        .filter(|identifier| {
            present.into_iter().flatten().any(|primary| identifier.matches(primary))
        })
        .cloned()
        .collect()
}

fn by_identity(inventory: &DependencyInventory) -> BTreeMap<IdentityKey, Vec<&DependencyNode>> {
    let mut nodes: BTreeMap<_, Vec<&DependencyNode>> = BTreeMap::new();
    for node in &inventory.nodes {
        nodes.entry(identity_key(&node.identity)).or_default().push(node);
    }
    nodes
}

fn truncate(documents: &mut Documents) -> bool {
    let mut total = 0usize;
    let fitting = documents
        .values()
        .take(MAX_REVISION_DOCUMENTS)
        .take_while(|content| {
            total = total.saturating_add(content.len());
            total <= MAX_REVISION_BYTES
        })
        .count();
    let Some(cut) = documents.keys().nth(fitting).cloned() else { return false };
    documents.split_off(&cut);
    true
}

fn pairable(removed: &[&DependencyNode], added: &[&DependencyNode]) -> bool {
    let semver = |nodes: &[&DependencyNode]| {
        nodes.iter().filter(|node| semver::Version::parse(&node.resolved_version).is_ok()).count()
    };
    let uniform = |count: usize, nodes: &[&DependencyNode]| count == 0 || count == nodes.len();
    let (before, after) = (semver(removed), semver(added));
    removed.len() == added.len()
        && (before == after || (uniform(before, removed) && uniform(after, added)))
}

fn unmatched<'a>(
    nodes: &[&'a DependencyNode],
    other: &[&DependencyNode],
) -> Vec<&'a DependencyNode> {
    let known: BTreeSet<&str> = other.iter().map(|node| node.resolved_version.as_str()).collect();
    let mut unmatched: Vec<_> = nodes
        .iter()
        .copied()
        .filter(|node| !known.contains(node.resolved_version.as_str()))
        .collect();
    unmatched.sort_by_cached_key(|node| {
        (semver::Version::parse(&node.resolved_version).ok(), node.resolved_version.clone())
    });
    unmatched
}

fn walk<'g>(
    graph: &'g LockGraph,
    lockfile: &str,
    group: &[&DependencyInsight],
    limit: usize,
    truncated: &mut bool,
) -> Vec<DependencyNode> {
    let mut packages: BTreeMap<(&str, &str), Vec<(&str, &'g LockNode)>> = BTreeMap::new();
    for (id, node) in graph {
        packages
            .entry((node.name.as_str(), node.version.as_str()))
            .or_default()
            .push((id.as_ref(), node));
    }
    let mut reached: BTreeMap<&str, Reached<'g>> = BTreeMap::new();
    let mut queue: VecDeque<Pending<'g>> = VecDeque::new();
    for row in group {
        let Some(resolved) = &row.resolved else { continue };
        let name = match &row.identity.alias_of {
            Some(target) => target.as_str(),
            None => row.identity.name.as_str(),
        };
        let candidates = packages.get(&(name, resolved.version.as_str())).into_iter().flatten();
        let mut sourced =
            candidates.filter(|(_, node)| node.source == row.identity.source).peekable();
        *truncated |= sourced.peek().is_none();
        for (id, node) in sourced {
            if let Entry::Vacant(slot) = reached.entry(*id) {
                let root = DependencyIdentity {
                    version: Some(resolved.version.clone()),
                    ..row.identity.clone()
                };
                slot.insert(Reached {
                    node,
                    identity: root.clone(),
                    depth: 0,
                    parents: Vec::new(),
                });
                queue.push_back((*id, *node, root, 0));
            }
        }
    }
    let roots = reached.len();
    while let Some((id, node, identity, depth)) = queue.pop_front() {
        if depth >= MAX_WALK_DEPTH {
            *truncated |= node.dependencies.iter().any(|dependency| {
                graph.contains_key(&**dependency) && !reached.contains_key(&**dependency)
            });
            continue;
        }
        for dependency in &node.dependencies {
            let Some((key, target)) = graph.get_key_value(&**dependency) else { continue };
            let full = reached.len() - roots >= limit;
            match reached.entry(key.as_ref()) {
                Entry::Occupied(entry) => {
                    let known = entry.into_mut();
                    if known.depth == 0 || known.parents.iter().any(|(parent, _)| *parent == id) {
                        continue;
                    }
                    if known.parents.len() < MAX_NODE_PARENTS {
                        known.parents.push((id, identity.clone()));
                    }
                }
                Entry::Vacant(_) if full => *truncated = true,
                Entry::Vacant(slot) => {
                    let child = DependencyIdentity {
                        ecosystem: identity.ecosystem,
                        name: target.name.clone(),
                        alias_of: None,
                        source: target.source,
                        version: Some(target.version.clone()),
                        manifest_path: identity.manifest_path.clone(),
                        workspace_root: identity.workspace_root.clone(),
                    };
                    queue.push_back((key.as_ref(), target, child.clone(), depth + 1));
                    slot.insert(Reached {
                        node: target,
                        identity: child,
                        depth: depth + 1,
                        parents: vec![(id, identity.clone())],
                    });
                }
            }
        }
    }
    reached
        .into_values()
        .filter(|found| found.depth > 0)
        .map(|found| DependencyNode {
            resolved_version: found.node.version.clone(),
            manifest: found.identity.manifest_path.clone(),
            lockfile: Some(lockfile.to_owned()),
            span: None,
            license: None,
            relation: DependencyRelation::Transitive {
                depth: found.depth,
                parents: found.parents.into_iter().map(|(_, parent)| parent).collect(),
            },
            identity: found.identity,
        })
        .collect()
}
