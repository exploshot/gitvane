use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, VecDeque, btree_map::Entry};
use std::sync::Arc;

use shared_errors::Result;
use shared_types::dependency_insights::*;
use text_sources::copy;

use crate::cargo::StandardCargoDocumentParser;
use crate::compare::{IdentityKey, compare_dependencies_with, identity_key};
use crate::npm::NPM_MANIFEST_NAME;
use crate::npm::document::Document;
use crate::revision::{
    CARGO_MANIFEST, MAX_REVISION_BYTES, MAX_REVISION_DOCUMENTS, collect, invalid, invalid_at,
};
use crate::sbom::package_of;
use crate::tree::assign_users;

pub const MAX_WALK_DEPTH: u32 = 32;

pub(crate) struct LockNode {
    pub name: String,
    pub version: String,
    pub source: PackageSource,
    pub dependencies: Vec<Arc<str>>,
}

pub(crate) type LockGraph = BTreeMap<Arc<str>, LockNode>;

pub(crate) fn add_pinned(graph: &mut LockGraph, name: &str, version: &str, source: PackageSource) {
    let node = LockNode {
        name: name.to_owned(),
        version: version.to_owned(),
        source,
        dependencies: Vec::new(),
    };
    graph.insert(format!("{name}@{version}").into(), node);
}

#[derive(Default)]
pub(crate) struct LockGraphs {
    graphs: BTreeMap<String, LockGraph>,
    pub(crate) licenses: BTreeMap<crate::locate::LicenseKey, String>,
    truncated: bool,
}

impl LockGraphs {
    pub(crate) fn pin(&mut self, rows: &[DependencyInsight]) {
        for row in rows {
            if let Some(resolved) = &row.resolved {
                let graph = self.graphs.entry(resolved.lockfile_path.clone()).or_default();
                let identity = &row.identity;
                add_pinned(graph, &identity.name, &resolved.version, identity.source);
            }
        }
    }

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

    fn require(&self, nodes: &mut [DependencyNode]) -> Result<()> {
        let mut locked: BTreeMap<_, Vec<(&LockGraph, &LockNode)>> = BTreeMap::new();
        let mut users: BTreeMap<_, BTreeSet<(&str, &str)>> = BTreeMap::new();
        for (lockfile, graph) in &self.graphs {
            for node in graph.values() {
                let key =
                    (lockfile.as_str(), node.name.as_str(), node.source, node.version.as_str());
                locked.entry(key).or_default().push((graph, node));
                for used in node.dependencies.iter().filter_map(|id| graph.get(&**id)) {
                    let used = (lockfile.as_str(), used.name.as_str(), used.source, &*used.version);
                    if used != key {
                        users.entry(used).or_default().insert((&node.name, &node.version));
                    }
                }
            }
        }
        for node in nodes {
            let Some(lockfile) = node.lockfile.as_deref() else { continue };
            let key = (
                lockfile,
                node.identity.locked_name(),
                node.identity.source,
                &*node.resolved_version,
            );
            let requires: BTreeSet<DependencyRequirement> = locked
                .get(&key)
                .into_iter()
                .flatten()
                .flat_map(|(graph, found)| {
                    found.dependencies.iter().filter_map(|id| graph.get(&**id))
                })
                .map(|found| DependencyRequirement {
                    name: found.name.clone(),
                    source: found.source,
                    version: found.version.clone(),
                })
                .collect();
            let used_by = users.get(&key).map_or(0, BTreeSet::len);
            node.used_by =
                u32::try_from(used_by).map_err(|_| invalid(copy::INVALID_LOCKFILE_USERS))?;
            node.requires = requires.into_iter().collect();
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
}

type Pending<'g> = (&'g LockNode, DependencyIdentity, u32);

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
    let (mut rows, notices) =
        collect(&documents, ecosystems, &mut StandardCargoDocumentParser, Some(&mut graphs))?;
    truncated |= graphs.truncated;
    let mut nodes = Vec::new();
    let mut groups: BTreeMap<&str, Vec<&DependencyInsight>> = BTreeMap::new();
    let mut listed = BTreeSet::new();
    for row in rows.iter().filter(|row| !is_sbom_file(&row.identity.manifest_path)) {
        if let Some(node) = listed_node(row)
            && listed.insert((identity_key(&row.identity), node.resolved_version.clone()))
        {
            nodes.push(node);
        }
        if let Some(resolved) = &row.resolved {
            groups.entry(resolved.lockfile_path.as_str()).or_default().push(row);
        }
    }
    for (path, group) in groups {
        let graph = graphs.graphs.get(path).ok_or_else(|| invalid(copy::MISSING_LOCKFILE))?;
        let limit = MAX_DEPENDENCY_INSIGHTS.saturating_sub(nodes.len());
        nodes.extend(walk(graph, path, &group, limit, &mut truncated));
    }
    let mut known: BTreeSet<_> =
        nodes.iter().map(|node| package_of(&node.identity, &node.resolved_version)).collect();
    rows.retain(|row| {
        if !is_sbom_file(&row.identity.manifest_path) {
            return true;
        }
        let Some(node) = listed_node(row) else { return true };
        if !known.insert(package_of(&node.identity, &node.resolved_version)) {
            return false;
        }
        if nodes.len() < MAX_DEPENDENCY_INSIGHTS {
            nodes.push(node);
        } else {
            truncated = true;
        }
        true
    });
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
    graphs.require(&mut nodes)?;
    let manifests = assign_users(&mut nodes)?;
    let packages = package_names(&documents, &rows)?;
    let inventory = DependencyInventory {
        packages,
        revision_oid: revision_oid.to_owned(),
        ecosystems: ecosystems.to_vec(),
        manifests,
        nodes,
        truncated,
    };
    Ok(LockInventory { inventory, direct: rows, omitted: truncated, notices })
}

