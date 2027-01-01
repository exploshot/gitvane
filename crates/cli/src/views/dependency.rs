use std::collections::BTreeMap;

use shared_errors::Error;
use shared_types::{
    DependencyComparison, DependencyDelta, DependencyIdentity, DependencyInsight,
    DependencyLocation, DependencyLocations, DependencyNode, DependencyNotice, DependencyPath,
    DependencyTreeView, DependencyUsageReport, Ecosystem, LicenseChange, LicenseConcern, UsageKind,
};

use super::{render_table, sanitize};
use crate::copy;

const MANIFEST: &str = "manifest";
const LOCKFILE: &str = "lockfile";
const ADDED: &str = "added";
const REMOVED: &str = "removed";
const INCOMPARABLE: &str = "incomparable";
const PATH_SEPARATOR: &str = " > ";
const TREE_INDENT: &str = "  ";
const UNKNOWN_TREE_NODE: &str = "dependency tree names a node it does not hold";

fn headers() -> [&'static str; 4] {
    [
        copy::COMMON_NAME_HEADER.as_str(),
        copy::DEPENDENCY_HEADER_VERSION.as_str(),
        copy::DEPENDENCY_HEADER_ECOSYSTEM.as_str(),
        copy::DEPENDENCY_HEADER_FILE.as_str(),
    ]
}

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
        format!("{}: {total}\n", copy::DEPENDENCY_TOTAL)
    } else {
        format!("{}: {total} ({})\n", copy::DEPENDENCY_TOTAL, parts.join(", "))
    }
}

fn named_line(label: &str, values: impl IntoIterator<Item = String>) -> String {
    let values: Vec<String> = values.into_iter().map(|value| sanitize(&value)).collect();
    if values.is_empty() { String::new() } else { format!("{label}: {}\n", values.join(", ")) }
}

fn skipped_line(notices: &[DependencyNotice]) -> String {
    named_line(
        &copy::DEPENDENCY_SKIPPED,
        notices.iter().filter_map(|it| it.skipped_file().map(str::to_owned)),
    )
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
    let mut text = render_table(&copy::COMMON_DEPENDENCIES, headers(), rows);
    text.push_str(&totals(shown.iter().map(|(identity, ..)| identity.ecosystem)));
    text.push_str(&skipped_line(skipped));
    if truncated {
        text.push_str(&format!("{}\n", copy::DEPENDENCY_LIST_CUT));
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
    let [name, version, ecosystem, file] = headers();
    let mut text = render_table(
        &copy::DEPENDENCY_COMPARED_TITLE,
        [copy::DEPENDENCY_HEADER_CHANGE.as_str(), name, version, ecosystem, file],
        rows,
    );
    for (label, advisories) in [
        (copy::COMMON_INTRODUCED_ADVISORIES, &comparison.introduced),
        (copy::COMMON_FIXED_ADVISORIES, &comparison.fixed),
        (copy::COMMON_UNCHANGED_ADVISORIES, &comparison.unchanged),
    ] {
        text.push_str(&named_line(&label, advisories.iter().map(|it| it.primary.clone())));
    }
    text.push_str(&totals(changes.iter().map(|(_, identity)| identity.ecosystem)));
    text.push_str(&skipped_line(skipped));
    if comparison.incomplete.is_some() {
        text.push_str(&format!("{}\n", copy::DEPENDENCY_COMPARED_CUT));
    }
    text
}

fn license_change(change: Option<LicenseChange>) -> &'static str {
    match change {
        None => copy::DEPENDENCY_LICENSE_NEW.as_str(),
        Some(LicenseChange::Unchanged) => copy::DEPENDENCY_LICENSE_UNCHANGED.as_str(),
        Some(LicenseChange::Changed) => copy::COMMON_CHANGED_2.as_str(),
        Some(LicenseChange::Stricter) => copy::DEPENDENCY_LICENSE_STRICTER.as_str(),
        Some(LicenseChange::UnknownSide) => copy::DEPENDENCY_LICENSE_UNKNOWN_SIDE.as_str(),
    }
}

fn license_reason(concern: &LicenseConcern, license: Option<&str>) -> String {
    match concern {
        LicenseConcern::RefusedByDenyToml => copy::DEPENDENCY_LICENSE_REFUSED.to_string(),
        LicenseConcern::NotOpenSource => copy::DEPENDENCY_LICENSE_NOT_OPEN.to_string(),
        LicenseConcern::StrongerThanRepository { repository } => {
            copy::dependency_license_stronger(sanitize(repository))
        }
        LicenseConcern::RepositoryUnknown => {
            copy::DEPENDENCY_LICENSE_REPOSITORY_UNKNOWN.to_string()
        }
        LicenseConcern::RulesUnread => copy::DEPENDENCY_LICENSE_RULES_UNREAD.to_string(),
        LicenseConcern::Unknown => license.map_or_else(
            || copy::DEPENDENCY_LICENSE_UNKNOWN.to_string(),
            |license| copy::dependency_license_unrecognised(sanitize(license)),
        ),
    }
}

fn license_name(license: Option<&str>) -> String {
    match license {
        Some(license) => sanitize(license),
        None => copy::DEPENDENCY_LICENSE_NOT_KNOWN.to_string(),
    }
}

