mod registry;

use std::collections::BTreeMap;

use shared_errors::{DependencyInsightsRejection, Error, Result};
use shared_types::dependency_insights::{
    CONAN_LOCK, CONAN_MANIFEST, CONAN_RECIPE, GO_MANIFEST, GO_WORK_FILE, GRADLE_BUILDS,
    GRADLE_CATALOG, GRADLE_LOCKS, MAVEN_MANIFEST, MAVEN_SETTINGS, MAX_DEPENDENCY_VERSION_BYTES,
    NUGET_CENTRAL_FILE, PYTHON_PROJECT_FILE, ResolvedVersion, VCPKG_CONFIGURATION, VCPKG_MANIFEST,
    is_sbom_file, notice_blocks,
};
use shared_types::{
    AdvisoryProvenance, ConstraintKind, DeclaredConstraint, DependencyIdentity, DependencyInsight,
    DependencyInsightStatus, DependencyNotice, Ecosystem, MAX_DEPENDENCY_INSIGHTS, PackageSource,
    ReleaseAvailability, ResolutionState,
};

use crate::input::check_name_length;
use crate::inventory::LockGraphs;
use crate::sbom::MAX_SBOM_DOCUMENTS;
use crate::{cargo, cpp, go, maven, npm, nuget, python, sbom};
use registry::{CargoConfig, Configuration, NpmConfig, PrivateSource};

pub use registry::{
    MAX_CONFIG_BYTES, MAX_CONFIG_DEPTH, MAX_CONFIG_ENTRIES, MAX_CONFIG_LINE_BYTES, MAX_CONFIG_NODES,
};

pub const MANIFEST_NAMES: [&str; 14] = [
    "Cargo.toml",
    "package.json",
    PYTHON_PROJECT_FILE,
    "requirements.txt",
    GO_MANIFEST,
    CONAN_MANIFEST,
    CONAN_RECIPE,
    VCPKG_MANIFEST,
    MAVEN_MANIFEST,
    GRADLE_CATALOG,
    GRADLE_LOCKS[0],
    GRADLE_LOCKS[1],
    GRADLE_BUILDS[0],
    GRADLE_BUILDS[1],
];
pub const RELATED_NAMES: [&str; 23] = [
    "Cargo.lock",
    "package-lock.json",
    "npm-shrinkwrap.json",
    "pnpm-lock.yaml",
    nuget::NUGET_LOCK,
    python::UV_LOCK,
    python::POETRY_LOCK,
    CONAN_LOCK,
    VCPKG_CONFIGURATION,
    NUGET_CENTRAL_FILE,
    nuget::NUGET_CONFIGS[0],
    nuget::NUGET_CONFIGS[1],
    nuget::NUGET_CONFIGS[2],
    python::CONFIGS[0],
    python::CONFIGS[1],
    python::CONFIGS[2],
    python::CONFIGS[3],
    ".npmrc",
    ".yarnrc.yml",
    "config",
    "config.toml",
    GO_WORK_FILE,
    MAVEN_SETTINGS,
];
const MAX_DOCUMENTS_PER_ECOSYSTEM: usize = 64;
const MAX_PACKAGE_DOCUMENTS: usize = 512;
pub const MAX_REVISION_DOCUMENTS: usize =
    4 * MAX_DOCUMENTS_PER_ECOSYSTEM + 4 * MAX_PACKAGE_DOCUMENTS + MAX_SBOM_DOCUMENTS;
