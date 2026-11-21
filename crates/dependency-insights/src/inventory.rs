use std::borrow::Cow;
use std::collections::{BTreeMap, VecDeque, btree_map::Entry};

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
const MISSING_LOCK_PATH: &str = "inventory node lacks a lockfile";

pub(crate) struct LockNode {
    pub name: String,
    pub version: String,
    pub source: PackageSource,
    pub dependencies: Vec<String>,
}

pub(crate) type LockGraph = BTreeMap<String, LockNode>;

struct Reached<'g> {
    node: &'g LockNode,
    identity: DependencyIdentity,
    depth: u32,
    parents: Vec<DependencyIdentity>,
}

type Documents = BTreeMap<String, Vec<u8>>;

pub fn inventory(
    documents: &Documents,
    ecosystems: &[Ecosystem],
    revision_oid: &str,
) -> Result<DependencyInventory> {
    let (documents, mut truncated) = bounded(documents);
    let rows = analyze(&documents, ecosystems)?;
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
        });
        groups.entry(resolved.lockfile_path.as_str()).or_default().push(row);
    }
    for (path, group) in groups {
        let graph = lock_graph(&documents, path, group.as_slice())?;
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
        if let (Some([before]), [after]) =
            (base_nodes.get(key).map(Vec::as_slice), heads.as_slice())
            && before.resolved_version != after.resolved_version
        {
            changed.push(DependencyVersionChange {
                identity: after.identity.clone(),
                from: before.resolved_version.clone(),
                to: after.resolved_version.clone(),
            });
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

fn bounded(documents: &Documents) -> (Cow<'_, Documents>, bool) {
    let mut total = 0usize;
    let fitting = documents
        .values()
        .take(MAX_REVISION_DOCUMENTS)
        .take_while(|content| {
            total = total.saturating_add(content.len());
            total <= MAX_REVISION_BYTES
        })
        .count();
    if fitting == documents.len() {
        return (Cow::Borrowed(documents), false);
    }
    let kept = documents.iter().take(fitting).map(|(k, v)| (k.clone(), v.clone())).collect();
    (Cow::Owned(kept), true)
}

fn lock_graph(
    documents: &Documents,
    path: &str,
    group: &[&DependencyInsight],
) -> Result<LockGraph> {
    let bytes = documents.get(path).ok_or_else(|| invalid(MISSING_LOCKFILE))?;
    let Some(first) = group.first() else { return Ok(LockGraph::new()) };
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
        packages.entry((node.name.as_str(), node.version.as_str())).or_default().push((id, node));
    }
    let mut reached: BTreeMap<&str, Reached<'g>> = BTreeMap::new();
    let mut queue: VecDeque<&str> = VecDeque::new();
    for row in group {
        let Some(resolved) = &row.resolved else { continue };
        let name = match &row.identity.alias_of {
            Some(target) => target.as_str(),
            None => row.identity.name.as_str(),
        };
        for (id, node) in packages.get(&(name, resolved.version.as_str())).into_iter().flatten() {
            if let Entry::Vacant(slot) = reached.entry(*id) {
                slot.insert(Reached {
                    node: *node,
                    identity: row.identity.clone(),
                    depth: 0,
                    parents: Vec::new(),
                });
                queue.push_back(*id);
            }
        }
    }
    let roots = reached.len();
    while let Some(id) = queue.pop_front() {
        let Some(current) = reached.get(id) else { continue };
        let (node, identity, depth) = (current.node, current.identity.clone(), current.depth);
        if depth >= MAX_WALK_DEPTH {
            *truncated |= !node.dependencies.is_empty();
            continue;
        }
        for dependency in &node.dependencies {
            let Some((key, target)) = graph.get_key_value(dependency.as_str()) else { continue };
            let full = reached.len() - roots >= limit;
            match reached.entry(key.as_str()) {
                Entry::Occupied(entry) => {
                    let known = entry.into_mut();
                    if known.depth == 0 || known.parents.contains(&identity) {
                        continue;
                    }
                    if known.parents.len() >= MAX_NODE_PARENTS {
                        *truncated = true;
                    } else {
                        known.parents.push(identity.clone());
                    }
                }
                Entry::Vacant(_) if full => *truncated = true,
                Entry::Vacant(slot) => {
                    slot.insert(Reached {
                        node: target,
                        identity: DependencyIdentity {
                            ecosystem: identity.ecosystem,
                            name: target.name.clone(),
                            alias_of: None,
                            source: target.source,
                            manifest_path: identity.manifest_path.clone(),
                            workspace_root: identity.workspace_root.clone(),
                        },
                        depth: depth + 1,
                        parents: vec![identity.clone()],
                    });
                    queue.push_back(key.as_str());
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
            relation: DependencyRelation::Transitive { depth: found.depth, parents: found.parents },
            identity: found.identity,
        })
        .collect()
}
