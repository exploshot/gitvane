use std::collections::{BTreeMap, BTreeSet};

use glob::{MatchOptions, Pattern};
use serde::Deserialize;
use shared_errors::{DependencyInsightsRejection, Error, Result};
use shared_types::dependency_insights::{
    ConstraintKind, MAX_DEPENDENCY_INSIGHTS, MAX_DEPENDENCY_NAME_BYTES, MAX_DEPENDENCY_PATH_BYTES,
    MAX_DEPENDENCY_VERSION_BYTES, PackageSource, SourceSpan,
};
use toml::{Spanned, Value};

use super::{CargoAnalysisInput, CargoDocumentParser, ParsedCargoManifest, input};

const DEPENDENCY_TABLE_COUNT: usize = 3;
const SECTION_NAMES: [&str; DEPENDENCY_TABLE_COUNT] =
    ["dependencies", "dev-dependencies", "build-dependencies"];

type Dependencies = BTreeMap<Spanned<String>, Value>;
type DependencySpans = BTreeMap<usize, std::ops::Range<usize>>;
pub(super) type WorkspaceMembers = BTreeMap<String, (String, String, BTreeSet<String>)>;

const MISSING_DEPENDENCY_SPAN: &str = "dependency has no source span";
const INVALID_DEPENDENCY: &str = "dependency must be a version string or a dependency table";
const INVALID_FIELD: &str = "dependency field has an invalid type or exceeds its limit";
const INVALID_LICENSE: &str = "package license must be a bounded string";
const INVALID_NAME: &str =
    "crate name must contain only ASCII letters, digits, hyphens or underscores";
const INHERITANCE_INVALID: &str =
    "workspace inheritance cannot override a package, version or source";
const SOURCE_CONFLICT: &str = "dependency declares incompatible sources";
const MISSING_SOURCE: &str = "dependency requires a version, git or path source";
const PUBLIC_REGISTRY: &str = "crates-io";
const DEFAULT_REQUIREMENT: &str = "*";
const INVALID_FEATURES: &str = "features must be a bounded table of string arrays";
const MISSING_INHERITED_VERSION: &str = "workspace package version cannot be resolved";

#[derive(Clone, Copy, PartialEq, Eq)]
enum SpanContext {
    Root,
    Workspace,
    Target,
    TargetSelector,
    DependencyTable,
    Other,
}

impl SpanContext {
    fn child(self, name: &str) -> Self {
        match (self, name) {
            (Self::Root, "workspace") => Self::Workspace,
            (Self::Root, "target") => Self::Target,
            (
                Self::Root | Self::Workspace | Self::TargetSelector,
                "dependencies" | "dev-dependencies" | "dev_dependencies" | "build-dependencies"
                | "build_dependencies",
            ) => Self::DependencyTable,
            (Self::Target, _) => Self::TargetSelector,
            _ => Self::Other,
        }
    }
}

#[derive(Debug, Deserialize)]
pub(super) struct Manifest {
    #[serde(skip)]
    spans: DependencySpans,
    package: Option<ManifestPackage>,
    dependencies: Option<Dependencies>,
    #[serde(rename = "dev-dependencies", alias = "dev_dependencies")]
    dev_dependencies: Option<Dependencies>,
    #[serde(rename = "build-dependencies", alias = "build_dependencies")]
    build_dependencies: Option<Dependencies>,
    workspace: Option<Workspace>,
    target: Option<BTreeMap<String, Tables>>,
    features: Option<BTreeMap<String, Vec<String>>>,
}

#[derive(Debug, Deserialize)]
struct ManifestPackage {
    name: String,
    version: Option<Value>,
    license: Option<Value>,
}

