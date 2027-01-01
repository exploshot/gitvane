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

type LockKey<'a> = (Option<&'a str>, &'a str, PackageSource, &'a str);

struct Member<'a> {
    node: &'a DependencyNode,
    depth: u32,
    children: Vec<usize>,
}

fn lock_key(node: &DependencyNode) -> LockKey<'_> {
    (
        node.lockfile.as_deref(),
        node.identity.locked_name(),
        node.identity.source,
        node.resolved_version.as_str(),
    )
}

fn reach<'a>(
    inventory: &'a DependencyInventory,
    manifest: &str,
) -> Result<(Vec<Member<'a>>, bool)> {
    let own = |node: &&DependencyNode| node.manifest == manifest;
    let mut roots: Vec<&DependencyNode> = inventory
        .nodes
        .iter()
        .filter(own)
        .filter(|node| node.relation == DependencyRelation::Direct)
        .collect();
    if roots.is_empty() {
        return Err(manifest_missing(manifest));
    }
    roots.sort_by_key(|node| (&node.identity.name, &node.resolved_version));
    let mut locked: BTreeMap<LockKey<'a>, &'a DependencyNode> = BTreeMap::new();
    let others = inventory.nodes.iter().filter(|node| !own(node));
    for node in inventory.nodes.iter().filter(own).chain(others) {
        locked.entry(lock_key(node)).or_insert(node);
    }
    let mut truncated = inventory.truncated || roots.len() > MAX_TREE_NODES;
    roots.truncate(MAX_TREE_NODES);
    let mut slots: BTreeMap<LockKey<'a>, usize> = BTreeMap::new();
    for (position, node) in roots.iter().enumerate() {
        slots.entry(lock_key(node)).or_insert(position);
    }
    let mut members: Vec<Member<'a>> =
        roots.into_iter().map(|node| Member { node, depth: 0, children: Vec::new() }).collect();
    let mut next = 0;
    while let Some(&Member { node, depth, .. }) = members.get(next) {
        let mut children = Vec::with_capacity(node.requires.len());
        for required in &node.requires {
            let key = (
                node.lockfile.as_deref(),
                required.name.as_str(),
                required.source,
                required.version.as_str(),
            );
            let position = match (slots.get(&key), locked.get(&key)) {
                (Some(&position), _) => position,
                (None, Some(_)) if members.len() >= MAX_TREE_NODES => {
                    truncated = true;
                    continue;
                }
                (None, Some(&found)) => {
                    slots.insert(key, members.len());
                    members.push(Member { node: found, depth: depth + 1, children: Vec::new() });
                    members.len() - 1
                }
                (None, None) => continue,
            };
            if position != next {
                children.push(position);
            }
        }
        members[next].children = children;
        next += 1;
    }
    Ok((members, truncated))
}

pub fn dependency_tree(
    inventory: &DependencyInventory,
    manifest: &str,
    lockfiles: &Documents,
) -> Result<DependencyTreeView> {
    let (members, truncated) = reach(inventory, manifest)?;
    let mut order: Vec<usize> = (0..members.len()).collect();
    order.sort_by_key(|&position| {
        let member = &members[position];
        (member.depth, &member.node.identity.name, &member.node.resolved_version)
    });
    let mut ranks = vec![0; members.len()];
    for (rank, &position) in order.iter().enumerate() {
        ranks[position] = u32::try_from(rank).map_err(|_| manifest_missing(manifest))?;
    }
    let licences = lockfile_licenses(lockfiles)?;
    let mut nodes = Vec::with_capacity(members.len());
    for &position in &order {
        let Member { node, depth, children } = &members[position];
        let mut children: Vec<u32> = children.iter().map(|&child| ranks[child]).collect();
        children.sort_unstable();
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
            depth: *depth,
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