pub const MAX_REVISION_BYTES: usize = 32 * 1024 * 1024;
pub(crate) const MAX_REVISION_DEPTH: usize = 32;
const NPM_CONFIG: &str = ".npmrc";
const YARN_CONFIG: &str = ".yarnrc.yml";
const CARGO_MANIFEST: &str = "Cargo.toml";
const CARGO_LOCK: &str = "Cargo.lock";
const CARGO_CONFIG: [&str; 2] = [".cargo/config", ".cargo/config.toml"];
const INPUT_INVALID: &str = "revision documents exceed bounds or are not valid UTF-8";
const LOCKFILE_NOTICE: &str = "lockfile is ambiguous or unreadable";
const INPUT_ID: &str = "dependency revision";
pub(crate) const DEPENDENCY_BUDGET: &str = "dependency count exceeds budget";
const NPM_LOCK_PRECEDENCE: [&str; 2] = [npm::SHRINKWRAP_LOCK, npm::PACKAGE_LOCK];
const PNPM_MANAGER: &str = "pnpm";
const NPM_MANAGER: &str = "npm";
const MANAGER_VERSION_SEPARATOR: char = '@';

pub fn document_limit(ecosystem: Ecosystem) -> usize {
    match ecosystem {
        Ecosystem::Npm | Ecosystem::CratesIo | Ecosystem::Conan | Ecosystem::Vcpkg => {
            MAX_DOCUMENTS_PER_ECOSYSTEM
        }
        Ecosystem::Other => MAX_SBOM_DOCUMENTS,
        Ecosystem::NuGet | Ecosystem::PyPi | Ecosystem::Go | Ecosystem::Maven => {
            MAX_PACKAGE_DOCUMENTS
        }
    }
}

pub fn is_document_of(ecosystem: Ecosystem, file_name: &str) -> bool {
    ecosystem.owns_file(file_name)
        || match ecosystem {
            Ecosystem::CratesIo => {
                file_name == CARGO_LOCK
                    || CARGO_CONFIG.iter().any(|path| path.rsplit('/').next() == Some(file_name))
            }
            Ecosystem::Npm => {
                [npm::SHRINKWRAP_LOCK, npm::PACKAGE_LOCK, npm::PNPM_LOCK, NPM_CONFIG, YARN_CONFIG]
                    .contains(&file_name)
            }
            Ecosystem::NuGet => {
                file_name == nuget::NUGET_LOCK || nuget::NUGET_CONFIGS.contains(&file_name)
            }
            Ecosystem::PyPi => {
                python::CONFIGS.contains(&file_name) || python::LOCKS.contains(&file_name)
            }
            Ecosystem::Go
            | Ecosystem::Maven
            | Ecosystem::Conan
            | Ecosystem::Vcpkg
            | Ecosystem::Other => false,
        }
}

pub use crate::python::included as included_documents;

pub(crate) fn check_declaration(
    path: &str,
    (name, raw): (&str, Option<&str>),
    found: usize,
    invalid_name: &str,
) -> Result<()> {
    check_name_length(name)?;
    if name.is_empty()
        || name.chars().any(char::is_control)
        || raw.is_some_and(|raw| {
            raw.len() > MAX_DEPENDENCY_VERSION_BYTES || raw.chars().any(char::is_control)
        })
    {
        return Err(invalid_at(path, invalid_name));
    }
    if found >= MAX_DEPENDENCY_INSIGHTS {
        return Err(invalid_at(path, DEPENDENCY_BUDGET));
    }
    Ok(())
}

pub(crate) fn resolved_row(
    mut row: DependencyInsight,
    version: &str,
    lockfile: &str,
) -> DependencyInsight {
    row.resolution_state = ResolutionState::Resolved;
    row.resolved = Some(ResolvedVersion {
        version: version.to_owned(),
        span: None,
        lockfile_path: lockfile.to_owned(),
    });
    row
}

pub(crate) fn identified(
    (ecosystem, name, source): (Ecosystem, &str, PackageSource),
    manifest_path: &str,
) -> DependencyIdentity {
    DependencyIdentity {
        ecosystem,
        name: name.to_owned(),
        alias_of: None,
        source,
        version: None,
        manifest_path: manifest_path.to_owned(),
        workspace_root: directory(manifest_path).to_owned(),
    }
}

pub(crate) fn constrained(raw: &str, kind: ConstraintKind, section: &str) -> DeclaredConstraint {
    DeclaredConstraint { raw: raw.to_owned(), span: None, kind, section: Some(section.to_owned()) }
}

