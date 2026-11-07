use serde_json::Value;
use shared_errors::Result;
use shared_types::dependency_insights::PackageSource;

use super::{
    NpmLockfile, RegistryContext, document::Document, exact_version, source_from_specifier,
};

const PACKAGE_LOCK: &str = "package-lock.json";
const SHRINKWRAP_LOCK: &str = "npm-shrinkwrap.json";
const PNPM_LOCK: &str = "pnpm-lock.yaml";
const PNPM_SUPPORTED_MAJORS: [u64; 3] = [5, 6, 9];
const NPM_SUPPORTED_MAJORS: [u64; 3] = [1, 2, 3];
const NPM_LEGACY_MAJOR: u64 = 1;
const PNPM_LEGACY_MAJOR: u64 = 5;
const UNSUPPORTED_LOCKFILE: &str = "unsupported lockfile filename or version";
const INVALID_VERSION: &str = "lockfile dependency lacks a valid exact version";
const INVALID_ENTRY: &str = "invalid lockfile dependency entry";
const PNPM_PEER_SEPARATOR: char = '(';
const PNPM_LEGACY_PEER_SEPARATOR: char = '_';
const PUBLIC_NPM_HOST: &str = "registry.npmjs.org";
const HTTPS_SCHEME: &str = "https";
const MAX_LOCKFILE_VERSION_COMPONENTS: usize = 2;
const PNPM_SETTINGS_KEY: &str = "settings";
const PNPM_IMPORTERS_KEY: &str = "importers";
const PNPM_ENV_IMPORTER_KEYS: [&str; 2] = ["configDependencies", "packageManagerDependencies"];
const NO_LOCKFILE_DOCUMENT: &str = "YAML stream holds no document";
const UNSELECTABLE_DOCUMENTS: &str =
    "multi-document lockfile needs exactly one environment and one project document";

#[derive(PartialEq, Eq)]
enum PnpmDocumentRole {
    Environment,
    Project,
}

pub(super) struct ParsedLockfile<'a> {
    pub document: Document<'a>,
    pub root: &'a str,
    value: Value,
    kind: Kind,
}

enum Kind {
    Npm(u64),
    Pnpm(u64),
}

pub(super) struct Locked {
    pub name: String,
    pub version: Option<String>,
    pub source: PackageSource,
}

impl<'a> ParsedLockfile<'a> {
    pub fn parse(input: NpmLockfile<'a>) -> Result<Self> {
        let document = Document { path: input.path, lockfile: true };
        let (root, file) = match input.path.rsplit_once('/') {
            Some((root, file)) => (root, file),
            None => ("", input.path),
        };
        let (value, pnpm) = match file {
            PACKAGE_LOCK | SHRINKWRAP_LOCK => (document.json(input.bytes)?, false),
            PNPM_LOCK => {
                (select_pnpm_document(document, document.yaml_documents(input.bytes)?)?, true)
            }
            _ => return Err(document.error(UNSUPPORTED_LOCKFILE)),
        };
        let object = document.object(&value)?;
        let version = document.required(object, "lockfileVersion")?;
        let text = match version {
            Value::String(value) => value.clone(),
            Value::Number(value) => value.to_string(),
            _ => return Err(document.error(UNSUPPORTED_LOCKFILE)),
        };
        if text.split('.').count() > MAX_LOCKFILE_VERSION_COMPONENTS
            || text
                .split('.')
                .any(|part| part.is_empty() || !part.bytes().all(|byte| byte.is_ascii_digit()))
        {
            return Err(document.error(UNSUPPORTED_LOCKFILE));
        }
        let major_text =
            text.split('.').next().ok_or_else(|| document.error(UNSUPPORTED_LOCKFILE))?;
        let major = major_text.parse::<u64>().map_err(|error| document.error(error))?;
        let kind = if pnpm && PNPM_SUPPORTED_MAJORS.contains(&major) {
            Kind::Pnpm(major)
        } else if !pnpm && NPM_SUPPORTED_MAJORS.contains(&major) && text == major.to_string() {
            Kind::Npm(major)
        } else {
            return Err(document.error(UNSUPPORTED_LOCKFILE));
        };
        let parsed = Self { document, root, value, kind };
        parsed.validate_shape()?;
        Ok(parsed)
    }

    fn validate_shape(&self) -> Result<()> {
        let object = self.document.object(&self.value)?;
        let required = match self.kind {
            Kind::Npm(NPM_LEGACY_MAJOR) => "dependencies",
            Kind::Npm(_) => "packages",
            Kind::Pnpm(PNPM_LEGACY_MAJOR) if !object.contains_key("importers") => return Ok(()),
            Kind::Pnpm(_) => "importers",
        };
        self.document.object(self.document.required(object, required)?)?;
        Ok(())
    }