pub(super) fn package_identity<'a>(
    manifest: &'a Manifest,
    workspace_manifest: Option<&'a Manifest>,
    path: &str,
) -> Result<Option<(&'a str, Option<&'a str>)>> {
    let Some(package) = manifest.package.as_ref() else {
        return Ok(None);
    };
    let version = match package.version.as_ref() {
        Some(Value::String(version)) => Some(version.as_str()),
        Some(Value::Table(version))
            if version.get("workspace").and_then(Value::as_bool) == Some(true) =>
        {
            Some(
                workspace_manifest
                    .and_then(|manifest| manifest.workspace.as_ref())
                    .and_then(|workspace| workspace.package.as_ref())
                    .and_then(|package| package.version.as_ref())
                    .and_then(Value::as_str)
                    .ok_or_else(|| input::manifest_error(path, MISSING_INHERITED_VERSION))?,
            )
        }
        _ => None,
    };
    Ok(Some((package.name.as_str(), version)))
}

pub(super) fn package_license<'a>(
    manifest: &'a Manifest,
    workspace: Option<&'a Manifest>,
    path: &str,
) -> Result<Option<&'a str>> {
    let Some(package) = &manifest.package else { return Ok(None) };
    let value = match package.license.as_ref() {
        Some(Value::Table(value))
            if value.get("workspace").and_then(Value::as_bool) == Some(true) =>
        {
            Some(
                workspace
                    .and_then(|manifest| manifest.workspace.as_ref())
                    .and_then(|workspace| workspace.package.as_ref())
                    .and_then(|package| package.license.as_ref())
                    .ok_or_else(|| input::manifest_error(path, INVALID_FIELD))?,
            )
        }
        value => value,
    };
    match value {
        Some(Value::String(license)) if shared_types::license_within_cap(license) => {
            Ok(Some(license))
        }
        None => Ok(None),
        Some(_) => Err(input::manifest_error(path, INVALID_LICENSE)),
    }
}

#[derive(Debug, Deserialize)]
struct Tables {
    dependencies: Option<Dependencies>,
    #[serde(rename = "dev-dependencies", alias = "dev_dependencies")]
    dev_dependencies: Option<Dependencies>,
    #[serde(rename = "build-dependencies", alias = "build_dependencies")]
    build_dependencies: Option<Dependencies>,
}

#[derive(Debug, Deserialize)]
struct Workspace {
    package: Option<WorkspacePackage>,
    dependencies: Option<Dependencies>,
    members: Option<Vec<String>>,
    exclude: Option<Vec<String>>,
}

pub(super) fn workspace_member_patterns(manifest: &Manifest) -> Option<(&[String], &[String])> {
    let workspace = manifest.workspace.as_ref()?;
    let exclude = match workspace.exclude.as_deref() {
        Some(exclude) => exclude,
        None => &[],
    };
    Some((workspace.members.as_deref()?, exclude))
}