pub(crate) fn declared_row(
    identity: DependencyIdentity,
    declared: DeclaredConstraint,
) -> DependencyInsight {
    let public = identity.source.is_public_registry();
    DependencyInsight {
        identity,
        declared,
        resolved: None,
        resolution_state: if public {
            ResolutionState::Unresolved
        } else {
            ResolutionState::UnsupportedSource
        },
        unsupported_reason: None,
        failure_reason: None,
        findings: Vec::new(),
        releases: ReleaseAvailability::default(),
        provenance: AdvisoryProvenance::default(),
        status: if public {
            DependencyInsightStatus::Unknown
        } else {
            DependencyInsightStatus::Unsupported
        },
    }
}

pub fn invalid(detail: &str) -> Error {
    invalid_at(INPUT_ID, detail)
}

pub fn invalid_at(manifest: &str, detail: &str) -> Error {
    Error::DependencyInsights {
        reason: DependencyInsightsRejection::ManifestParseFailed {
            manifest: manifest.to_owned(),
            detail: detail.to_owned(),
        },
    }
}

#[derive(serde::Deserialize)]
struct ManifestManager {
    #[serde(rename = "packageManager")]
    package_manager: Option<serde_json::Value>,
}

pub fn analyze(
    documents: &BTreeMap<String, Vec<u8>>,
    ecosystems: &[Ecosystem],
) -> Result<(Vec<DependencyInsight>, Vec<DependencyNotice>)> {
    analyze_with_cargo_parser(documents, ecosystems, &mut cargo::StandardCargoDocumentParser)
}

pub fn analyze_with_cargo_parser(
    documents: &BTreeMap<String, Vec<u8>>,
    ecosystems: &[Ecosystem],
    parser: &mut impl cargo::CargoDocumentParser,
) -> Result<(Vec<DependencyInsight>, Vec<DependencyNotice>)> {
    collect(documents, ecosystems, parser, None)
}

pub fn reject_notices(
    (rows, notices): (Vec<DependencyInsight>, Vec<DependencyNotice>),
) -> Result<Vec<DependencyInsight>> {
    let blocking = notices.iter().find_map(|notice| match notice {
        DependencyNotice::UnreadableLicenses { .. }
        | DependencyNotice::UnreadableLicenseRules { .. } => None,
        DependencyNotice::UnreadableManifest { manifest, .. } if !notice_blocks(manifest) => None,
        DependencyNotice::AmbiguousLockfiles { manifest, .. }
        | DependencyNotice::UnreadableLockfile { manifest, .. }
        | DependencyNotice::UnreadableManifest { manifest, .. } => Some(manifest),
    });
    match blocking {
        Some(manifest) => Err(invalid_at(manifest, LOCKFILE_NOTICE)),
        None => Ok(rows),
    }
}

