use std::collections::BTreeMap;

use serde::de::{DeserializeOwned, MapAccess, Visitor};
use serde::{Deserialize, Deserializer};
use shared_errors::{DependencyInsightsRejection, Error, Result};
use shared_types::dependency_insights::{
    Ecosystem, MAX_DEPENDENCY_VERSION_BYTES, ReleaseAvailability, ReleaseState,
};
use shared_types::license_within_cap;
use shared_types::package_versions::{PackageVersion, maven_coordinates};

use super::{ReleaseRequest, rejected};
use crate::json_bounds::{Budgets, Violation, check_depth, check_value};

pub const MAX_RELEASE_JSON_DEPTH: usize = 32;
pub const MAX_RELEASE_JSON_NODES: usize = 500_000;
const FUTURE_RELEASE_TOLERANCE_SECONDS: i64 = 3_600;
const MAX_RELEASE_RECORDS: usize = 20_000;
const MAX_POM_BYTES: usize = 1024 * 1024;
const MAX_POM_NODES: u32 = 100_000;
const INVALID_NUGET_METADATA: &str = "invalid NuGet metadata";
const INVALID_PYPI_METADATA: &str = "invalid PyPI metadata";
const PYPI_NO_LICENSE: &str = "UNKNOWN";
const PYPI_LICENSE_CLASSIFIER: &str = "License :: ";
const PYPI_OSI_PARENT_CLASSIFIER: &str = "License :: OSI Approved";
const PYPI_CLASSIFIER_LICENSES: [(&str, &str); 22] = [
    ("OSI Approved :: MIT License", "MIT"),
    ("OSI Approved :: MIT No Attribution License (MIT-0)", "MIT-0"),
    ("OSI Approved :: ISC License (ISCL)", "ISC"),
    ("OSI Approved :: Boost Software License 1.0 (BSL-1.0)", "BSL-1.0"),
    ("OSI Approved :: Python Software Foundation License", "PSF-2.0"),
    ("OSI Approved :: zlib/libpng License", "Zlib"),
    ("OSI Approved :: The Unlicense (Unlicense)", "Unlicense"),
    ("OSI Approved :: Universal Permissive License (UPL)", "UPL-1.0"),
    ("OSI Approved :: PostgreSQL License", "PostgreSQL"),
    ("OSI Approved :: Historical Permission Notice and Disclaimer (HPND)", "HPND"),
    ("CC0 1.0 Universal (CC0 1.0) Public Domain Dedication", "CC0-1.0"),
    ("OSI Approved :: Mozilla Public License 1.0 (MPL)", "MPL-1.0"),
    ("OSI Approved :: Mozilla Public License 1.1 (MPL 1.1)", "MPL-1.1"),
    ("OSI Approved :: Mozilla Public License 2.0 (MPL 2.0)", "MPL-2.0"),
    ("OSI Approved :: Eclipse Public License 1.0 (EPL-1.0)", "EPL-1.0"),
    ("OSI Approved :: Eclipse Public License 2.0 (EPL-2.0)", "EPL-2.0"),
    ("OSI Approved :: European Union Public Licence 1.1 (EUPL 1.1)", "EUPL-1.1"),
    ("OSI Approved :: European Union Public Licence 1.2 (EUPL 1.2)", "EUPL-1.2"),
    ("OSI Approved :: GNU General Public License v2 or later (GPLv2+)", "GPL-2.0-or-later"),
    ("OSI Approved :: GNU General Public License v3 or later (GPLv3+)", "GPL-3.0-or-later"),
    (
        "OSI Approved :: GNU Lesser General Public License v3 or later (LGPLv3+)",
        "LGPL-3.0-or-later",
    ),
    (
        "OSI Approved :: GNU Affero General Public License v3 or later (AGPLv3+)",
        "AGPL-3.0-or-later",
    ),
];
const INVALID_MAVEN_METADATA: &str = "invalid Maven metadata";
const DATE_VERSION_FLOOR: u64 = 19_000_000;
const INVALID_GO_METADATA: &str = "invalid Go proxy metadata";
const POPULATION_MISMATCH: &str = "package identity or release population mismatch";
const INITIAL_SEMVER_COMPONENT: u64 = 0;
const SECONDS_PER_DAY: i64 = 86_400;
const MAX_RELEASE_STRING_BYTES: usize = 1024 * 1024;
const RELEASE_JSON_BUDGETS: Budgets = Budgets {
    depth: MAX_RELEASE_JSON_DEPTH,
    nodes: MAX_RELEASE_JSON_NODES,
    collection: MAX_RELEASE_RECORDS,
    string: MAX_RELEASE_STRING_BYTES,
};

