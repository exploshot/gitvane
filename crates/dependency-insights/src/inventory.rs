use std::collections::{BTreeMap, BTreeSet, VecDeque, btree_map::Entry};
use std::sync::Arc;

use shared_errors::Result;
use shared_types::dependency_insights::*;

use crate::compare::{compare_dependencies, identity_key};
use crate::revision::{
    MAX_REVISION_BYTES, MAX_REVISION_DOCUMENTS, analyze, invalid, npm_registry_context, text,
};
use crate::{cargo, npm};

pub const MAX_WALK_DEPTH: u32 = 32;
pub const MAX_NODE_PARENTS: usize = 16;
const MISSING_LOCKFILE: &str = "lockfile is absent from the revision documents";
const NON_SEMVER_VERSION: &str = "inventory node version is not semver";
const MISSING_LOCK_PATH: &str = "inventory node lacks a lockfile";

pub(crate) struct LockNode {
    pub name: String,
    pub version: String,
    pub source: PackageSource,
    pub dependencies: Vec<Arc<str>>,
}

pub(crate) type LockGraph = BTreeMap<Arc<str>, LockNode>;

struct Reached<'g> {
    node: &'g LockNode,
    identity: DependencyIdentity,
    depth: u32,
    parents: Vec<(&'g str, DependencyIdentity)>,
}

type Pending<'g> = (&'g str, &'g LockNode, DependencyIdentity, u32);

type Documents = BTreeMap<String, Vec<u8>>;

pub fn inventory(
    mut documents: Documents,
    ecosystems: &[Ecosystem],
    revision_oid: &str,
) -> Result<DependencyInventory> {
    let mut truncated = truncate(&mut documents);
    let rows = analyze(&documents, ecosystems)?;
    let mut nodes = Vec::new();
    let mut groups: BTreeMap<&str, (&DependencyInsight, Vec<&DependencyInsight>)> = BTreeMap::new();
    for row in &rows {
        let Some(resolved) = &row.resolved else { continue };
        nodes.push(DependencyNode {
            identity: row.identity.clone(),
            resolved_version: resolved.version.clone(),
            relation: DependencyRelation::Direct,
            manifest: row.identity.manifest_path.clone(),
            lockfile: Some(resolved.lockfile_path.clone()),
        });
        groups
            .entry(resolved.lockfile_path.as_str())
            .or_insert_with(|| (row, Vec::new()))
            .1
            .push(row);
    }
    for (path, (first, group)) in groups {
        let graph = lock_graph(&documents, path, first)?;
        let limit = MAX_DEPENDENCY_INSIGHTS.saturating_sub(nodes.len());
        nodes.extend(walk(&graph, path, &group, limit, &mut truncated));
    }
    Ok(DependencyInventory {
        revision_oid: revision_oid.to_owned(),
        ecosystems: ecosystems.to_vec(),
        nodes,
        truncated,
    })
}

pub fn insights(inventory: &DependencyInventory) -> Result<Vec<DependencyInsight>> {
    inventory
        .nodes
        .iter()
        .map(|node| {
            let lockfile_path = node.lockfile.clone().ok_or_else(|| invalid(MISSING_LOCK_PATH))?;
            let registry = node.identity.source == PackageSource::Registry;
            Ok(DependencyInsight {
                identity: node.identity.clone(),
                declared: DeclaredConstraint {
                    raw: node.resolved_version.clone(),
                    span: None,
                    kind: ConstraintKind::Exact,
                },
                resolved: Some(ResolvedVersion {
                    version: node.resolved_version.clone(),
                    span: None,
                    lockfile_path,
                }),
                resolution_state: if registry {
                    ResolutionState::Resolved
                } else {
                    ResolutionState::UnsupportedSource
                },
                unsupported_reason: None,
                failure_reason: None,
                findings: Vec::new(),
                releases: ReleaseAvailability::default(),
                provenance: AdvisoryProvenance::default(),
                status: if registry {
                    DependencyInsightStatus::Unknown
                } else {
                    DependencyInsightStatus::Unsupported
                },
            })
        })
        .collect()
}

pub fn diff_inventories(
    base: &DependencyInventory,
    head: &DependencyInventory,
    base_rows: &[DependencyInsight],
    head_rows: &[DependencyInsight],
) -> Result<DependencyInventoryDiff> {
    let comparison = compare_dependencies(base_rows, head_rows)?;
    let base_nodes = by_identity(base);
    let head_nodes = by_identity(head);
    let mut changed = Vec::new();
    for (key, heads) in &head_nodes {
        let Some(bases) = base_nodes.get(key) else { continue };
        let removed = unmatched(bases, heads)?;
        let added = unmatched(heads, bases)?;
        if removed.len() == added.len() {
            changed.extend(removed.into_iter().zip(added).map(|((_, before), (_, after))| {
                DependencyVersionChange {
                    identity: after.identity.clone(),
                    from: before.resolved_version.clone(),
                    to: after.resolved_version.clone(),
                }
            }));
        }
    }
    Ok(DependencyInventoryDiff { comparison, changed })
}

fn by_identity(
    inventory: &DependencyInventory,
) -> BTreeMap<crate::compare::IdentityKey, Vec<&DependencyNode>> {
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

fn unmatched<'a>(
    nodes: &[&'a DependencyNode],
    other: &[&DependencyNode],
) -> Result<Vec<(semver::Version, &'a DependencyNode)>> {
    let known: BTreeSet<&str> = other.iter().map(|node| node.resolved_version.as_str()).collect();
    let mut unmatched = Vec::new();
    for node in nodes.iter().copied().filter(|node| !known.contains(node.resolved_version.as_str()))
    {
        let version = semver::Version::parse(&node.resolved_version)
            .map_err(|_| invalid(NON_SEMVER_VERSION))?;
        unmatched.push((version, node));
    }
    unmatched.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(unmatched)
}

fn lock_graph(documents: &Documents, path: &str, first: &DependencyInsight) -> Result<LockGraph> {
    let bytes = documents.get(path).ok_or_else(|| invalid(MISSING_LOCKFILE))?;
    match first.identity.ecosystem {
        Ecosystem::CratesIo => cargo::lock_graph(cargo::CargoLockfile { path, text: text(bytes)? }),
        Ecosystem::Npm => {
            let context = npm_registry_context(documents, &first.identity.manifest_path);
            npm::lock_graph(npm::NpmLockfile { path, bytes }, &context)
        }
    }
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
        for (id, node) in candidates.filter(|(_, node)| node.source == row.identity.source) {
            if let Entry::Vacant(slot) = reached.entry(*id) {
                slot.insert(Reached {
                    node,
                    identity: row.identity.clone(),
                    depth: 0,
                    parents: Vec::new(),
                });
                queue.push_back((*id, *node, row.identity.clone(), 0));
            }
        }
    }
    let roots = reached.len();
    while let Some((id, node, identity, depth)) = queue.pop_front() {
        if depth >= MAX_WALK_DEPTH {
            *truncated |= !node.dependencies.is_empty();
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
                    if known.parents.len() >= MAX_NODE_PARENTS {
                        *truncated = true;
                    } else {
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
            relation: DependencyRelation::Transitive {
                depth: found.depth,
                parents: found.parents.into_iter().map(|(_, parent)| parent).collect(),
            },
            identity: found.identity,
        })
        .collect()
}
