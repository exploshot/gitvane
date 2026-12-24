use std::collections::BTreeMap;

use shared_errors::{DependencyInsightsRejection, Error, Result};
use shared_types::dependency_actions::{
    DependencyPath, DependencyTreeNode, DependencyTreeView, MAX_PATHS_PER_PACKAGE, MAX_TREE_NODES,
    license_within_cap,
};
use shared_types::dependency_insights::{
    DependencyIdentity, DependencyInsightStatus, DependencyInventory, DependencyNode,
    DependencyRelation, PackageSource,
};

use crate::locate::lockfile_licenses;

pub type Documents = BTreeMap<String, Vec<u8>>;

type NodeKey<'a> = (&'a str, PackageSource, &'a str);

fn depth(node: &DependencyNode) -> u32 {
    match &node.relation {
        DependencyRelation::Direct => 0,
        DependencyRelation::Transitive { depth, .. } => *depth,
    }
}

fn node_key(node: &DependencyNode) -> NodeKey<'_> {
    (node.identity.name.as_str(), node.identity.source, node.resolved_version.as_str())
}

fn parent_key(parent: &DependencyIdentity) -> Option<NodeKey<'_>> {
    parent.version.as_deref().map(|version| (parent.name.as_str(), parent.source, version))
}

fn manifest_missing(manifest: &str) -> Error {
    Error::DependencyInsights {
        reason: DependencyInsightsRejection::ManifestNotInInventory {
            manifest: manifest.to_owned(),
        },
    }
}

fn invalid_licence(node: &DependencyNode) -> Error {
    Error::DependencyInsights {
        reason: DependencyInsightsRejection::LicenseExpressionInvalid {
            package: node.identity.name.clone(),
        },
    }
}

pub fn dependency_tree(
    inventory: &DependencyInventory,
    manifest: &str,
    lockfiles: &Documents,
) -> Result<DependencyTreeView> {
    let mut members: Vec<&DependencyNode> =
        inventory.nodes.iter().filter(|node| node.manifest == manifest).collect();
    if !members.iter().any(|node| depth(node) == 0) {
        return Err(manifest_missing(manifest));
    }
    members.sort_by(|left, right| {
        (depth(left), &left.identity.name, &left.resolved_version).cmp(&(
            depth(right),
            &right.identity.name,
            &right.resolved_version,
        ))
    });
    let truncated = inventory.truncated || members.len() > MAX_TREE_NODES;
    members.truncate(MAX_TREE_NODES);
    let mut index: BTreeMap<NodeKey<'_>, Vec<u32>> = BTreeMap::new();
    for (position, node) in members.iter().enumerate() {
        index
            .entry(node_key(node))
            .or_default()
            .push(u32::try_from(position).map_err(|_| manifest_missing(manifest))?);
    }
    let mut children: Vec<Vec<u32>> = vec![Vec::new(); members.len()];
    for (position, node) in members.iter().enumerate() {
        let DependencyRelation::Transitive { depth: child_depth, parents } = &node.relation else {
            continue;
        };
        let child = u32::try_from(position).map_err(|_| manifest_missing(manifest))?;
        for parent in parents.iter().filter_map(parent_key) {
            for slot in index.get(&parent).into_iter().flatten() {
                let parent_node = members[*slot as usize];
                let parent_slot = &mut children[*slot as usize];
                if depth(parent_node) < *child_depth && !parent_slot.contains(&child) {
                    parent_slot.push(child);
                }
            }
        }
    }
    let licences = lockfile_licenses(lockfiles)?;
    let mut nodes = Vec::with_capacity(members.len());
    for (node, children) in members.iter().zip(children) {
        let license = node.license.clone().or_else(|| {
            node.lockfile
                .as_deref()
                .and_then(|lockfile| {
                    licences.get(&(
                        lockfile.to_owned(),
                        node.identity.name.clone(),
                        node.resolved_version.clone(),
                    ))
                })
                .cloned()
        });
        if license.as_deref().is_some_and(|value| !license_within_cap(value)) {
            return Err(invalid_licence(node));
        }
        nodes.push(DependencyTreeNode {
            identity: node.identity.clone(),
            version: node.resolved_version.clone(),
            depth: depth(node),
            children,
            status: DependencyInsightStatus::Unknown,
            advisory_count: 0,
            license,
        });
    }
    let roots = nodes
        .iter()
        .enumerate()
        .filter(|(_, node)| node.depth == 0)
        .map(|(position, _)| u32::try_from(position).map_err(|_| manifest_missing(manifest)))
        .collect::<Result<Vec<_>>>()?;
    Ok(DependencyTreeView { manifest: manifest.to_owned(), nodes, roots, truncated })
}

pub fn dependency_paths(
    inventory: &DependencyInventory,
    identity: &DependencyIdentity,
) -> Result<Vec<DependencyPath>> {
    let version = identity.version.as_deref();
    let manifest = identity.manifest_path.as_str();
    let members: Vec<&DependencyNode> =
        inventory.nodes.iter().filter(|node| node.manifest == manifest).collect();
    if members.is_empty() {
        return Err(manifest_missing(manifest));
    }
    let parents_of: BTreeMap<NodeKey<'_>, &[DependencyIdentity]> = members
        .iter()
        .filter_map(|node| match &node.relation {
            DependencyRelation::Transitive { parents, .. } => {
                Some((node_key(node), parents.as_slice()))
            }
            DependencyRelation::Direct => None,
        })
        .collect();
    let target = members.iter().find(|node| {
        node.identity.name == identity.name
            && node.identity.source == identity.source
            && version.is_none_or(|wanted| node.resolved_version == wanted)
    });
    let Some(target) = target else { return Ok(Vec::new()) };
    let mut paths = Vec::new();
    let start = DependencyIdentity {
        version: Some(target.resolved_version.clone()),
        ..target.identity.clone()
    };
    let mut stack = vec![vec![start]];
    while let Some(trail) = stack.pop() {
        let Some(head) = trail.last() else { continue };
        let Some(key) = parent_key(head) else { continue };
        let Some(parents) = parents_of.get(&key) else {
            let mut hops = trail;
            hops.reverse();
            paths.push(DependencyPath { hops });
            if paths.len() >= MAX_PATHS_PER_PACKAGE {
                break;
            }
            continue;
        };
        for parent in *parents {
            let seen =
                trail.iter().any(|hop| hop.name == parent.name && hop.version == parent.version);
            if !seen {
                let mut next = trail.clone();
                next.push(parent.clone());
                stack.push(next);
            }
        }
    }
    Ok(paths)
}