#[derive(Deserialize)]
struct CrateIndexRecord {
    name: String,
    vers: String,
    yanked: bool,
    pubtime: Option<String>,
}

#[derive(Deserialize)]
struct NpmPayload {
    name: String,
    versions: UniqueVersions,
    #[serde(default)]
    time: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct NpmVersion {
    version: String,
    name: String,
    #[serde(default)]
    license: Option<serde_json::Value>,
}

struct UniqueVersions(BTreeMap<String, NpmVersion>);

#[derive(Deserialize)]
struct Registration {
    items: Vec<RegistrationPage>,
}

#[derive(Deserialize)]
struct RegistrationPage {
    #[serde(rename = "@id")]
    id: String,
    items: Option<Vec<RegistrationLeaf>>,
}

#[derive(Deserialize)]
struct RegistrationLeaf {
    #[serde(rename = "catalogEntry")]
    entry: CatalogEntry,
}

#[derive(Deserialize)]
struct CatalogEntry {
    id: String,
    version: String,
    listed: Option<bool>,
    published: Option<String>,
    #[serde(rename = "licenseExpression")]
    license: Option<String>,
}

#[derive(Deserialize)]
struct PythonProject {
    info: PythonInfo,
    releases: BTreeMap<String, Vec<PythonFile>>,
}

#[derive(Deserialize)]
struct PythonRelease {
    info: PythonInfo,
}

#[derive(Deserialize)]
struct PythonInfo {
    name: String,
    version: String,
    license_expression: Option<String>,
    #[serde(default)]
    license: Option<serde_json::Value>,
    #[serde(default)]
    classifiers: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct PythonFile {
    yanked: bool,
    upload_time_iso_8601: Option<String>,
}

#[derive(Deserialize)]
struct GoInfo {
    #[serde(rename = "Version")]
    version: String,
    #[serde(rename = "Time")]
    time: Option<String>,
}

struct Published {
    version: PackageVersion,
    label: String,
    stamp: Option<String>,
}

fn go_listed(request: &ReleaseRequest, list: &[u8]) -> Result<Vec<Published>> {
    let ecosystem = Ecosystem::Go;
    let text = std::str::from_utf8(list).map_err(|_| invalid(ecosystem, INVALID_GO_METADATA))?;
    let incompatible =
        request.installed.as_ref().is_some_and(|installed| !installed.build.is_empty());
    let mut versions = Vec::new();
    for (index, label) in text.lines().filter(|line| !line.is_empty()).enumerate() {
        if index >= MAX_RELEASE_RECORDS {
            return Err(invalid(ecosystem, POPULATION_MISMATCH));
        }
        let version = parse_version(ecosystem, label)?;
        if version.pre.is_empty() && (incompatible || version.build.is_empty()) {
            versions.push(Published { version, label: label.to_owned(), stamp: None });
        }
    }
    Ok(versions)
}

fn newest_within<'a>(
    request: &ReleaseRequest,
    versions: &'a [Published],
) -> Result<Option<&'a Published>> {
    let mut within = None;
    for release in versions {
        if request.constraint.matches(&release.version)?
            && within.is_none_or(|current: &Published| release.version > current.version)
        {
            within = Some(release);
        }
    }
    Ok(within)
}

fn newest(versions: &[Published]) -> Option<&Published> {
    versions.iter().max_by(|left, right| left.version.cmp(&right.version))
}

fn element<'a>(text: &'a str, tag: &str) -> Option<&'a str> {
    let (_, rest) = text.split_once(&format!("<{tag}>"))?;
    rest.split_once(&format!("</{tag}>")).map(|(inner, _)| inner.trim())
}