    pub fn importer(&self, manifest_path: &str) -> Result<String> {
        let directory = match manifest_path.rsplit_once('/') {
            Some((directory, _)) => directory,
            None => "",
        };
        if directory == self.root {
            return Ok(String::new());
        }
        if self.root.is_empty() {
            return Ok(directory.to_owned());
        }
        directory
            .strip_prefix(self.root)
            .and_then(|suffix| suffix.strip_prefix('/'))
            .map(str::to_owned)
            .ok_or_else(|| self.document.error("manifest is outside the lockfile workspace"))
    }

    pub fn resolve(
        &self,
        importer: &str,
        section: &str,
        alias: &str,
        name: &str,
        registry: &RegistryContext,
    ) -> Result<Option<Locked>> {
        match self.kind {
            Kind::Npm(major) => self.npm(importer, alias, name, major, registry),
            Kind::Pnpm(major) => self.pnpm(importer, section, alias, name, major, registry),
        }
    }

    fn npm(
        &self,
        importer: &str,
        alias: &str,
        name: &str,
        major: u64,
        registry: &RegistryContext,
    ) -> Result<Option<Locked>> {
        let document = self.document;
        let object = document.object(&self.value)?;
        let entry = if major == NPM_LEGACY_MAJOR {
            if !importer.is_empty() {
                return Ok(None);
            }
            document.object(document.required(object, "dependencies")?)?.get(alias)
        } else {
            let packages = document.object(document.required(object, "packages")?)?;
            let mut directory = importer;
            loop {
                let key = if directory.is_empty() {
                    format!("node_modules/{alias}")
                } else {
                    format!("{directory}/node_modules/{alias}")
                };
                if let Some(entry) = packages.get(&key) {
                    break Some(entry);
                }
                if directory.is_empty() {
                    break None;
                }
                directory = match directory.rsplit_once('/') {
                    Some((parent, _)) => parent,
                    None => "",
                };
            }
        };
        let Some(entry) = entry else { return Ok(None) };
        let entry = document.object(entry)?;
        if let Some(link) = entry.get("link") {
            let link = link.as_bool().ok_or_else(|| document.error(INVALID_ENTRY))?;
            if link {
                return Ok(Some(Locked {
                    name: name.to_owned(),
                    version: None,
                    source: PackageSource::Path,
                }));
            }
        }
        let resolved = document.optional_string(entry, "resolved")?;
        let raw = document.string(document.required(entry, "version")?)?;
        let raw = match raw.strip_prefix("npm:") {
            Some(alias_spec) => {
                let (target, version) =
                    alias_spec.rsplit_once('@').ok_or_else(|| document.error(INVALID_VERSION))?;
                if target != name {
                    return Err(document.error(INVALID_ENTRY));
                }
                version
            }
            None => raw,
        };
        let source = match resolved {
            Some(resolved) => location_source(document, resolved)?,
            None => match source_from_specifier(raw) {
                Some(source) => source,
                None => registry.source(name),
            },
        };
        let actual_name = match document.optional_string(entry, "name")? {
            Some(actual) => actual,
            None => name,
        };
        if actual_name != name {
            return Err(document.error("lockfile package name disagrees with manifest alias"));
        }
        let version = if matches!(source, PackageSource::Git | PackageSource::Path) {
            None
        } else {
            Some(exact_version(raw).ok_or_else(|| document.error(INVALID_VERSION))?)
        };
        Ok(Some(Locked { name: actual_name.to_owned(), version, source }))
    }