pub(crate) fn collect(
    documents: &BTreeMap<String, Vec<u8>>,
    ecosystems: &[Ecosystem],
    parser: &mut impl cargo::CargoDocumentParser,
    mut graphs: Option<&mut LockGraphs>,
) -> Result<(Vec<DependencyInsight>, Vec<DependencyNotice>)> {
    if documents.len() > MAX_REVISION_DOCUMENTS {
        return Err(invalid(INPUT_INVALID));
    }
    let mut bytes = 0usize;
    for (path, content) in documents {
        if path.len() > shared_types::MAX_DEPENDENCY_PATH_BYTES
            || path.split('/').count() > MAX_REVISION_DEPTH
            || path.split('/').any(|part| part.is_empty() || part == "." || part == "..")
            || path.contains(['\\', ':'])
            || path.chars().any(char::is_control)
        {
            return Err(invalid_at(path, INPUT_INVALID));
        }
        if is_sbom_file(path) {
            continue;
        }
        bytes = bytes.checked_add(content.len()).ok_or_else(|| invalid(INPUT_INVALID))?;
        if bytes > MAX_REVISION_BYTES {
            return Err(invalid(INPUT_INVALID));
        }
    }
    let mut result = Vec::new();
    let mut notices = Vec::new();
    let mut cargo_cache = cargo::CargoDocumentCache::default();
    let mut python = if ecosystems.contains(&Ecosystem::PyPi) {
        python::PythonFiles::read(documents)
    } else {
        python::PythonFiles::default()
    };
    let mut go = if ecosystems.contains(&Ecosystem::Go) {
        go::GoFiles::read(documents)
    } else {
        go::GoFiles::default()
    };
    let mut maven = if ecosystems.contains(&Ecosystem::Maven) {
        maven::MavenFiles::read(documents)
    } else {
        maven::MavenFiles::default()
    };
    for (path, bytes) in documents {
        let analysed = manifest_rows(
            documents,
            ecosystems,
            parser,
            graphs.as_deref_mut(),
            &mut cargo_cache,
            &mut notices,
            (path, bytes, &mut python, &mut go, &mut maven),
        );
        let mut rows = match analysed {
            Ok(Some(rows)) => rows,
            Ok(None) => continue,
            Err(error) => {
                let notice = unreadable_manifest(error)?;
                if !notices.contains(&notice) {
                    notices.push(notice);
                }
                continue;
            }
        };
        if rows.len() > MAX_DEPENDENCY_INSIGHTS.saturating_sub(result.len()) {
            return Err(invalid_at(path, INPUT_INVALID));
        }
        result.append(&mut rows);
    }
    sbom::append(documents, ecosystems, &mut result, &mut notices);
    Ok((result, notices))
}

fn unreadable_manifest(error: Error) -> Result<DependencyNotice> {
    match &error {
        Error::DependencyInsights {
            reason: DependencyInsightsRejection::ManifestParseFailed { manifest, detail },
        } => Ok(DependencyNotice::UnreadableManifest {
            manifest: manifest.clone(),
            detail: detail.clone(),
        }),
        Error::DependencyInsights {
            reason: DependencyInsightsRejection::WorkspaceRootNotResolvable { manifest },
        } => Ok(DependencyNotice::UnreadableManifest {
            manifest: manifest.clone(),
            detail: error.to_string(),
        }),
        _ => Err(error),
    }
}