fn maven_listed(request: &ReleaseRequest, bytes: &[u8]) -> Result<Vec<Published>> {
    let ecosystem = Ecosystem::Maven;
    let mismatch = || invalid(ecosystem, INVALID_MAVEN_METADATA);
    let text = std::str::from_utf8(bytes).map_err(|_| mismatch())?;
    let named = element(text, "groupId").zip(element(text, "artifactId"));
    if named.is_none() || named != maven_coordinates(request.package().as_str()) {
        return Err(mismatch());
    }
    let dated = |version: &PackageVersion| version.major >= DATE_VERSION_FLOOR;
    let installed_dated = request.installed.as_ref().is_some_and(dated);
    let listed = element(text, "versions").ok_or_else(mismatch)?;
    let mut versions = Vec::new();
    for (index, rest) in listed.split("<version>").skip(1).enumerate() {
        if index >= MAX_RELEASE_RECORDS {
            return Err(invalid(ecosystem, POPULATION_MISMATCH));
        }
        let (label, _) = rest.split_once("</version>").ok_or_else(mismatch)?;
        let Some(version) = ecosystem.version(label) else { continue };
        if version.pre.is_empty() && (installed_dated || !dated(&version)) {
            versions.push(Published { version, label: label.to_owned(), stamp: None });
        }
    }
    Ok(versions)
}

pub(super) fn selected_go_versions(request: &ReleaseRequest, list: &[u8]) -> Result<Vec<String>> {
    let versions = go_listed(request, list)?;
    let selected = [newest(&versions), newest_within(request, &versions)?];
    let mut labels: Vec<String> =
        selected.into_iter().flatten().map(|release| release.label.clone()).collect();
    labels.dedup();
    Ok(labels)
}

pub(super) fn missing_pages(index: &[u8]) -> Result<Vec<String>> {
    let registration: Registration = bounded(Ecosystem::NuGet, index, INVALID_NUGET_METADATA)?;
    Ok(registration
        .items
        .into_iter()
        .filter(|page| page.items.is_none())
        .map(|page| page.id)
        .collect())
}

fn registration_leaves(index: &[u8], pages: &[Vec<u8>]) -> Result<Vec<CatalogEntry>> {
    let ecosystem = Ecosystem::NuGet;
    let registration: Registration = bounded(ecosystem, index, INVALID_NUGET_METADATA)?;
    let mut leaves: Vec<RegistrationLeaf> =
        registration.items.into_iter().filter_map(|page| page.items).flatten().collect();
    for bytes in pages {
        let page: RegistrationPage = bounded(ecosystem, bytes, INVALID_NUGET_METADATA)?;
        leaves.extend(page.items.ok_or_else(|| invalid(ecosystem, POPULATION_MISMATCH))?);
    }
    if leaves.is_empty() || leaves.len() > MAX_RELEASE_RECORDS {
        return Err(invalid(ecosystem, POPULATION_MISMATCH));
    }
    Ok(leaves.into_iter().map(|leaf| leaf.entry).collect())
}

impl<'de> Deserialize<'de> for UniqueVersions {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> std::result::Result<Self, D::Error> {
        struct VersionsVisitor;
        impl<'de> Visitor<'de> for VersionsVisitor {
            type Value = UniqueVersions;
            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a bounded map of unique release versions")
            }
            fn visit_map<A: MapAccess<'de>>(
                self,
                mut map: A,
            ) -> std::result::Result<Self::Value, A::Error> {
                let mut versions = BTreeMap::new();
                while let Some((key, value)) = map.next_entry::<String, NpmVersion>()? {
                    if versions.len() >= MAX_RELEASE_RECORDS
                        || versions.insert(key, value).is_some()
                    {
                        return Err(serde::de::Error::custom(
                            "duplicate or excessive release versions",
                        ));
                    }
                }
                Ok(UniqueVersions(versions))
            }
        }
        deserializer.deserialize_map(VersionsVisitor)
    }
}

fn bounded<T: DeserializeOwned>(
    ecosystem: Ecosystem,
    bytes: &[u8],
    mismatch: &'static str,
) -> Result<T> {
    check_depth(bytes, RELEASE_JSON_BUDGETS.depth)
        .map_err(|violation| bounds_error(ecosystem, violation))?;
    let value: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|_| invalid(ecosystem, "invalid JSON"))?;
    check_value(&value, RELEASE_JSON_BUDGETS)
        .map_err(|violation| bounds_error(ecosystem, violation))?;
    serde_json::from_slice(bytes).map_err(|_| invalid(ecosystem, mismatch))
}

