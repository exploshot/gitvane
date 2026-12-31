use std::collections::BTreeMap;

use shared_errors::Error;
use shared_types::{
    DependencyComparison, DependencyIdentity, DependencyInsight, DependencyLocation,
    DependencyLocations, DependencyNode, DependencyNotice, DependencyPath, DependencyTreeView,
    DependencyUsageReport, Ecosystem, UsageKind,
};

use super::{render_table, sanitize};

const HEADERS: [&str; 4] = ["NAME", "VERSION", "ECOSYSTEM", "FILE"];
const COMPARED_HEADERS: [&str; 5] = ["CHANGE", "NAME", "VERSION", "ECOSYSTEM", "FILE"];
const USAGE_HEADERS: [&str; 3] = ["LOCATION", "KIND", "SOURCE"];
const LIST_TITLE: &str = "Dependencies";
const COMPARED_TITLE: &str = "Dependency changes";
const TREE_TITLE: &str = "Dependency tree";
const WHY_TITLE: &str = "Locked versions";
const LOCATE_TITLE: &str = "Dependency locations";
const USAGES_TITLE: &str = "Dependency usages";
const ADDED: &str = "added";
const REMOVED: &str = "removed";
const INCOMPARABLE: &str = "incomparable";
const INTRODUCED_ADVISORIES: &str = "Introduced advisories";
const FIXED_ADVISORIES: &str = "Fixed advisories";
const UNCHANGED_ADVISORIES: &str = "Unchanged advisories";
const MANIFEST: &str = "manifest";
const LOCKFILE: &str = "lockfile";
const SKIPPED: &str = "Skipped files";
const PATH_PREFIX: &str = "Required through: ";
const PATH_SEPARATOR: &str = " > ";
const TOTAL: &str = "Total";
const TREE_INDENT: &str = "  ";
const SHOWN_ABOVE: &str = " (shown above)";
const UNKNOWN_TREE_NODE: &str = "dependency tree names a node it does not hold";
const LIST_CUT: &str = "The list is cut: not every dependency is shown.\n";
const COMPARED_CUT: &str = "The comparison is cut: not every dependency was read.\n";

fn row(name: &str, version: Option<&str>, ecosystem: Ecosystem, file: &str) -> [String; 4] {
    [
        sanitize(name),
        version.map(sanitize).into_iter().collect(),
        ecosystem.name().to_owned(),
        sanitize(file),
    ]
}

fn totals(ecosystems: impl IntoIterator<Item = Ecosystem>) -> String {
    let mut counts = BTreeMap::new();
    let mut total = 0_usize;
    for ecosystem in ecosystems {
        total += 1;
        *counts.entry(ecosystem).or_insert(0_usize) += 1;
    }
    let parts: Vec<String> =
        counts.iter().map(|(ecosystem, count)| format!("{} {count}", ecosystem.name())).collect();
    if parts.is_empty() {
        format!("{TOTAL}: {total}\n")
    } else {
        format!("{TOTAL}: {total} ({})\n", parts.join(", "))
    }
}

fn named_line(label: &str, values: impl IntoIterator<Item = String>) -> String {
    let values: Vec<String> = values.into_iter().map(|value| sanitize(&value)).collect();
    if values.is_empty() { String::new() } else { format!("{label}: {}\n", values.join(", ")) }
}

fn skipped_line(notices: &[DependencyNotice]) -> String {
    named_line(SKIPPED, notices.iter().filter_map(|it| it.skipped_file().map(str::to_owned)))
}

fn location(location: &DependencyLocation) -> String {
    format!("{}:{}", location.path, location.line)
}

pub fn list(
    dependencies: &[DependencyInsight],
    transitive: &[DependencyNode],
    skipped: &[DependencyNotice],
    truncated: bool,
) -> String {
    let direct = dependencies.iter().map(|it| {
        let version = it
            .resolved
            .as_ref()
            .map_or(it.declared.raw.as_str(), |resolved| resolved.version.as_str());
        (&it.identity, version, it.identity.manifest_path.as_str())
    });
    let nested = transitive
        .iter()
        .map(|it| (&it.identity, it.resolved_version.as_str(), it.manifest.as_str()));
    let shown: Vec<_> = direct.chain(nested).collect();
    let rows = shown
        .iter()
        .map(|(identity, version, file)| {
            row(&identity.name, Some(version), identity.ecosystem, file)
        })
        .collect();
    let mut text = render_table(LIST_TITLE, HEADERS, rows);
    text.push_str(&totals(shown.iter().map(|(identity, ..)| identity.ecosystem)));
    text.push_str(&skipped_line(skipped));
    if truncated {
        text.push_str(LIST_CUT);
    }
    text
}