fn manifest_rows(
    documents: &BTreeMap<String, Vec<u8>>,
    ecosystems: &[Ecosystem],
    parser: &mut impl cargo::CargoDocumentParser,
    mut graphs: Option<&mut LockGraphs>,
    cargo_cache: &mut cargo::CargoDocumentCache,
    notices: &mut Vec<DependencyNotice>,
    (path, bytes, python, go, maven): (
        &String,
        &Vec<u8>,
        &mut python::PythonFiles<'_>,
        &mut go::GoFiles<'_>,
        &mut maven::MavenFiles<'_>,
    ),
) -> Result<Option<Vec<DependencyInsight>>> {
    let name = path.rsplit('/').next();
    let rows = if name == Some(CARGO_MANIFEST) && ecosystems.contains(&Ecosystem::CratesIo) {
        if cargo_cache.unreadable_member(path) {
            return Ok(None);
        }
        let text = text(path, bytes)?;
        let mut root = directory(path);
        let mut workspace = None;
        for ancestor in ancestors(path) {
            let candidate = join(ancestor, CARGO_MANIFEST);
            if let Some(content) = documents.get(&candidate) {
                let content = self::text(&candidate, content)?;
                if cargo_cache.has_workspace(content, &candidate, parser)? {
                    root = ancestor;
                    workspace = Some(content);
                    break;
                }
            }
        }
        let lock_path = join(root, CARGO_LOCK);
        let configured = Configuration::from_result(cargo_configuration(documents, path));
        let workspace_configured =
            Configuration::from_result(cargo_configuration(documents, &join(root, CARGO_MANIFEST)));
        let mut attempt = |lock: Option<&str>| -> Result<Vec<DependencyInsight>> {
            let mut rows = cargo::analyze_cargo_cached(
                cargo::CargoAnalysisInput {
                    manifest_path: path,
                    manifest_text: text,
                    workspace_root: root,
                    workspace_manifest: workspace,
                    lockfile: lock.map(|text| cargo::CargoLockfile { path: &lock_path, text }),
                },
                cargo_cache,
                parser,
                Some(documents),
            )?;
            registry::refuse_redirected(&mut rows, &configured, &workspace_configured);
            if let Some(graphs) = graphs.as_deref_mut() {
                graphs.record(&rows, |_| cargo_cache.lock_graph(&lock_path))?;
                if let Some((name, version, license)) = cargo_cache.package_license(path, root)? {
                    graphs.licenses.insert((lock_path.clone(), name, version), license);
                }
            }
            Ok(rows)
        };
        let first = documents
            .get(&lock_path)
            .map(|bytes| lock_text(&lock_path, bytes))
            .transpose()
            .and_then(&mut attempt);
        unlocked_on_lock_failure(first, path, notices, || attempt(None))?
    } else if name == Some(npm::NPM_MANIFEST_NAME) && ecosystems.contains(&Ecosystem::Npm) {
        let lock = match npm_lock(documents, path, npm_manager(path, bytes)?.as_deref()) {
            LockChoice::Locked(lock) => Some(lock),
            LockChoice::Unlocked => None,
            LockChoice::Ambiguous(lockfiles) => {
                notices.push(DependencyNotice::AmbiguousLockfiles {
                    manifest: path.clone(),
                    lockfiles,
                });
                None
            }
        };
        let configured = Configuration::from_result(npm_configuration(documents, path));
        let context = registry_context(&configured);
        let mut attempt = |lock: Option<npm::NpmLockfile<'_>>| -> Result<Vec<DependencyInsight>> {
            let workspace_path = match lock {
                Some(lock) => join(directory(lock.path), npm::NPM_MANIFEST_NAME),
                None => path.to_owned(),
            };
            let workspace_configured =
                Configuration::from_result(npm_configuration(documents, &workspace_path));
            let (mut rows, parsed_lock) = npm::parse_manifest_locked(path, bytes, lock, &context)?;
            registry::refuse_redirected(&mut rows, &configured, &workspace_configured);
            if let (Some(graphs), Some(parsed)) = (graphs.as_deref_mut(), &parsed_lock) {
                graphs.record(&rows, |truncated| parsed.graph(&context, truncated))?;
                graphs.mark_private(&rows, |name| {
                    registry::redirected(&configured, &workspace_configured, name)
                });
            }
            Ok(rows)
        };
        unlocked_on_lock_failure(attempt(lock), path, notices, || attempt(None))?
    } else if ecosystems.contains(&Ecosystem::NuGet)
        && name.is_some_and(|name| Ecosystem::NuGet.is_manifest(name))
    {
        let central = ancestors(path)
            .into_iter()
            .find_map(|root| documents.get_key_value(&join(root, NUGET_CENTRAL_FILE)))
            .map(|(path, bytes)| (path.as_str(), bytes.as_slice()));
        let lock = documents
            .get_key_value(&join(directory(path), nuget::NUGET_LOCK))
            .map(|(path, bytes)| (path.as_str(), bytes.as_slice()));
        let configured = Configuration::from_result(nuget_configuration(documents, path));
        let mut attempt = |lock: Option<(&str, &[u8])>| -> Result<Vec<DependencyInsight>> {
            let (mut rows, parsed) =
                nuget::analyze((path.as_str(), bytes.as_slice()), central, lock)?;
            registry::refuse_redirected(&mut rows, &configured, &configured);
            if let (Some(graphs), Some(parsed)) = (graphs.as_deref_mut(), &parsed) {
                graphs.record(&rows, |_| Ok(parsed.graph()))?;
            }
            Ok(rows)
        };
        unlocked_on_lock_failure(attempt(lock), path, notices, || attempt(None))?
    } else if python.declaring.contains(path.as_str()) {
        if let Some(error) = python.failed.remove(path.as_str()) {
            return Err(error);
        }
        let Some(parsed) = python.parsed.get(path.as_str()) else {
            return Ok(None);
        };
        let configured = Configuration::Parsed(PrivateSource {
            private: python.private.contains(path.as_str()),
        });
        let sources = python.sources(path);
        let locked =
            (name == Some(PYTHON_PROJECT_FILE)).then(|| python_lock(documents, path)).flatten();
        let mut attempt = |locked: Option<PythonLockChoice<'_>>| -> Result<Vec<DependencyInsight>> {
            let (lock, member) = match locked {
                Some(locked) => (Some(locked.lockfile), locked.member),
                None => (None, None),
            };
            let (mut rows, graph) = python::analyze(path, parsed, &sources, lock, member)?;
            registry::refuse_redirected(&mut rows, &configured, &configured);
            if let Some(graphs) = graphs.as_deref_mut() {
                graphs.record(&rows, |_| Ok(graph))?;
            }
            Ok(rows)
        };
        unlocked_on_lock_failure(attempt(locked), path, notices, || attempt(None))?
    } else if let Some(analysed) = cpp::rows(documents, ecosystems, path, notices)
        .or_else(|| go.rows(path))
        .or_else(|| maven.rows(path))
    {
        let rows = analysed?;
        if let Some(graphs) = graphs {
            graphs.pin(&rows);
        }
        rows
    } else {
        return Ok(None);
    };
    Ok(Some(rows))
}