    fn pnpm(
        &self,
        importer: &str,
        section: &str,
        alias: &str,
        name: &str,
        major: u64,
        registry: &RegistryContext,
    ) -> Result<Option<Locked>> {
        let document = self.document;
        let object = document.object(&self.value)?;
        let importer_object = match object.get("importers") {
            Some(importers) => {
                let key = if importer.is_empty() { "." } else { importer };
                let Some(value) = document.object(importers)?.get(key) else { return Ok(None) };
                document.object(value)?
            }
            None if major == PNPM_LEGACY_MAJOR && importer.is_empty() => object,
            None => return Ok(None),
        };
        let Some(dependencies) = importer_object.get(section) else { return Ok(None) };
        let Some(entry) = document.object(dependencies)?.get(alias) else { return Ok(None) };
        let raw = match entry {
            Value::String(raw) => raw.as_str(),
            Value::Object(entry) => document.string(document.required(entry, "version")?)?,
            _ => return Err(document.error(INVALID_ENTRY)),
        };
        if let Some(source) = source_from_specifier(raw).filter(|_| !raw.starts_with('/')) {
            return Ok(Some(Locked { name: name.to_owned(), version: None, source }));
        }
        let unprefixed = raw.strip_prefix('/').map_or(raw, |value| value);
        let version_with_peers = if let Some(suffix) = unprefixed.strip_prefix(&format!("{name}@"))
        {
            suffix
        } else if let Some(suffix) = unprefixed.strip_prefix(&format!("{name}/")) {
            suffix
        } else {
            unprefixed
        };
        let version_text = version_with_peers
            .split([PNPM_PEER_SEPARATOR, PNPM_LEGACY_PEER_SEPARATOR])
            .next()
            .ok_or_else(|| document.error(INVALID_VERSION))?;
        let version = exact_version(version_text).ok_or_else(|| document.error(INVALID_VERSION))?;
        let mut source = registry.source(name);
        if let Some(packages) = object.get("packages") {
            let packages = document.object(packages)?;
            let candidates = [
                format!("{name}@{raw}"),
                format!("/{name}@{raw}"),
                format!("/{name}/{raw}"),
                raw.to_owned(),
                format!("{name}@{version}"),
                format!("/{name}@{version}"),
                format!("/{name}/{version}"),
            ];
            for key in candidates {
                if let Some(package) = packages.get(&key) {
                    let package = document.object(package)?;
                    if let Some(resolution) = package.get("resolution") {
                        let resolution = document.object(resolution)?;
                        if resolution.contains_key("repo") || resolution.contains_key("commit") {
                            return Ok(Some(Locked {
                                name: name.to_owned(),
                                version: None,
                                source: PackageSource::Git,
                            }));
                        }
                        if resolution.contains_key("directory") {
                            return Ok(Some(Locked {
                                name: name.to_owned(),
                                version: None,
                                source: PackageSource::Path,
                            }));
                        }
                        if let Some(tarball) = document.optional_string(resolution, "tarball")? {
                            let observed = location_source(document, tarball)?;
                            if source != PackageSource::PrivateRegistry
                                || observed != PackageSource::Registry
                            {
                                source = observed;
                            }
                        }
                        if let Some(registry_url) =
                            document.optional_string(resolution, "registry")?
                        {
                            let observed = location_source(document, registry_url)?;
                            if observed != PackageSource::Registry {
                                source = observed;
                            }
                        }
                    }
                }
            }
        }
        Ok(Some(Locked { name: name.to_owned(), version: Some(version), source }))
    }
}

fn select_pnpm_document(document: Document<'_>, mut documents: Vec<Value>) -> Result<Value> {
    if documents.len() <= 1 {
        return documents.pop().ok_or_else(|| document.error(NO_LOCKFILE_DOCUMENT));
    }
    let mut roles = Vec::with_capacity(documents.len());
    for candidate in &documents {
        roles.push(pnpm_document_role(document, candidate)?);
    }
    let environments = roles.iter().filter(|role| **role == PnpmDocumentRole::Environment).count();
    let projects = roles.iter().filter(|role| **role == PnpmDocumentRole::Project).count();
    if environments != 1 || projects != 1 {
        return Err(document.error(UNSELECTABLE_DOCUMENTS));
    }
    let index = roles
        .iter()
        .position(|role| *role == PnpmDocumentRole::Project)
        .ok_or_else(|| document.error(UNSELECTABLE_DOCUMENTS))?;
    Ok(documents.swap_remove(index))
}

fn pnpm_document_role(document: Document<'_>, candidate: &Value) -> Result<PnpmDocumentRole> {
    let object = document.object(candidate)?;
    document.required(object, "lockfileVersion")?;
    if object.contains_key(PNPM_SETTINGS_KEY) {
        return Ok(PnpmDocumentRole::Project);
    }
    let importers = document.object(document.required(object, PNPM_IMPORTERS_KEY)?)?;
    for importer in importers.values() {
        let importer = document.object(importer)?;
        if importer.keys().any(|key| !PNPM_ENV_IMPORTER_KEYS.contains(&key.as_str())) {
            return Err(document.error(UNSELECTABLE_DOCUMENTS));
        }
    }
    Ok(PnpmDocumentRole::Environment)
}

fn location_source(document: Document<'_>, raw: &str) -> Result<PackageSource> {
    if let Some(source) = source_from_specifier(raw)
        && !raw.starts_with("https://")
        && !raw.starts_with("http://")
    {
        return Ok(source);
    }
    let url = url::Url::parse(raw).map_err(|error| document.error(error))?;
    if url.scheme() == HTTPS_SCHEME
        && url.host_str() == Some(PUBLIC_NPM_HOST)
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
    {
        Ok(PackageSource::Registry)
    } else {
        Ok(PackageSource::PrivateRegistry)
    }
}