pub fn comparison(comparison: &DependencyComparison, skipped: &[DependencyNotice]) -> String {
    let changes: Vec<(&str, &DependencyIdentity)> = [
        (ADDED, &comparison.added),
        (REMOVED, &comparison.removed),
        (INCOMPARABLE, &comparison.incomparable),
    ]
    .into_iter()
    .flat_map(|(change, identities)| identities.iter().map(move |identity| (change, identity)))
    .collect();
    let rows = changes
        .iter()
        .map(|(change, identity)| {
            let [name, version, ecosystem, file] = row(
                &identity.name,
                identity.version.as_deref(),
                identity.ecosystem,
                &identity.manifest_path,
            );
            [(*change).to_owned(), name, version, ecosystem, file]
        })
        .collect();
    let mut text = render_table(COMPARED_TITLE, COMPARED_HEADERS, rows);
    for (label, advisories) in [
        (INTRODUCED_ADVISORIES, &comparison.introduced),
        (FIXED_ADVISORIES, &comparison.fixed),
        (UNCHANGED_ADVISORIES, &comparison.unchanged),
    ] {
        text.push_str(&named_line(label, advisories.iter().map(|it| it.primary.clone())));
    }
    text.push_str(&totals(changes.iter().map(|(_, identity)| identity.ecosystem)));
    text.push_str(&skipped_line(skipped));
    if comparison.incomplete.is_some() {
        text.push_str(COMPARED_CUT);
    }
    text
}

pub fn tree(view: &DependencyTreeView) -> Result<String, Error> {
    let mut seen = vec![false; view.nodes.len()];
    let mut pending: Vec<(u32, usize)> = view.roots.iter().rev().map(|&root| (root, 0)).collect();
    let mut rows = Vec::new();
    let mut ecosystems = Vec::new();
    while let Some((index, depth)) = pending.pop() {
        let position = index as usize;
        let (Some(node), Some(visited)) = (view.nodes.get(position), seen.get_mut(position)) else {
            return Err(Error::Validation { reason: UNKNOWN_TREE_NODE.to_owned() });
        };
        let [name, version, ecosystem, file] = row(
            &node.identity.name,
            Some(&node.version),
            node.identity.ecosystem,
            &node.identity.manifest_path,
        );
        let indent = TREE_INDENT.repeat(depth);
        if std::mem::replace(visited, true) {
            rows.push([format!("{indent}{name}{SHOWN_ABOVE}"), version, ecosystem, file]);
            continue;
        }
        rows.push([format!("{indent}{name}"), version, ecosystem, file]);
        ecosystems.push(node.identity.ecosystem);
        pending.extend(node.children.iter().rev().map(|&child| (child, depth + 1)));
    }
    let mut text = render_table(TREE_TITLE, HEADERS, rows);
    text.push_str(&totals(ecosystems));
    if view.truncated {
        text.push_str(LIST_CUT);
    }
    Ok(text)
}

pub fn why<'a>(
    versions: impl IntoIterator<
        Item = (&'a DependencyIdentity, &'a [DependencyPath], &'a DependencyLocations),
    >,
) -> String {
    let mut rows = Vec::new();
    let mut ecosystems = Vec::new();
    let mut required = String::new();
    for (identity, paths, locations) in versions {
        let file = locations.lockfile.as_ref().or(locations.manifest.as_ref()).map(location);
        rows.push(row(
            &identity.name,
            identity.version.as_deref(),
            identity.ecosystem,
            file.as_ref().map_or(identity.manifest_path.as_str(), String::as_str),
        ));
        ecosystems.push(identity.ecosystem);
        for path in paths {
            let hops: Vec<String> = path
                .hops
                .iter()
                .map(|hop| match &hop.version {
                    Some(version) => sanitize(&format!("{} {version}", hop.name)),
                    None => sanitize(&hop.name),
                })
                .collect();
            required.push_str(&format!("{PATH_PREFIX}{}\n", hops.join(PATH_SEPARATOR)));
        }
    }
    let mut text = render_table(WHY_TITLE, HEADERS, rows);
    text.push_str(&required);
    text.push_str(&totals(ecosystems));
    text
}

pub fn locations(identity: &DependencyIdentity, locations: &DependencyLocations) -> String {
    let rows = [(MANIFEST, &locations.manifest), (LOCKFILE, &locations.lockfile)]
        .into_iter()
        .filter_map(|(kind, found)| found.as_ref().map(|found| (kind, found)))
        .map(|(kind, found)| {
            let [name, version, ecosystem, file] = row(
                &identity.name,
                identity.version.as_deref(),
                identity.ecosystem,
                &location(found),
            );
            [kind.to_owned(), name, version, ecosystem, file]
        })
        .collect();
    let [name, version, ecosystem, file] = HEADERS;
    render_table(LOCATE_TITLE, ["SOURCE", name, version, ecosystem, file], rows)
}

fn usage_kind(kind: UsageKind) -> &'static str {
    match kind {
        UsageKind::Import => "import",
        UsageKind::Require => "require",
        UsageKind::Path => "path",
        UsageKind::Reexport => "reexport",
    }
}

pub fn usages(report: &DependencyUsageReport) -> String {
    let rows = report
        .usages
        .iter()
        .map(|it| {
            [
                sanitize(&format!("{}:{}", it.path, it.line)),
                usage_kind(it.kind).to_owned(),
                sanitize(it.text.trim()),
            ]
        })
        .collect();
    let mut text = render_table(USAGES_TITLE, USAGE_HEADERS, rows);
    text.push_str(&format!("{TOTAL}: {}\n", report.usages.len()));
    if report.truncated {
        text.push_str(LIST_CUT);
    }
    text
}