pub(super) fn parse(
    request: &ReleaseRequest,
    bytes: &[u8],
    pages: &[Vec<u8>],
) -> Result<ReleaseAvailability> {
    let ecosystem = request.ecosystem();
    let mut versions = Vec::new();
    let mut licenses = BTreeMap::new();
    match ecosystem {
        Ecosystem::CratesIo => {
            let mut seen = std::collections::BTreeSet::new();
            for line in bytes.split(|byte| *byte == b'\n').filter(|line| !line.is_empty()) {
                let record: CrateIndexRecord =
                    bounded(ecosystem, line, "invalid crates.io metadata")?;
                if record.name != request.package().as_str() || seen.len() >= MAX_RELEASE_RECORDS {
                    return Err(invalid(ecosystem, POPULATION_MISMATCH));
                }
                let version = parse_version(ecosystem, &record.vers)?;
                if !seen.insert(record.vers) {
                    return Err(invalid(ecosystem, "duplicate release"));
                }
                if !record.yanked && version.pre.is_empty() {
                    let label = version.to_string();
                    versions.push(Published { version, label, stamp: record.pubtime });
                }
            }
            if seen.is_empty() {
                return Err(invalid(ecosystem, POPULATION_MISMATCH));
            }
        }
        Ecosystem::Npm => {
            let mut payload: NpmPayload = bounded(ecosystem, bytes, "invalid npm metadata")?;
            if payload.name != request.package().as_str() || payload.versions.0.is_empty() {
                return Err(invalid(ecosystem, POPULATION_MISMATCH));
            }
            for (key, record) in payload.versions.0 {
                if key != record.version || record.name != payload.name {
                    return Err(invalid(ecosystem, "release identity mismatch"));
                }
                let version = parse_version(ecosystem, &record.version)?;
                if let Some(serde_json::Value::String(license)) = record.license {
                    licenses.insert(version.clone(), license);
                }
                if version.pre.is_empty() {
                    let label = version.to_string();
                    let stamp = payload.time.remove(&key);
                    versions.push(Published { version, label, stamp });
                }
            }
        }
        Ecosystem::NuGet => {
            let mut seen = std::collections::BTreeSet::new();
            for entry in registration_leaves(bytes, pages)? {
                if !entry.id.eq_ignore_ascii_case(request.package().as_str()) {
                    return Err(invalid(ecosystem, "release identity mismatch"));
                }
                let label =
                    entry.version.split_once('+').map_or(entry.version.as_str(), |(core, _)| core);
                let version = parse_version(ecosystem, label)?;
                if !seen.insert(version.clone()) {
                    return Err(invalid(ecosystem, "duplicate release"));
                }
                if let Some(license) = entry.license.filter(|license| !license.is_empty()) {
                    licenses.insert(version.clone(), license);
                }
                if entry.listed != Some(false) && version.pre.is_empty() {
                    versions.push(Published {
                        label: label.to_owned(),
                        version,
                        stamp: entry.published,
                    });
                }
            }
        }
        Ecosystem::PyPi => {
            let project: PythonProject = bounded(ecosystem, bytes, INVALID_PYPI_METADATA)?;
            let package = request.package().as_str();
            if ecosystem.package_key(&project.info.name) != ecosystem.package_key(package)
                || project.releases.is_empty()
            {
                return Err(invalid(ecosystem, POPULATION_MISMATCH));
            }
            let version = ecosystem.version(&project.info.version);
            if let Some(license) = python_license(project.info)
                && let Some(version) = version
            {
                licenses.insert(version, license);
            }
            for (label, files) in project.releases {
                let Some(version) = ecosystem.version(&label) else { continue };
                let available: Vec<PythonFile> =
                    files.into_iter().filter(|file| !file.yanked).collect();
                if !available.is_empty() && version.pre.is_empty() {
                    let stamp =
                        available.into_iter().filter_map(|file| file.upload_time_iso_8601).min();
                    versions.push(Published { version, label, stamp });
                }
            }
        }
        Ecosystem::Maven => versions = maven_listed(request, bytes)?,
        Ecosystem::Go => {
            versions = go_listed(request, bytes)?;
            for page in pages {
                let info: GoInfo = bounded(ecosystem, page, INVALID_GO_METADATA)?;
                let release = versions
                    .iter_mut()
                    .find(|release| release.label == info.version)
                    .ok_or_else(|| invalid(ecosystem, "release identity mismatch"))?;
                release.stamp = info.time;
            }
        }
        Ecosystem::Conan | Ecosystem::Vcpkg | Ecosystem::Other => {
            return Err(invalid(ecosystem, "no public release source"));
        }
    }
    let Some(installed) = &request.installed else {
        return Ok(ReleaseAvailability::default());
    };
    let license = licenses
        .get(installed)
        .map(|license| {
            if license_within_cap(license) {
                Ok(license.clone())
            } else {
                Err(rejected(DependencyInsightsRejection::LicenseExpressionInvalid {
                    package: request.package().as_str().to_owned(),
                }))
            }
        })
        .transpose()?;
    let within = newest_within(request, &versions)?;
    let latest = newest(&versions);
    let mut release_days = BTreeMap::new();
    for release in &versions {
        if let Some(stamp) = &release.stamp {
            release_days.insert(release.label.clone(), release_day(ecosystem, stamp)?);
        }
    }
    match latest {
        Some(Published { version, label, stamp }) => {
            let latest_release_day =
                stamp.as_deref().map(|stamp| release_day(ecosystem, stamp)).transpose()?;
            Ok(ReleaseAvailability {
                latest_stable_overall: Some(label.clone()),
                latest_within_constraint: within.map(|release| release.label.clone()),
                major_upgrade: version.major > installed.major
                    || (installed.major == INITIAL_SEMVER_COMPONENT
                        && version.major == installed.major
                        && (version.minor > installed.minor
                            || (installed.minor == INITIAL_SEMVER_COMPONENT
                                && version.minor == installed.minor
                                && version.patch > installed.patch))),
                state: ReleaseState::Known,
                latest_release_day,
                release_days,
                license,
            })
        }
        None => Ok(ReleaseAvailability { state: ReleaseState::Known, ..Default::default() }),
    }
}

