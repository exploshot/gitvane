pub(crate) mod document;
mod lockfile;
mod spans;

use std::collections::BTreeMap;

use shared_errors::Result;
use shared_types::dependency_insights::{
    AdvisoryProvenance, ConstraintKind, DeclaredConstraint, DependencyIdentity, DependencyInsight,
    DependencyInsightStatus, DependencyUnsupportedReason, Ecosystem, MAX_DEPENDENCY_INSIGHTS,
    MAX_DEPENDENCY_VERSION_BYTES, PackageSource, ReleaseAvailability, ResolutionState,
    ResolvedVersion,
};

use document::Document;
pub(crate) use lockfile::{PACKAGE_LOCK, PNPM_LOCK, ParsedLockfile, SHRINKWRAP_LOCK};

pub use document::{
    MAX_NPM_DOCUMENT_BYTES, MAX_NPM_DOCUMENT_DEPTH, MAX_NPM_DOCUMENT_NODES, MAX_NPM_STRING_BYTES,
    MAX_NPM_YAML_DOCUMENTS,
};

pub const MAX_NPM_REGISTRY_SCOPES: usize = 512;
pub const MAX_NPM_SPECIFIER_BYTES: usize = 4_096;
pub const NPM_MANIFEST_NAME: &str = "package.json";
pub const NPM_LOCKFILE_NAMES: [&str; 3] =
    ["package-lock.json", "npm-shrinkwrap.json", "pnpm-lock.yaml"];
const DEPENDENCIES: &str = "dependencies";
const OPTIONAL_DEPENDENCIES: &str = "optionalDependencies";
const DEPENDENCY_SECTIONS: [&str; 3] = [DEPENDENCIES, "devDependencies", OPTIONAL_DEPENDENCIES];
const INVALID_NAME: &str = "invalid npm package name";
const INVALID_ALIAS: &str = "invalid npm alias specifier";
const INVALID_SPECIFIER: &str = "empty or oversized dependency specifier";
const INVALID_RANGE: &str = "invalid npm dependency range";
const DEPENDENCY_BUDGET: &str = "dependency count exceeds budget";
const SCOPE_BUDGET: &str = "registry scope count exceeds budget";
const INVALID_SCOPE: &str = "invalid registry scope";
const SCOPE_VALIDATION_SUFFIX: &str = "/scope-validation";
const WORKSPACE_PREFIX: &str = "workspace:";
const NPM_ALIAS_PREFIX: &str = "npm:";
const GIT_PREFIXES: [&str; 7] =
    ["git:", "git+", "git@", "github:", "gitlab:", "bitbucket:", "ssh:"];
const PATH_PREFIXES: [&str; 5] = ["file:", "link:", "workspace:", "./", "../"];
const URL_PREFIXES: [&str; 2] = ["https:", "http:"];

const _: () = assert!(MAX_NPM_SPECIFIER_BYTES <= MAX_NPM_STRING_BYTES);
const _: () = assert!(MAX_NPM_DOCUMENT_DEPTH < MAX_NPM_DOCUMENT_NODES);

enum NpmConstraint {
    Range(node_semver::Range),
    Unsupported,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RegistryProvenance {
    #[default]
    Unknown,
    PublicNpm,
    Private,
}

#[derive(Debug, Clone, Default)]
pub struct RegistryContext {
    pub default: RegistryProvenance,
    pub scopes: BTreeMap<String, RegistryProvenance>,
}

impl RegistryContext {
    fn source(&self, name: &str) -> PackageSource {
        let scope = name.split_once('/').map(|(scope, _)| scope);
        let provenance = match scope.and_then(|scope| self.scopes.get(scope)) {
            Some(provenance) => *provenance,
            None => self.default,
        };
        match provenance {
            RegistryProvenance::Unknown => PackageSource::Unsupported,
            RegistryProvenance::PublicNpm => PackageSource::Registry,
            RegistryProvenance::Private => PackageSource::PrivateRegistry,
        }
    }