pub(super) fn workspace_members(
    root: &str,
    members: &[String],
    exclude: &[String],
    revision_documents: Option<&BTreeMap<String, Vec<u8>>>,
    parsed: &mut BTreeMap<String, ParsedCargoManifest>,
    unreadable: &mut BTreeSet<String>,
    parser: &mut impl CargoDocumentParser,
) -> Result<Option<WorkspaceMembers>> {
    let Some(documents) = revision_documents else {
        return Ok(None);
    };
    if members.len() > crate::revision::MAX_REVISION_DOCUMENTS
        || exclude.len() > crate::revision::MAX_REVISION_DOCUMENTS
    {
        return Ok(None);
    }
    let Some(patterns) =
        members.iter().map(|member| member_pattern(member)).collect::<Option<Vec<_>>>()
    else {
        return Ok(None);
    };
    let Some(excluded) =
        exclude.iter().map(|member| member_pattern(member)).collect::<Option<Vec<_>>>()
    else {
        return Ok(None);
    };
    let options = MatchOptions {
        case_sensitive: true,
        require_literal_separator: true,
        require_literal_leading_dot: false,
    };
    let mut paths = BTreeSet::new();
    for member in members {
        if !member.contains(['*', '?', '[']) {
            let path = root_manifest_path(&if root.is_empty() {
                member.to_owned()
            } else {
                format!("{root}/{member}")
            });
            if !excluded.iter().any(|pattern| pattern.matches_with(member, options)) {
                paths.insert(path);
            }
        }
    }
    for path in documents.keys() {
        let Some(directory) = path.strip_suffix("/Cargo.toml") else {
            continue;
        };
        let relative = if root.is_empty() {
            directory
        } else {
            let Some(relative) =
                directory.strip_prefix(root).and_then(|path| path.strip_prefix('/'))
            else {
                continue;
            };
            relative
        };
        if patterns.iter().any(|pattern| pattern.matches_with(relative, options))
            && !excluded.iter().any(|pattern| pattern.matches_with(relative, options))
        {
            paths.insert(path.clone());
        }
    }
    let mut identities = BTreeMap::new();
    for path in paths {
        if path.len() > MAX_DEPENDENCY_PATH_BYTES {
            return Ok(None);
        }
        if unreadable.contains(&path) {
            return Ok(None);
        }
        if !parsed.contains_key(&path) {
            let Some(bytes) = documents.get(&path) else {
                return Ok(None);
            };
            let text = match std::str::from_utf8(bytes) {
                Ok(text) => text,
                Err(_) => {
                    unreadable.insert(path);
                    return Ok(None);
                }
            };
            let manifest = match parser.parse_manifest(text, &path) {
                Ok(manifest) => manifest,
                Err(_) => {
                    unreadable.insert(path);
                    return Ok(None);
                }
            };
            parsed.insert(path.clone(), manifest);
        }
        let Some(member) = parsed.get(&path).map(|document| &document.0) else {
            return Ok(None);
        };
        let workspace = parsed.get(&root_manifest_path(root)).map(|document| &document.0);
        let Some((name, Some(version))) = package_identity(member, workspace, &path)? else {
            return Ok(None);
        };
        let mut inherited = BTreeSet::new();
        for dependencies in
            [&member.dependencies, &member.dev_dependencies, &member.build_dependencies]
                .into_iter()
                .flatten()
        {
            for (key, value) in dependencies {
                if inheritance(value, &path)? {
                    inherited.insert(key.get_ref().clone());
                }
            }
        }
        if let Some(targets) = &member.target {
            for tables in targets.values() {
                for dependencies in
                    [&tables.dependencies, &tables.dev_dependencies, &tables.build_dependencies]
                        .into_iter()
                        .flatten()
                {
                    for (key, value) in dependencies {
                        if inheritance(value, &path)? {
                            inherited.insert(key.get_ref().clone());
                        }
                    }
                }
            }
        }
        identities.insert(path, (name.to_owned(), version.to_owned(), inherited));
    }
    Ok(Some(identities))
}

fn member_pattern(value: &str) -> Option<Pattern> {
    if value.is_empty()
        || value.len() > MAX_DEPENDENCY_PATH_BYTES
        || value.split('/').any(|part| part.is_empty() || part == "." || part == "..")
        || value.contains(['\\', ':'])
        || value.chars().any(char::is_control)
    {
        return None;
    }
    Pattern::new(value).ok()
}

#[derive(Debug, Deserialize)]
struct WorkspacePackage {
    version: Option<Value>,
    license: Option<Value>,
}

pub(super) struct Declaration {
    pub alias: String,
    pub name: String,
    pub alias_of: Option<String>,
    pub package_source: PackageSource,
    pub requirement: String,
    pub kind: ConstraintKind,
    pub span: SourceSpan,
    pub section: String,
}