fn npm_manager(path: &str, bytes: &[u8]) -> Result<Option<String>> {
    let manifest: ManifestManager =
        serde_json::from_slice(bytes).map_err(|error| invalid_at(path, &error.to_string()))?;
    Ok(manifest
        .package_manager
        .as_ref()
        .and_then(serde_json::Value::as_str)
        .and_then(|value| value.split(MANAGER_VERSION_SEPARATOR).next())
        .map(str::to_owned))
}

fn choose_lock(present: &[&'static str], manager: Option<&str>) -> Option<&'static str> {
    let npm_lock = NPM_LOCK_PRECEDENCE.into_iter().find(|name| present.contains(name));
    let pnpm = present.contains(&npm::PNPM_LOCK);
    match (manager, npm_lock, pnpm) {
        (Some(PNPM_MANAGER), _, true) => Some(npm::PNPM_LOCK),
        (Some(NPM_MANAGER), Some(name), _) | (_, Some(name), false) => Some(name),
        (_, None, true) => Some(npm::PNPM_LOCK),
        _ => None,
    }
}

fn npm_lock<'a>(
    documents: &'a BTreeMap<String, Vec<u8>>,
    path: &str,
    manager: Option<&str>,
) -> LockChoice<'a> {
    for ancestor in ancestors(path) {
        let present: Vec<&'static str> = npm::NPM_LOCKFILE_NAMES
            .into_iter()
            .filter(|name| documents.contains_key(&join(ancestor, name)))
            .collect();
        if present.is_empty() {
            continue;
        }
        return match choose_lock(&present, manager) {
            Some(name) => documents
                .get_key_value(&join(ancestor, name))
                .map_or(LockChoice::Unlocked, |(path, bytes)| {
                    LockChoice::Locked(npm::NpmLockfile { path, bytes })
                }),
            None => {
                LockChoice::Ambiguous(present.iter().map(|name| join(ancestor, name)).collect())
            }
        };
    }
    LockChoice::Unlocked
}

enum LockChoice<'a> {
    Locked(npm::NpmLockfile<'a>),
    Unlocked,
    Ambiguous(Vec<String>),
}

pub(crate) fn unlocked_on_lock_failure(
    first: Result<Vec<DependencyInsight>>,
    manifest: &str,
    notices: &mut Vec<DependencyNotice>,
    unlocked: impl FnOnce() -> Result<Vec<DependencyInsight>>,
) -> Result<Vec<DependencyInsight>> {
    match first {
        Err(Error::DependencyInsights {
            reason: DependencyInsightsRejection::LockfileParseFailed { lockfile, detail },
        }) => {
            notices.push(DependencyNotice::UnreadableLockfile {
                manifest: manifest.to_owned(),
                lockfile,
                detail,
            });
            unlocked()
        }
        other => other,
    }
}