    fn validate(&self, document: Document<'_>) -> Result<()> {
        if self.scopes.len() > MAX_NPM_REGISTRY_SCOPES {
            return Err(document.error(SCOPE_BUDGET));
        }
        for scope in self.scopes.keys() {
            if !scope.starts_with('@') || scope.contains('/') || !valid_name_part(&scope[1..]) {
                return Err(document.error(INVALID_SCOPE));
            }
            crate::input::check_name_length_with_suffix(scope, SCOPE_VALIDATION_SUFFIX)?;
            validate_name(document, &format!("{scope}{SCOPE_VALIDATION_SUFFIX}"))?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy)]
pub struct NpmLockfile<'a> {
    pub path: &'a str,
    pub bytes: &'a [u8],
}

pub fn parse_manifest(
    path: &str,
    bytes: &[u8],
    lockfile: Option<NpmLockfile<'_>>,
    registry: &RegistryContext,
) -> Result<Vec<DependencyInsight>> {
    parse_manifest_locked(path, bytes, lockfile, registry).map(|(rows, _)| rows)
}

pub(crate) fn yaml_object(
    path: &str,
    bytes: &[u8],
) -> Result<serde_json::Map<String, serde_json::Value>> {
    let document = Document { path, lockfile: false };
    let mut documents = document.yaml_documents(bytes)?.into_iter();
    match (documents.next(), documents.next()) {
        (None, _) => Ok(serde_json::Map::new()),
        (Some(root), None) => Ok(document.object(&root)?.clone()),
        (Some(_), Some(_)) => Err(document.error("expected a single yaml document")),
    }
}

pub(crate) fn parse_manifest_locked<'a>(
    path: &str,
    bytes: &[u8],
    lockfile: Option<NpmLockfile<'a>>,
    registry: &RegistryContext,
) -> Result<(Vec<DependencyInsight>, Option<ParsedLockfile<'a>>)> {
    let document = Document { path, lockfile: false };
    registry.validate(document)?;
    let value = document.json(bytes)?;
    if path.rsplit('/').next() != Some(NPM_MANIFEST_NAME) {
        return Err(document.error("expected package.json"));
    }
    let manifest = document.object(&value)?;
    let parsed_lock = lockfile.map(ParsedLockfile::parse).transpose()?;
    let importer = parsed_lock.as_ref().map(|lockfile| lockfile.importer(path)).transpose()?;
    let workspace_root = match &parsed_lock {
        Some(lockfile) => lockfile.root,
        None => match path.rsplit_once('/') {
            Some((directory, _)) => directory,
            None => "",
        },
    };
    let spans = spans::dependency_spans(bytes);
    let optional_dependencies =
        manifest.get(OPTIONAL_DEPENDENCIES).map(|value| document.object(value)).transpose()?;
    let mut insights = Vec::new();
    for section in DEPENDENCY_SECTIONS {
        let Some(dependencies) = manifest.get(section) else { continue };
        for (alias, specifier) in document.object(dependencies)? {
            if section == DEPENDENCIES
                && optional_dependencies.is_some_and(|optional| optional.contains_key(alias))
            {
                continue;
            }
            if insights.len() >= MAX_DEPENDENCY_INSIGHTS {
                return Err(document.error(DEPENDENCY_BUDGET));
            }
            validate_name(document, alias)?;
            let raw = document.string(specifier)?;
            if raw.is_empty()
                || raw.len() > MAX_NPM_SPECIFIER_BYTES
                || raw.chars().any(char::is_control)
            {
                return Err(document.error(INVALID_SPECIFIER));
            }
            let (name, version_constraint, alias_of) = alias_identity(document, alias, raw)?;
            let declared_source = source_from_specifier(version_constraint);
            let constraint = match node_semver::Range::parse(version_constraint) {
                Ok(range) => NpmConstraint::Range(range),
                Err(_)
                    if !is_semver_looking(version_constraint)
                        && (matches!(
                            declared_source,
                            Some(
                                PackageSource::Git
                                    | PackageSource::Path
                                    | PackageSource::PrivateRegistry
                            )
                        ) || is_dist_tag(version_constraint)) =>
                {
                    NpmConstraint::Unsupported
                }
                Err(_) => return Err(document.error(INVALID_RANGE)),
            };
            let declared = DeclaredConstraint {
                raw: raw.to_owned(),
                span: spans
                    .as_ref()
                    .and_then(|spans| spans.get(&(section.to_owned(), alias.clone())))
                    .cloned(),
                kind: constraint_kind(version_constraint),
                section: Some(section.to_owned()),
            };
            let locked = match (&parsed_lock, &importer) {
                (Some(lockfile), Some(importer)) => {
                    lockfile.resolve(importer, section, alias, name, registry)?
                }
                (None, None) => None,
                _ => return Err(document.error("inconsistent workspace importer")),
            };
            let mut source = match declared_source {
                Some(source) => source,
                None => match &locked {
                    Some(locked) => locked.source,
                    None => registry.source(name),
                },
            };
            if registry.source(name) == PackageSource::PrivateRegistry
                && !matches!(source, PackageSource::Git | PackageSource::Path)
            {
                source = PackageSource::PrivateRegistry;
            }
            let resolved = match (&locked, &parsed_lock) {
                (Some(locked), Some(lockfile))
                    if !matches!(source, PackageSource::Git | PackageSource::Path) =>
                {
                    if locked.name != name {
                        return Err(
                            document.error("resolved identity differs from declared identity")
                        );
                    }
                    match locked.version.as_ref() {
                        Some(version) => {
                            let parsed_version = node_semver::Version::parse(version)
                                .map_err(|error| lockfile.document.error(error))?;
                            if matches!(
                                &constraint,
                                NpmConstraint::Range(range) if range.satisfies(&parsed_version)
                            ) {
                                Some(ResolvedVersion {
                                    version: version.clone(),
                                    span: None,
                                    lockfile_path: lockfile.document.path.to_owned(),
                                })
                            } else {
                                None
                            }
                        }
                        None => None,
                    }
                }
                _ => None,
            };
            let resolution_state =
                if declared_source.is_some() || source == PackageSource::PrivateRegistry {
                    ResolutionState::UnsupportedSource
                } else if parsed_lock.is_none() {
                    ResolutionState::LockfileMissing
                } else if source != PackageSource::Registry {
                    ResolutionState::UnsupportedSource
                } else if resolved.is_some() {
                    ResolutionState::Resolved
                } else {
                    ResolutionState::Unresolved
                };
            let status = if resolution_state == ResolutionState::UnsupportedSource {
                DependencyInsightStatus::Unsupported
            } else {
                DependencyInsightStatus::Unknown
            };
            let unsupported_reason = (resolution_state == ResolutionState::UnsupportedSource
                && source == PackageSource::Unsupported
                && declared_source.is_none())
            .then_some(DependencyUnsupportedReason::RegistryNotDeclared);
            insights.push(DependencyInsight {
                identity: DependencyIdentity {
                    ecosystem: Ecosystem::Npm,
                    name: name.to_owned(),
                    alias_of,
                    source,
                    version: None,
                    manifest_path: path.to_owned(),
                    workspace_root: workspace_root.to_owned(),
                },
                declared,
                resolved,
                resolution_state,
                unsupported_reason,
                failure_reason: None,
                status,
                findings: Vec::new(),
                releases: ReleaseAvailability::default(),
                provenance: AdvisoryProvenance::default(),
            });
        }
    }
    Ok((insights, parsed_lock))
}