pub(super) fn parse(
    input: &CargoAnalysisInput<'_>,
    documents: &mut BTreeMap<String, ParsedCargoManifest>,
    parser: &mut impl CargoDocumentParser,
) -> Result<Vec<Declaration>> {
    if !documents.contains_key(input.manifest_path) {
        let manifest = parser.parse_manifest(input.manifest_text, input.manifest_path)?;
        documents.insert(input.manifest_path.to_owned(), manifest);
    }
    let root_path = root_manifest_path(input.workspace_root);
    let is_root_manifest = input.manifest_path == root_path;
    if let Some(text) = input
        .workspace_manifest
        .filter(|_| !is_root_manifest && !documents.contains_key(&root_path))
    {
        let root = parser.parse_manifest(text, &root_path)?;
        documents.insert(root_path.clone(), root);
    }
    let manifest = &documents
        .get(input.manifest_path)
        .ok_or_else(|| input::manifest_error(input.manifest_path, INVALID_DEPENDENCY))?
        .0;
    let root =
        if is_root_manifest { None } else { documents.get(&root_path).map(|value| &value.0) };
    let workspace = match root {
        Some(root) => root.workspace.as_ref(),
        None if is_root_manifest => manifest.workspace.as_ref(),
        None => None,
    };
    let mut declarations = Vec::new();
    let source_map = input::SourceMap::new(input.manifest_text);
    append_tables(
        "",
        [&manifest.dependencies, &manifest.dev_dependencies, &manifest.build_dependencies],
        workspace,
        input,
        &source_map,
        &manifest.spans,
        &mut declarations,
    )?;
    if is_root_manifest && let Some(workspace) = manifest.workspace.as_ref() {
        append_tables(
            "workspace.",
            [&workspace.dependencies, &None, &None],
            None,
            input,
            &source_map,
            &manifest.spans,
            &mut declarations,
        )?;
    }
    if let Some(targets) = &manifest.target {
        for (selector, tables) in targets {
            append_tables(
                &format!("target.{selector}."),
                [&tables.dependencies, &tables.dev_dependencies, &tables.build_dependencies],
                workspace,
                input,
                &source_map,
                &manifest.spans,
                &mut declarations,
            )?;
        }
    }
    Ok(declarations)
}

pub(super) fn root_manifest_path(root: &str) -> String {
    if root.is_empty() { "Cargo.toml".to_owned() } else { format!("{root}/Cargo.toml") }
}

pub(super) fn document(text: &str, path: &str) -> Result<Manifest> {
    input::validate_document(text).map_err(|detail| input::manifest_error(path, detail))?;
    let mut manifest: Manifest =
        toml::from_str(text).map_err(|_| input::manifest_error(path, INVALID_DEPENDENCY))?;
    if let Some(package) = &manifest.package {
        validate_name(&package.name, path)?;
    }
    let syntax = toml_edit::ImDocument::parse(text)
        .map_err(|_| input::manifest_error(path, INVALID_DEPENDENCY))?;
    let _ = collect_spans(syntax.as_item(), &mut manifest.spans, path, SpanContext::Root)?;
    if let Some(features) = &manifest.features
        && (features.len() > MAX_DEPENDENCY_INSIGHTS
            || features.iter().any(|(name, values)| {
                name.len() > MAX_DEPENDENCY_NAME_BYTES
                    || values.len() > MAX_DEPENDENCY_INSIGHTS
                    || values.iter().any(|value| value.len() > MAX_DEPENDENCY_NAME_BYTES)
            }))
    {
        return Err(input::manifest_error(path, INVALID_FEATURES));
    }
    Ok(manifest)
}

fn collect_spans(
    item: &toml_edit::Item,
    spans: &mut DependencySpans,
    path: &str,
    context: SpanContext,
) -> Result<Option<std::ops::Range<usize>>> {
    let mut range = item.span();
    if let Some(table) = item.as_table_like() {
        for (name, value) in table.iter() {
            let child = collect_spans(value, spans, path, context.child(name))?;
            let key = table
                .key(name)
                .and_then(|key| key.span())
                .ok_or_else(|| input::manifest_error(path, MISSING_DEPENDENCY_SPAN))?;
            if let Some(child) = child {
                if context == SpanContext::DependencyTable {
                    spans.insert(key.start, constraint_span(value, child.clone()));
                }
                let start = key.start.min(child.start);
                range = Some(match range {
                    Some(range) => range.start.min(start)..range.end.max(child.end),
                    None => start..child.end,
                });
            }
        }
    }
    Ok(range)
}

fn constraint_span(
    value: &toml_edit::Item,
    child: std::ops::Range<usize>,
) -> std::ops::Range<usize> {
    match value.as_table_like() {
        Some(table) => match table.get("version").and_then(toml_edit::Item::span) {
            Some(span) => span,
            None => child,
        },
        None => child,
    }
}