pub(crate) fn lock_text<'a>(path: &str, bytes: &'a [u8]) -> Result<&'a str> {
    std::str::from_utf8(bytes).map_err(|_| Error::DependencyInsights {
        reason: DependencyInsightsRejection::LockfileParseFailed {
            lockfile: path.to_owned(),
            detail: INPUT_INVALID.to_owned(),
        },
    })
}

pub(crate) fn text<'a>(path: &str, bytes: &'a [u8]) -> Result<&'a str> {
    std::str::from_utf8(bytes).map_err(|_| invalid_at(path, INPUT_INVALID))
}

pub(crate) fn directory(path: &str) -> &str {
    match path.rsplit_once('/') {
        Some((parent, _)) => parent,
        None => "",
    }
}

pub(crate) fn join(root: &str, name: &str) -> String {
    if root.is_empty() { name.to_owned() } else { format!("{root}/{name}") }
}

pub(crate) fn ancestors(path: &str) -> Vec<&str> {
    let mut current = directory(path);
    let mut result = vec![current];
    while !current.is_empty() {
        current = directory(current);
        result.push(current);
    }
    result
}

fn npm_configuration(documents: &BTreeMap<String, Vec<u8>>, path: &str) -> Result<NpmConfig> {
    let mut config = NpmConfig::default();
    for root in ancestors(path).into_iter().rev() {
        let mut layer = NpmConfig::default();
        if let Some(bytes) = documents.get(&join(root, NPM_CONFIG)) {
            layer.merge(bytes)?;
        }
        let yarn_path = join(root, YARN_CONFIG);
        if let Some(bytes) = documents.get(&yarn_path) {
            layer.merge_yarn(&yarn_path, bytes)?;
        }
        config.overlay(layer);
    }
    Ok(config)
}

fn cargo_configuration(documents: &BTreeMap<String, Vec<u8>>, path: &str) -> Result<CargoConfig> {
    let mut config = CargoConfig::default();
    for root in ancestors(path).into_iter().rev() {
        for name in CARGO_CONFIG {
            if let Some(bytes) = documents.get(&join(root, name)) {
                config.merge(bytes)?;
                break;
            }
        }
    }
    Ok(config)
}

fn nuget_configuration(documents: &BTreeMap<String, Vec<u8>>, path: &str) -> Result<PrivateSource> {
    let mut config = PrivateSource::default();
    for root in ancestors(path) {
        for name in nuget::NUGET_CONFIGS {
            let path = join(root, name);
            if let Some(bytes) = documents.get(&path) {
                config.private |= nuget::names_private_source(&path, bytes)?;
            }
        }
    }
    Ok(config)
}

struct PythonLockChoice<'a> {
    lockfile: (&'a str, &'a [u8]),
    member: Option<&'a str>,
}

fn python_lock<'a>(
    documents: &'a BTreeMap<String, Vec<u8>>,
    path: &'a str,
) -> Option<PythonLockChoice<'a>> {
    let own = directory(path);
    ancestors(path).into_iter().find_map(|root| {
        let (found, bytes) = python::LOCKS
            .into_iter()
            .find_map(|name| documents.get_key_value(&join(root, name)))?;
        let member = (root != own)
            .then(|| own.strip_prefix(root).map(|below| below.trim_start_matches('/')))
            .flatten();
        Some(PythonLockChoice { lockfile: (found.as_str(), bytes.as_slice()), member })
    })
}

fn registry_context(configured: &Configuration<NpmConfig>) -> npm::RegistryContext {
    match configured {
        Configuration::Parsed(config) => config.context(),
        Configuration::Invalid => npm::RegistryContext::default(),
    }
}