fn package_names(
    documents: &Documents,
    rows: &[DependencyInsight],
) -> Result<BTreeMap<String, String>> {
    let mut names = BTreeMap::new();
    let manifests: BTreeSet<&str> =
        rows.iter().map(|row| row.identity.manifest_path.as_str()).collect();
    for path in manifests {
        let Some(bytes) = documents.get(path) else { continue };
        let name = match file_name(path) {
            CARGO_MANIFEST => {
                let unreadable = || invalid_at(path, copy::INPUT_INVALID);
                let text = std::str::from_utf8(bytes).map_err(|_| unreadable())?;
                let manifest: toml::Table = toml::from_str(text).map_err(|_| unreadable())?;
                let package = manifest.get("package").and_then(|package| package.get("name"));
                package.and_then(toml::Value::as_str).map(str::to_owned)
            }
            NPM_MANIFEST_NAME => {
                let manifest = Document { path, lockfile: false }.json(bytes)?;
                manifest.get("name").and_then(serde_json::Value::as_str).map(str::to_owned)
            }
            _ => None,
        };
        names.extend(name.map(|name| (path.to_owned(), name)));
    }
    Ok(names)
}

fn file_name(path: &str) -> &str {
    path.rsplit_once('/').map_or(path, |(_, name)| name)
}

type Package<'a> = (&'a str, &'a str);

fn only_in<'a>(
    side: &'a DependencyInventory,
    other: &DependencyInventory,
) -> BTreeMap<Package<'a>, Vec<&'a str>> {
    let mut found: BTreeMap<Package, Vec<&str>> = BTreeMap::new();
    for (path, name) in &side.packages {
        if !other.packages.contains_key(path) {
            found.entry((file_name(path), name)).or_default().push(path);
        }
    }
    found
}

fn moved_manifests<'a>(
    base: &'a DependencyInventory,
    head: &'a DependencyInventory,
) -> BTreeMap<&'a str, &'a str> {
    let added = only_in(head, base);
    only_in(base, head)
        .into_iter()
        .filter_map(|(package, removed)| {
            match (removed.as_slice(), added.get(&package)?.as_slice()) {
                ([from], [to]) => Some((*from, *to)),
                _ => None,
            }
        })
        .collect()
}