fn append_tables(
    prefix: &str,
    tables: [&Option<Dependencies>; DEPENDENCY_TABLE_COUNT],
    workspace: Option<&Workspace>,
    input: &CargoAnalysisInput<'_>,
    source_map: &input::SourceMap<'_>,
    spans: &DependencySpans,
    declarations: &mut Vec<Declaration>,
) -> Result<()> {
    let named = SECTION_NAMES.into_iter().zip(tables);
    for (table, dependencies) in named.filter_map(|(name, table)| Some((name, table.as_ref()?))) {
        for (key, value) in dependencies {
            let alias = key.get_ref();
            if declarations.len() >= MAX_DEPENDENCY_INSIGHTS {
                return Err(input::manifest_error(input.manifest_path, input::DEPENDENCY_LIMIT));
            }
            validate_name(alias, input.manifest_path)?;
            let inherited = inheritance(value, input.manifest_path)?;
            let resolved_value = if inherited {
                let dependencies = workspace
                    .and_then(|workspace| workspace.dependencies.as_ref())
                    .ok_or_else(|| workspace_error(input.manifest_path))?;
                let resolved =
                    dependencies.get(key).ok_or_else(|| workspace_error(input.manifest_path))?;
                if resolved.as_table().is_some_and(|table| {
                    table.get("optional").and_then(Value::as_bool) == Some(true)
                }) || inheritance(resolved, input.manifest_path)?
                {
                    return Err(input::manifest_error(input.manifest_path, INHERITANCE_INVALID));
                }
                resolved
            } else {
                value
            };
            let range = spans.get(&key.span().start).ok_or_else(|| {
                input::manifest_error(input.manifest_path, MISSING_DEPENDENCY_SPAN)
            })?;
            let span = source_map
                .span(range.clone())
                .map_err(|detail| input::manifest_error(input.manifest_path, detail))?;
            let mut declaration = dependency(alias, resolved_value, input.manifest_path, span)?;
            if inherited {
                declaration.kind = ConstraintKind::Inherited;
            }
            declaration.section = format!("{prefix}{table}");
            declarations.push(declaration);
        }
    }
    Ok(())
}

fn workspace_error(path: &str) -> Error {
    Error::DependencyInsights {
        reason: DependencyInsightsRejection::WorkspaceRootNotResolvable {
            manifest: path.to_owned(),
        },
    }
}

fn inheritance(value: &Value, path: &str) -> Result<bool> {
    let Value::Table(table) = value else {
        return Ok(false);
    };
    validate_options(table, path)?;
    match table.get("workspace") {
        None => Ok(false),
        Some(Value::Boolean(true)) => {
            if [
                "version",
                "package",
                "git",
                "path",
                "registry",
                "registry-index",
                "branch",
                "tag",
                "rev",
            ]
            .iter()
            .any(|key| table.contains_key(*key))
            {
                return Err(input::manifest_error(path, INHERITANCE_INVALID));
            }
            Ok(true)
        }
        Some(_) => Err(input::manifest_error(path, INHERITANCE_INVALID)),
    }
}

fn dependency(alias: &str, value: &Value, path: &str, span: SourceSpan) -> Result<Declaration> {
    let (name, requirement, package_source) = match value {
        Value::String(version) => (alias.to_owned(), version.to_owned(), PackageSource::Registry),
        Value::Table(table) => {
            validate_options(table, path)?;
            let name = match string(table, "package", MAX_DEPENDENCY_NAME_BYTES, path)? {
                Some(name) => name.to_owned(),
                None => alias.to_owned(),
            };
            let git = string(table, "git", MAX_DEPENDENCY_PATH_BYTES, path)?;
            let local = string(table, "path", MAX_DEPENDENCY_PATH_BYTES, path)?;
            let registry = string(table, "registry", MAX_DEPENDENCY_PATH_BYTES, path)?;
            let registry_index = string(table, "registry-index", MAX_DEPENDENCY_PATH_BYTES, path)?;
            if git.is_some() && (local.is_some() || registry.is_some() || registry_index.is_some())
            {
                return Err(input::manifest_error(path, SOURCE_CONFLICT));
            }
            let package_source = if git.is_some() {
                PackageSource::Git
            } else if local.is_some() {
                PackageSource::Path
            } else if registry_index.is_some()
                || registry.is_some_and(|name| name != PUBLIC_REGISTRY)
            {
                PackageSource::PrivateRegistry
            } else {
                PackageSource::Registry
            };
            let requirement = match string(table, "version", MAX_DEPENDENCY_VERSION_BYTES, path)? {
                Some(version) => version.to_owned(),
                None if git.is_some() || local.is_some() => String::new(),
                None => return Err(input::manifest_error(path, MISSING_SOURCE)),
            };
            (name, requirement, package_source)
        }
        _ => return Err(input::manifest_error(path, INVALID_DEPENDENCY)),
    };
    validate_name(&name, path)?;
    if requirement.len() > MAX_DEPENDENCY_VERSION_BYTES {
        return Err(input::manifest_error(path, INVALID_FIELD));
    }
    let kind = if requirement.is_empty() && package_source != PackageSource::Registry {
        ConstraintKind::Unparsed
    } else {
        semver::VersionReq::parse(&requirement)
            .map_err(|_| input::manifest_error(path, INVALID_FIELD))?;
        constraint_kind(&requirement)
    };
    let alias_of = if alias == name { None } else { Some(name.clone()) };
    Ok(Declaration {
        alias: alias.to_owned(),
        name,
        alias_of,
        package_source,
        requirement,
        kind,
        span,
        section: String::new(),
    })
}