fn python_license(info: PythonInfo) -> Option<String> {
    let written = info.license.as_ref().and_then(serde_json::Value::as_str);
    let written = written
        .filter(|text| *text != PYPI_NO_LICENSE && license_within_cap(text))
        .map(str::to_owned);
    let classified = || classified_license(info.classifiers.as_deref()?);
    info.license_expression.or(written).or_else(classified)
}

pub(super) fn python_release_license(
    request: &ReleaseRequest,
    bytes: &[u8],
) -> Result<Option<String>> {
    let ecosystem = Ecosystem::PyPi;
    let release: PythonRelease = bounded(ecosystem, bytes, INVALID_PYPI_METADATA)?;
    if ecosystem.package_key(&release.info.name)
        != ecosystem.package_key(request.package().as_str())
        || ecosystem.version(&release.info.version) != request.installed
    {
        return Err(invalid(ecosystem, POPULATION_MISMATCH));
    }
    Ok(python_license(release.info).filter(|license| license_within_cap(license)))
}

pub(super) enum Pom {
    Licensed(Option<String>),
    Inherits { coordinates: String, version: String },
}

pub(super) fn pom(bytes: &[u8], artifact: &str) -> Result<Pom> {
    let mismatch = || invalid(Ecosystem::Maven, INVALID_MAVEN_METADATA);
    if bytes.len() > MAX_POM_BYTES {
        return Err(mismatch());
    }
    let text = std::str::from_utf8(bytes).map_err(|_| mismatch())?;
    let options = roxmltree::ParsingOptions {
        allow_dtd: false,
        nodes_limit: MAX_POM_NODES,
        ..roxmltree::ParsingOptions::default()
    };
    let document = roxmltree::Document::parse_with_options(text.trim_start(), options)
        .map_err(|_| mismatch())?;
    let project = document.root_element();
    if child_text(project, "artifactId") != Some(artifact) {
        return Err(mismatch());
    }
    if let Some(licenses) = child(project, "licenses") {
        let mut named = licenses.children().filter(|node| node.tag_name().name() == "license");
        let only = named.next().filter(|_| named.next().is_none());
        let name = only.and_then(|license| child_text(license, "name"));
        return Ok(Pom::Licensed(name.filter(|name| license_within_cap(name)).map(str::to_owned)));
    }
    let Some(parent) = child(project, "parent") else { return Ok(Pom::Licensed(None)) };
    let part = |tag| child_text(parent, tag).ok_or_else(mismatch);
    let coordinates = format!("{}:{}", part("groupId")?, part("artifactId")?);
    let version = part("version")?;
    if maven_coordinates(&coordinates).is_none() || !plain_segment(version) {
        return Err(mismatch());
    }
    Ok(Pom::Inherits { coordinates, version: version.to_owned() })
}