fn follow_moves<'a>(
    identities: impl Iterator<Item = &'a mut DependencyIdentity>,
    moves: &BTreeMap<&str, &str>,
    head_rows: &[DependencyInsight],
) {
    let roots: BTreeMap<&str, &str> = head_rows
        .iter()
        .map(|row| (&*row.identity.manifest_path, &*row.identity.workspace_root))
        .collect();
    for identity in identities {
        let Some(to) = moves.get(identity.manifest_path.as_str()) else { continue };
        let Some(root) = roots.get(to) else { continue };
        identity.manifest_path = (*to).to_owned();
        identity.workspace_root = (*root).to_owned();
    }
}

fn listed_node(row: &DependencyInsight) -> Option<DependencyNode> {
    let identity = &row.identity;
    let unversioned_listed = !identity.ecosystem.has_public_data()
        || identity.ecosystem == Ecosystem::Maven
        || is_sbom_file(&identity.manifest_path);
    let (version, lockfile) = match &row.resolved {
        Some(resolved) => (resolved.version.as_str(), Some(resolved.lockfile_path.clone())),
        None if unversioned_listed => (UNKNOWN_DEPENDENCY_VERSION, None),
        None => return None,
    };
    Some(DependencyNode {
        identity: identity.clone(),
        resolved_version: version.to_owned(),
        relation: DependencyRelation::Direct,
        requires: Vec::new(),
        used_by: 0,
        used_in: Vec::new(),
        manifest: identity.manifest_path.clone(),
        lockfile,
        span: None,
        license: row.releases.license.clone(),
    })
}

type Versioned<'a> = (&'a DependencyIdentity, &'a str);
type Slot<'a> = (IdentityKey, Option<&'a str>);

const WORKSPACE_DEPENDENCIES: &str = "workspace.dependencies";

pub fn diff_inventories(
    (base, base_rows): (&DependencyInventory, &[DependencyInsight]),
    (head, head_rows): (&DependencyInventory, &[DependencyInsight]),
    incomplete: Option<DependencyReadLimit>,
) -> Result<DependencyInventoryDiff> {
    let moves = moved_manifests(base, head);
    let (mut base, mut base_rows) = (Cow::Borrowed(base), Cow::Borrowed(base_rows));
    if !moves.is_empty() {
        let nodes = base.to_mut().nodes.iter_mut().map(|node| &mut node.identity);
        follow_moves(nodes, &moves, head_rows);
        let rows = base_rows.to_mut().iter_mut().map(|row| &mut row.identity);
        follow_moves(rows, &moves, head_rows);
    }
    let comparison = compare_dependencies_with(&base_rows, head_rows, incomplete)?;
    let unlocked: BTreeSet<IdentityKey> = base_rows
        .iter()
        .chain(head_rows)
        .filter(|row| row.resolution_state == ResolutionState::LockfileMissing)
        .map(|row| identity_key(&row.identity))
        .collect();
    let repeated: BTreeSet<Slot> =
        inherited(&base_rows).intersection(&inherited(head_rows)).cloned().collect();
    let base_versions = versions(&base, &base_rows, &unlocked, &repeated);
    let head_versions = versions(head, head_rows, &unlocked, &repeated);
    let (base_advisories, head_advisories) = (advisories(&base_rows), advisories(head_rows));
    let keys: BTreeSet<_> = base_versions.keys().chain(head_versions.keys()).collect();
    let ambiguous: BTreeSet<&IdentityKey> = keys
        .iter()
        .zip(keys.iter().skip(1))
        .filter(|(slot, next)| slot.0 == next.0)
        .map(|(slot, _)| &slot.0)
        .collect();
    let mut changed = Vec::new();
    for &key in &keys {
        let bases: Vec<Versioned> = base_versions.get(key).into_iter().flatten().copied().collect();
        let heads: Vec<Versioned> = head_versions.get(key).into_iter().flatten().copied().collect();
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
        let introduced = affecting(&comparison.introduced, head_advisories.get(&key.0));
        let fixed = affecting(&comparison.fixed, base_advisories.get(&key.0));
        let section = key.1.filter(|_| ambiguous.contains(&key.0)).map(str::to_owned);
        changed.extend(pairs.into_iter().filter_map(|(before, after)| {
            let version = |side: Option<Versioned>| side.map(|(_, version)| version.to_owned());
            after.or(before).map(|(identity, _)| DependencyDelta {
                identity: identity.clone(),
                section: section.clone(),
                from: version(before),
                to: version(after),
                introduced: introduced.clone(),
                fixed: fixed.clone(),
                license: None,
            })
        }));
    }
    Ok(DependencyInventoryDiff {
        comparison,
        changed,
        licenses_not_judged: Vec::new(),
        licenses_unread: None,
        deny_toml_changed: false,
    })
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

fn slot(row: &DependencyInsight) -> Slot<'_> {
    (identity_key(&row.identity), row.declared.section.as_deref())
}

