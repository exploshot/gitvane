use std::collections::{BTreeMap, BTreeSet};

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

fn reach<'a>(nodes: &'a [DependencyNode], manifest: &str) -> (Vec<Member<'a>>, bool) {
    let own = |node: &&DependencyNode| node.manifest == manifest;
    let mut roots: Vec<&DependencyNode> = nodes
        .iter()
        .filter(own)
        .filter(|node| node.relation == DependencyRelation::Direct)
        .collect();
    roots.sort_by_key(|node| (&node.identity.name, &node.resolved_version));
    let mut locked: BTreeMap<LockKey<'a>, &'a DependencyNode> = BTreeMap::new();
    let others = nodes.iter().filter(|node| !own(node));
    for node in nodes.iter().filter(own).chain(others) {
        locked.entry(lock_key(node)).or_insert(node);
    }
    let mut truncated = roots.len() > MAX_TREE_NODES;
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
    (members, truncated)
}

pub(crate) fn assign_users(nodes: &mut [DependencyNode]) -> Result<Vec<String>> {
    let manifests: BTreeSet<String> = nodes.iter().map(|node| node.manifest.clone()).collect();
    let mut users = vec![Vec::new(); nodes.len()];
    for (index, manifest) in manifests.iter().enumerate() {
        let index = u32::try_from(index).map_err(|_| manifest_missing(manifest))?;
        let reached: BTreeSet<LockKey<'_>> =
            reach(nodes, manifest).0.iter().map(|member| lock_key(member.node)).collect();
        for (node, users) in nodes.iter().zip(&mut users) {
            if node.manifest == *manifest || reached.contains(&lock_key(node)) {
                users.push(index);
            }
        }
    }
    for (node, users) in nodes.iter_mut().zip(users) {
        node.used_in = users;
    }
    Ok(manifests.into_iter().collect())
}

pub fn dependency_tree(
    inventory: &DependencyInventory,
    manifest: &str,
    lockfiles: &Documents,
) -> Result<DependencyTreeView> {
    let (members, capped) = reach(&inventory.nodes, manifest);
    if members.is_empty() {
        return Err(manifest_missing(manifest));
    }
    let truncated = inventory.truncated || capped;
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
    if !inventory.manifests.contains(&identity.manifest_path) {
        return Err(manifest_missing(&identity.manifest_path));
    }
    let version = identity.version.as_deref();
    let wanted = |node: &DependencyNode| {
        node.identity.name == identity.name
            && node.identity.source == identity.source
            && version.is_none_or(|wanted| node.resolved_version == wanted)
    };
    let using: BTreeSet<u32> = inventory
        .nodes
        .iter()
        .filter(|node| wanted(node))
        .flat_map(|node| node.used_in.iter().copied())
        .collect();
    let mut ways = Vec::new();
    for manifest in using.iter().filter_map(|&index| inventory.manifests.get(index as usize)) {
        let (members, _) = reach(&inventory.nodes, manifest);
        if let Some(target) = members.iter().position(|member| wanted(member.node)) {
            let own = ways_to(&members, target, manifest);
            let elsewhere = *manifest != identity.manifest_path;
            let ranked = own.into_iter().enumerate();
            ways.extend(ranked.map(|(rank, way)| ((rank > 0, elsewhere), way)));
        }
    }
    ways.sort_by_key(|(priority, way)| (*priority, way.hops.len()));
    ways.truncate(MAX_PATHS_PER_PACKAGE);
    ways.sort_by_key(|(_, way)| way.hops.len());
    Ok(ways.into_iter().map(|(_, way)| way).collect())
}

fn ways_to(members: &[Member<'_>], target: usize, manifest: &str) -> Vec<DependencyPath> {
    let mut before: Vec<Option<usize>> = vec![None; members.len()];
    for (position, member) in members.iter().enumerate() {
        for &child in &member.children {
            if members[child].depth > 0 {
                before[child].get_or_insert(position);
            }
        }
    }
    let hop = |position: usize| {
        let node = members[position].node;
        DependencyIdentity {
            version: Some(node.resolved_version.clone()),
            manifest_path: manifest.to_owned(),
            ..node.identity.clone()
        }
    };
    let way = |end: usize| {
        let mut way: Vec<usize> =
            std::iter::successors(Some(end), |&position| before[position]).collect();
        way.reverse();
        way
    };
    let direct = (members[target].depth == 0).then(|| vec![target]);
    let through = members
        .iter()
        .enumerate()
        .filter(|(_, member)| member.children.contains(&target))
        .map(|(position, _)| way(position))
        .filter(|way| !way.contains(&target))
        .map(|mut way| {
            way.push(target);
            way
        });
    let mut ways: Vec<Vec<usize>> = direct.into_iter().chain(through).collect();
    ways.sort_by_key(Vec::len);
    ways.into_iter()
        .map(|way| DependencyPath { hops: way.into_iter().map(hop).collect() })
        .collect()
}