fn alias_identity<'a>(
    document: Document<'_>,
    alias: &'a str,
    raw: &'a str,
) -> Result<(&'a str, &'a str, Option<String>)> {
    let Some(target) = raw.strip_prefix(NPM_ALIAS_PREFIX) else { return Ok((alias, raw, None)) };
    let (name, constraint) =
        target.rsplit_once('@').ok_or_else(|| document.error(INVALID_ALIAS))?;
    validate_name(document, name)?;
    if constraint.is_empty() {
        return Err(document.error(INVALID_ALIAS));
    }
    Ok((name, constraint, Some(name.to_owned())))
}

fn validate_name(document: Document<'_>, name: &str) -> Result<()> {
    crate::input::check_name_length(name)?;
    let valid = match name.strip_prefix('@') {
        Some(scoped) => scoped
            .split_once('/')
            .is_some_and(|(scope, name)| valid_name_part(scope) && valid_name_part(name)),
        None => valid_name_part(name),
    };
    if !valid {
        return Err(document.error(INVALID_NAME));
    }
    Ok(())
}

fn valid_name_part(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(['.', '_'])
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~'))
}

fn source_from_specifier(raw: &str) -> Option<PackageSource> {
    if GIT_PREFIXES.iter().any(|prefix| raw.starts_with(prefix))
        || raw.ends_with(".git")
        || raw.contains(".git#")
    {
        Some(PackageSource::Git)
    } else if PATH_PREFIXES.iter().any(|prefix| raw.starts_with(prefix)) || raw.starts_with('/') {
        Some(PackageSource::Path)
    } else if URL_PREFIXES.iter().any(|prefix| raw.starts_with(prefix)) {
        Some(PackageSource::PrivateRegistry)
    } else if raw.contains('/') && !raw.starts_with('@') {
        Some(PackageSource::Git)
    } else if raw.contains(':') {
        Some(PackageSource::Unsupported)
    } else {
        None
    }
}

fn is_dist_tag(raw: &str) -> bool {
    raw.bytes().next().is_some_and(|byte| byte.is_ascii_alphabetic())
        && raw
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

fn is_semver_looking(raw: &str) -> bool {
    raw.bytes().next().is_some_and(|byte| {
        byte.is_ascii_digit() || matches!(byte, b'^' | b'~' | b'<' | b'>' | b'=' | b'*' | b'|')
    }) || raw
        .as_bytes()
        .get(0..2)
        .is_some_and(|prefix| prefix[0] == b'v' && prefix[1].is_ascii_digit())
}

fn exact_version(raw: &str) -> Option<String> {
    if raw.len() > MAX_DEPENDENCY_VERSION_BYTES {
        return None;
    }
    semver::Version::parse(raw).ok().map(|version| version.to_string())
}

fn constraint_kind(raw: &str) -> ConstraintKind {
    if raw.starts_with(WORKSPACE_PREFIX) {
        ConstraintKind::Workspace
    } else if source_from_specifier(raw).is_some() {
        ConstraintKind::Unparsed
    } else if exact_version(raw).is_some() {
        ConstraintKind::Exact
    } else if raw.starts_with('^') {
        ConstraintKind::Caret
    } else if raw.starts_with('~') {
        ConstraintKind::Tilde
    } else if raw.contains(['*', 'x', 'X']) {
        ConstraintKind::Wildcard
    } else {
        ConstraintKind::Unparsed
    }
}