fn inherited(rows: &[DependencyInsight]) -> BTreeSet<Slot<'_>> {
    let written: BTreeSet<IdentityKey> = rows
        .iter()
        .filter(|row| row.declared.section.as_deref() == Some(WORKSPACE_DEPENDENCIES))
        .map(|row| identity_key(&row.identity))
        .collect();
    rows.iter()
        .filter(|row| row.declared.kind == ConstraintKind::Inherited)
        .filter(|row| written.contains(&identity_key(&row.identity)))
        .map(slot)
        .collect()
}

fn versions<'a>(
    inventory: &'a DependencyInventory,
    rows: &'a [DependencyInsight],
    unlocked: &BTreeSet<IdentityKey>,
    repeated: &BTreeSet<Slot>,
) -> BTreeMap<Slot<'a>, Vec<Versioned<'a>>> {
    let locked = inventory
        .nodes
        .iter()
        .map(|node| (&node.identity, None, node.resolved_version.as_str()))
        .filter(|(identity, ..)| !unlocked.contains(&identity_key(identity)));
    let declared = rows
        .iter()
        .filter(|row| unlocked.contains(&identity_key(&row.identity)))
        .filter(|row| !repeated.contains(&slot(row)))
        .map(|row| (&row.identity, row.declared.section.as_deref(), row.declared.raw.as_str()));
    let mut grouped: BTreeMap<_, Vec<Versioned>> = BTreeMap::new();
    for (identity, section, version) in locked.chain(declared) {
        grouped.entry((identity_key(identity), section)).or_default().push((identity, version));
    }
    grouped
}

fn truncate(documents: &mut Documents) -> bool {
    let mut total = 0usize;
    let fitting = documents
        .iter()
        .take(MAX_REVISION_DOCUMENTS)
        .take_while(|(path, content)| {
            if !is_sbom_file(path) {
                total = total.saturating_add(content.len());
            }
            total <= MAX_REVISION_BYTES
        })
        .count();
    let Some(cut) = documents.keys().nth(fitting).cloned() else { return false };
    documents.split_off(&cut);
    true
}

fn pairable(removed: &[Versioned], added: &[Versioned]) -> bool {
    let semver = |sides: &[Versioned]| {
        sides
            .iter()
            .filter(|(identity, version)| identity.ecosystem.version(version).is_some())
            .count()
    };
    let uniform = |count: usize, sides: &[Versioned]| count == 0 || count == sides.len();
    let (before, after) = (semver(removed), semver(added));
    removed.len() == added.len()
        && (before == after || (uniform(before, removed) && uniform(after, added)))
}

fn unmatched<'a>(side: &[Versioned<'a>], other: &[Versioned<'a>]) -> Vec<Versioned<'a>> {
    let known: BTreeSet<&str> = other.iter().map(|(_, version)| *version).collect();
    let mut unmatched: Vec<_> =
        side.iter().copied().filter(|(_, version)| !known.contains(version)).collect();
    unmatched
        .sort_by_cached_key(|(identity, version)| (identity.ecosystem.version(version), *version));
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
        let name = row.identity.locked_name();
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
                slot.insert(Reached { node, identity: root.clone(), depth: 0 });
                queue.push_back((*node, root, 0));
            }
        }
    }
    let roots = reached.len();
    while let Some((node, identity, depth)) = queue.pop_front() {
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
                Entry::Occupied(_) => {}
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
                    queue.push_back((target, child.clone(), depth + 1));
                    slot.insert(Reached { node: target, identity: child, depth: depth + 1 });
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
            relation: DependencyRelation::Transitive { depth: found.depth },
            requires: Vec::new(),
            used_by: 0,
            used_in: Vec::new(),
            identity: found.identity,
        })
        .collect()
}