fn child<'a, 'input>(
    node: roxmltree::Node<'a, 'input>,
    tag: &str,
) -> Option<roxmltree::Node<'a, 'input>> {
    node.children().find(|child| child.is_element() && child.tag_name().name() == tag)
}

fn child_text<'a>(node: roxmltree::Node<'a, '_>, tag: &str) -> Option<&'a str> {
    child(node, tag)?.text().map(str::trim)
}

pub(super) fn plain_segment(value: &str) -> bool {
    !value.starts_with('.')
        && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"._-+!".contains(&byte))
}

fn classified_license(classifiers: &[String]) -> Option<String> {
    let mut named = classifiers.iter().filter(|classifier| {
        classifier.starts_with(PYPI_LICENSE_CLASSIFIER) && *classifier != PYPI_OSI_PARENT_CLASSIFIER
    });
    let (only, None) = (named.next()?, named.next()) else { return None };
    let only = only.strip_prefix(PYPI_LICENSE_CLASSIFIER)?;
    PYPI_CLASSIFIER_LICENSES
        .iter()
        .find(|(classifier, _)| *classifier == only)
        .map(|(_, license)| (*license).to_owned())
}

fn release_day(ecosystem: Ecosystem, timestamp: &str) -> Result<i64> {
    let instant = chrono::DateTime::parse_from_rfc3339(timestamp)
        .map_err(|_| invalid(ecosystem, "invalid release timestamp"))?;
    let now = chrono::Utc::now().timestamp();
    if instant.timestamp() > now + FUTURE_RELEASE_TOLERANCE_SECONDS {
        return Err(invalid(ecosystem, "release timestamp in the future"));
    }
    Ok(instant.timestamp().div_euclid(SECONDS_PER_DAY).min(now.div_euclid(SECONDS_PER_DAY)))
}

pub(super) fn parse_version(ecosystem: Ecosystem, value: &str) -> Result<PackageVersion> {
    if value.len() > MAX_DEPENDENCY_VERSION_BYTES {
        return Err(invalid(ecosystem, "version exceeds bound"));
    }
    ecosystem.version(value).ok_or_else(|| invalid(ecosystem, "invalid release version"))
}

pub(super) fn over_limit(error: &Error) -> bool {
    let Error::DependencyInsights { reason } = error else { return false };
    matches!(reason, DependencyInsightsRejection::ReleaseResponseOverCap { .. })
        || matches!(reason, DependencyInsightsRejection::ReleasePayloadInvalid { detail, .. } if detail == RELEASE_LIMIT_EXCEEDED)
}

const RELEASE_LIMIT_EXCEEDED: &str = "release metadata limit exceeded";

fn bounds_error(ecosystem: Ecosystem, violation: Violation) -> Error {
    let detail = match violation {
        Violation::Depth => "JSON depth exceeds bound",
        Violation::Nesting => "invalid JSON depth",
        _ => RELEASE_LIMIT_EXCEEDED,
    };
    invalid(ecosystem, detail)
}

pub(super) fn invalid(ecosystem: Ecosystem, detail: &str) -> Error {
    rejected(DependencyInsightsRejection::ReleasePayloadInvalid {
        ecosystem: ecosystem.name().to_owned(),
        detail: detail.to_owned(),
    })
}