fn constraint_kind(requirement: &str) -> ConstraintKind {
    let requirement = requirement.trim();
    if requirement.contains(',') {
        ConstraintKind::Range
    } else if requirement.starts_with('=') {
        ConstraintKind::Exact
    } else if requirement.starts_with('~') {
        ConstraintKind::Tilde
    } else if requirement == DEFAULT_REQUIREMENT || requirement.contains(['*', 'x', 'X']) {
        ConstraintKind::Wildcard
    } else if requirement.starts_with(['<', '>']) {
        ConstraintKind::Range
    } else {
        ConstraintKind::Caret
    }
}

pub(super) fn validate_name(name: &str, path: &str) -> Result<()> {
    crate::input::check_name_length(name)?;
    if name.is_empty()
        || !name.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(input::manifest_error(path, INVALID_NAME));
    }
    Ok(())
}

fn string<'a>(
    table: &'a toml::Table,
    key: &str,
    limit: usize,
    path: &str,
) -> Result<Option<&'a str>> {
    match table.get(key) {
        None => Ok(None),
        Some(Value::String(value))
            if !value.is_empty()
                && value.len() <= limit
                && !value.chars().any(char::is_control) =>
        {
            Ok(Some(value))
        }
        Some(_) => Err(input::manifest_error(path, INVALID_FIELD)),
    }
}

fn validate_options(table: &toml::Table, path: &str) -> Result<()> {
    for key in ["optional", "default-features", "default_features"] {
        if table.get(key).is_some_and(|value| !value.is_bool()) {
            return Err(input::manifest_error(path, INVALID_FIELD));
        }
    }
    for key in ["branch", "tag", "rev"] {
        string(table, key, MAX_DEPENDENCY_VERSION_BYTES, path)?;
        if table.contains_key(key) && !table.contains_key("git") {
            return Err(input::manifest_error(path, SOURCE_CONFLICT));
        }
    }
    if let Some(features) = table.get("features") {
        let features =
            features.as_array().ok_or_else(|| input::manifest_error(path, INVALID_FEATURES))?;
        if features.len() > MAX_DEPENDENCY_INSIGHTS
            || features.iter().any(|feature| match feature.as_str() {
                Some(feature) => feature.is_empty() || feature.len() > MAX_DEPENDENCY_NAME_BYTES,
                None => true,
            })
        {
            return Err(input::manifest_error(path, INVALID_FEATURES));
        }
    }
    Ok(())
}

pub(super) fn cached_has_workspace(
    text: &str,
    path: &str,
    documents: &mut BTreeMap<String, ParsedCargoManifest>,
    parser: &mut impl CargoDocumentParser,
) -> Result<bool> {
    if !documents.contains_key(path) {
        documents.insert(path.to_owned(), parser.parse_manifest(text, path)?);
    }
    let manifest =
        documents.get(path).ok_or_else(|| input::manifest_error(path, INVALID_DEPENDENCY))?;
    Ok(manifest.0.workspace.is_some())
}
