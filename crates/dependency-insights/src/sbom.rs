use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde_json::Value;
use shared_types::dependency_insights::*;

use crate::revision::{declared_row, directory, resolved_row};

pub const MAX_SBOM_DOCUMENTS: usize = 32;
pub const MAX_SBOM_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_SBOM_TOTAL_BYTES: usize = 16 * 1024 * 1024;
const MAX_SBOM_ENTRIES: usize = 10_000;
const PURL_SCHEME: &str = "pkg:";
const SECTION: &str = "sbom";
const REPOSITORY_QUALIFIER: &str = "repository_url";
const PORT_QUALIFIER: &str = "port_version";
const PUBLIC_REPOSITORIES: [(Ecosystem, &str); 11] = [
    (Ecosystem::Npm, "registry.npmjs.org"),
    (Ecosystem::CratesIo, "crates.io"),
    (Ecosystem::CratesIo, "index.crates.io"),
    (Ecosystem::CratesIo, "github.com/rust-lang/crates.io-index"),
    (Ecosystem::NuGet, "api.nuget.org/v3/index.json"),
    (Ecosystem::NuGet, "www.nuget.org"),
    (Ecosystem::PyPi, "pypi.org"),
    (Ecosystem::PyPi, "pypi.org/simple"),
    (Ecosystem::Go, "proxy.golang.org"),
    (Ecosystem::Conan, "center.conan.io"),
    (Ecosystem::Vcpkg, "github.com/microsoft/vcpkg"),
];
const UNREADABLE: &str = "SBOM is too large, or not CycloneDX or SPDX 2 JSON";
const BAD_ENTRIES: &str = "SBOM entries with a package URL that cannot be read were left out";
const TOO_MANY: &str = "SBOM entries beyond the limit were not read";

pub(crate) type Package = (Ecosystem, String, String);

pub(crate) fn package_of(identity: &DependencyIdentity, version: &str) -> Package {
    let key = identity.ecosystem.package_key(&identity.name);
    (identity.ecosystem, key, version.trim_start_matches('v').to_owned())
}

struct Purl {
    ecosystem: Ecosystem,
    name: String,
    version: Option<String>,
    source: PackageSource,
}

fn decoded(raw: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(raw.len());
    let mut rest = raw.bytes();
    while let Some(byte) = rest.next() {
        if byte == b'%' {
            let digits = [rest.next()?, rest.next()?];
            let digits = std::str::from_utf8(&digits).ok()?;
            bytes.push(u8::from_str_radix(digits, 16).ok()?);
        } else {
            bytes.push(byte);
        }
    }
    String::from_utf8(bytes).ok().filter(|text| !text.chars().any(char::is_control))
}

fn public(ecosystem: Ecosystem, url: &str) -> bool {
    let bare = match url.split_once("://") {
        Some((_, rest)) => rest,
        None => url,
    };
    let bare = bare.trim_end_matches('/').trim_end_matches(".git");
    PUBLIC_REPOSITORIES.contains(&(ecosystem, bare))
}

fn purl(raw: &str) -> Option<Purl> {
    let body = raw.strip_prefix(PURL_SCHEME)?.trim_start_matches('/');
    let body = body.split('#').next()?;
    let (body, qualifiers) = match body.split_once('?') {
        Some((body, qualifiers)) => (body, Some(qualifiers)),
        None => (body, None),
    };
    let (kind, path) = body.split_once('/')?;
    let (namespace, last) = match path.rsplit_once('/') {
        Some((namespace, last)) => (Some(decoded(namespace)?), last),
        None => (None, path),
    };
    let (name, version) = match last.split_once('@') {
        Some((name, version)) => (name, Some(decoded(version)?)),
        None => (last, None),
    };
    let name = decoded(name).filter(|name| !name.is_empty())?;
    let joined = match &namespace {
        Some(namespace) => format!("{namespace}/{name}"),
        None => name.clone(),
    };
    let (ecosystem, name) = match kind.to_ascii_lowercase().as_str() {
        "npm" => (Ecosystem::Npm, joined),
        "golang" => (Ecosystem::Go, joined),
        "cargo" => (Ecosystem::CratesIo, name),
        "nuget" => (Ecosystem::NuGet, name),
        "pypi" => (Ecosystem::PyPi, name),
        "conan" => (Ecosystem::Conan, name),
        "vcpkg" => (Ecosystem::Vcpkg, name),
        kind => (Ecosystem::Other, format!("{kind}/{joined}")),
    };
    let mut values = BTreeMap::new();
    for pair in qualifiers.into_iter().flat_map(|qualifiers| qualifiers.split('&')) {
        let (key, value) = pair.split_once('=')?;
        values.insert(key.to_ascii_lowercase(), decoded(value)?);
    }
    let source = match values.get(REPOSITORY_QUALIFIER) {
        Some(url) if !public(ecosystem, url) => PackageSource::PrivateRegistry,
        _ => PackageSource::Registry,
    };
    let port = values.get(PORT_QUALIFIER).filter(|port| port.as_str() != "0");
    let version = match (ecosystem, version, port) {
        (Ecosystem::Vcpkg, Some(version), Some(port)) => Some(format!("{version}#{port}")),
        (_, version, _) => version,
    };
    Some(Purl { ecosystem, name, version, source })
}