pub fn license_notes(unread: Option<&str>, deny_toml_changed: bool) -> String {
    let mut text = String::new();
    if let Some(reason) = unread {
        text.push_str(&format!("{}\n", copy::dependency_license_unread(sanitize(reason))));
    }
    if deny_toml_changed {
        text.push_str(&format!("{}\n", copy::DEPENDENCY_LICENSE_RULE_CHANGED.as_str()));
    }
    text
}

pub fn licenses(
    changes: &[DependencyDelta],
    not_judged: &[DependencyIdentity],
    truncated: bool,
) -> String {
    let mut rows = Vec::new();
    let mut reasons = String::new();
    for delta in changes {
        let Some(license) = &delta.license else { continue };
        let name = sanitize(&delta.identity.name);
        let after = license_name(license.after.as_deref());
        let shown = match license.change {
            None => after,
            Some(_) => {
                format!("{} -> {after}", license_name(license.before.as_deref()))
            }
        };
        if let Some(concern) = &license.concern {
            reasons.push_str(&format!(
                "{name}: {}\n",
                license_reason(concern, license.after.as_deref())
            ));
        }
        if !license.through.is_empty() {
            let hops: Vec<String> = license.through.iter().map(|hop| sanitize(&hop.name)).collect();
            reasons.push_str(&format!(
                "{name}: {} {}\n",
                copy::DEPENDENCY_REQUIRED_THROUGH,
                hops.join(PATH_SEPARATOR)
            ));
        }
        rows.push([
            name,
            delta.to.as_deref().map(sanitize).into_iter().collect(),
            shown,
            license_change(license.change).to_owned(),
            sanitize(&delta.identity.manifest_path),
        ]);
    }
    let unjudged = named_line(
        &copy::DEPENDENCY_LICENSE_NOT_JUDGED,
        not_judged.iter().map(|identity| identity.name.clone()),
    );
    if rows.is_empty() {
        return unjudged;
    }
    let [name, version, _, file] = headers();
    let mut text = render_table(
        &copy::DEPENDENCY_LICENSE_TITLE,
        [
            name,
            version,
            copy::DEPENDENCY_HEADER_LICENSE.as_str(),
            copy::DEPENDENCY_HEADER_CHANGE.as_str(),
            file,
        ],
        rows,
    );
    text.push_str(&reasons);
    if truncated {
        text.push_str(&format!("{}\n", copy::DEPENDENCY_LIST_CUT));
    }
    text.push_str(&unjudged);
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
            let name = format!("{indent}{name} {}", copy::DEPENDENCY_SHOWN_ABOVE_LINE);
            rows.push([name, version, ecosystem, file]);
            continue;
        }
        rows.push([format!("{indent}{name}"), version, ecosystem, file]);
        ecosystems.push(node.identity.ecosystem);
        pending.extend(node.children.iter().rev().map(|&child| (child, depth + 1)));
    }
    let mut text = render_table(&copy::DEPENDENCY_TREE_TITLE, headers(), rows);
    text.push_str(&totals(ecosystems));
    if view.truncated {
        text.push_str(&format!("{}\n", copy::DEPENDENCY_LIST_CUT));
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
    let mut required = Vec::new();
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
            let manifest = path.hops.first().map(|hop| sanitize(&hop.manifest_path));
            let hops: Vec<String> = manifest
                .into_iter()
                .chain(path.hops.iter().map(|hop| match &hop.version {
                    Some(version) => sanitize(&format!("{} {version}", hop.name)),
                    None => sanitize(&hop.name),
                }))
                .collect();
            let line =
                format!("{} {}\n", copy::DEPENDENCY_REQUIRED_THROUGH, hops.join(PATH_SEPARATOR));
            if !required.contains(&line) {
                required.push(line);
            }
        }
    }
    let mut text = render_table(&copy::DEPENDENCY_WHY_TITLE_LINE, headers(), rows);
    text.extend(required);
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
    let [name, version, ecosystem, file] = headers();
    render_table(
        &copy::DEPENDENCY_LOCATE_TITLE,
        [copy::COMMON_SOURCE_HEADER.as_str(), name, version, ecosystem, file],
        rows,
    )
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
    let mut text = render_table(
        &copy::DEPENDENCY_USAGES_TITLE_LINE,
        [
            copy::DEPENDENCY_HEADER_LOCATION.as_str(),
            copy::COMMON_KIND_HEADER.as_str(),
            copy::COMMON_SOURCE_HEADER.as_str(),
        ],
        rows,
    );
    if report.version_unclear {
        text.push_str(&format!("{}\n", copy::COMMON_VERSION_NOT_CLEAR.as_str()));
    } else {
        text.push_str(&format!("{}: {}\n", copy::DEPENDENCY_TOTAL, report.usages.len()));
    }
    if report.not_declared {
        text.push_str(&format!("{}\n", copy::COMMON_YOUR_CODE_DOES_NOT_USE_THIS));
    }
    if report.skipped_files > 0 {
        text.push_str(&format!(
            "{}\n",
            copy::common_files_not_read_too_large_or(report.skipped_files)
        ));
    }
    if report.truncated {
        text.push_str(&format!("{}\n", copy::DEPENDENCY_LIST_CUT));
    }
    text
}