fn list<'a>(value: &'a Value, key: &str) -> impl Iterator<Item = &'a Value> {
    value.get(key).and_then(Value::as_array).into_iter().flatten()
}

fn entries(bytes: &[u8]) -> Option<Vec<(String, Option<String>)>> {
    let document: Value = serde_json::from_slice(bytes).ok()?;
    let word = |value: &Value, key: &str| value.get(key).and_then(Value::as_str).map(str::to_owned);
    let mut found = Vec::new();
    if document.get("bomFormat").and_then(Value::as_str) == Some("CycloneDX") {
        let mut pending: VecDeque<&Value> = list(&document, "components").collect();
        while let Some(component) = pending.pop_front() {
            found.extend(word(component, "purl").map(|purl| (purl, word(component, "version"))));
            pending.extend(list(component, "components"));
        }
    } else if document.get("spdxVersion").is_some() {
        for package in list(&document, "packages") {
            for reference in list(package, "externalRefs") {
                if word(reference, "referenceType").as_deref() == Some("purl") {
                    let version = word(package, "versionInfo");
                    found.extend(word(reference, "referenceLocator").map(|purl| (purl, version)));
                }
            }
        }
    } else {
        return None;
    }
    Some(found)
}

fn row(path: &str, found: Purl) -> Option<DependencyInsight> {
    let Purl { ecosystem, name, version, source } = found;
    let raw = match &version {
        Some(version) => version.clone(),
        None => String::new(),
    };
    if name.len() > MAX_DEPENDENCY_NAME_BYTES || raw.len() > MAX_DEPENDENCY_VERSION_BYTES {
        return None;
    }
    let version = version.filter(|version| {
        !version.is_empty()
            && (!ecosystem.has_public_data() || ecosystem.version(version).is_some())
    });
    let row = declared_row(
        DependencyIdentity {
            ecosystem,
            name,
            alias_of: None,
            source,
            version: version.clone(),
            manifest_path: path.to_owned(),
            workspace_root: directory(path).to_owned(),
        },
        DeclaredConstraint {
            raw,
            span: None,
            kind: ConstraintKind::Exact,
            section: Some(SECTION.to_owned()),
        },
    );
    Some(match version {
        Some(version) => resolved_row(row, &version, path),
        None => row,
    })
}

pub(crate) fn append(
    documents: &BTreeMap<String, Vec<u8>>,
    ecosystems: &[Ecosystem],
    rows: &mut Vec<DependencyInsight>,
    notices: &mut Vec<DependencyNotice>,
) {
    let mut known: BTreeSet<Package> = rows
        .iter()
        .filter_map(|row| {
            row.resolved.as_ref().map(|resolved| package_of(&row.identity, &resolved.version))
        })
        .collect();
    let mut bytes_left = MAX_SBOM_TOTAL_BYTES;
    let mut rows_left = MAX_SBOM_ENTRIES.min(MAX_DEPENDENCY_INSIGHTS.saturating_sub(rows.len()));
    let mut notice = |manifest: &str, detail: &str| {
        notices.push(DependencyNotice::UnreadableManifest {
            manifest: manifest.to_owned(),
            detail: detail.to_owned(),
        });
    };
    for (path, bytes) in documents.iter().filter(|(path, _)| is_sbom_file(path)) {
        let within = bytes.len() <= MAX_SBOM_BYTES && bytes.len() <= bytes_left;
        let Some(listed) = within.then(|| entries(bytes)).flatten() else {
            notice(path, UNREADABLE);
            continue;
        };
        bytes_left -= bytes.len();
        let mut skipped = false;
        for (locator, written) in listed {
            let parsed = purl(&locator).map(|mut parsed| {
                parsed.version = parsed.version.or(written);
                parsed
            });
            let Some(row) = parsed.and_then(|parsed| row(path, parsed)) else {
                skipped = true;
                continue;
            };
            if !ecosystems.contains(&row.identity.ecosystem)
                || !known.insert(package_of(&row.identity, &row.declared.raw))
            {
                continue;
            }
            let Some(left) = rows_left.checked_sub(1) else {
                notice(path, TOO_MANY);
                break;
            };
            rows_left = left;
            rows.push(row);
        }
        if skipped {
            notice(path, BAD_ENTRIES);
        }
    }
}
