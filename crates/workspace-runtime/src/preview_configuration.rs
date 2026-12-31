use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

use git_engine::{
    ReviewDiffFileEvidence, RevisionBlobReader, RevisionBlobSource, RevisionTreeListingTruncation,
};
use serde::{Deserialize, Serialize};
use serde_saphyr::budget::{Budget, EnforcingPolicy, check_yaml_budget};
use shared_errors::Error;
use shared_types::preview::{
    MAX_PREVIEW_CONFIG_BYTES, PREVIEW_SCHEMA_VERSION, PREVIEW_TOOLCHAIN_REGISTRIES,
    PreviewCapabilities, PreviewCommand, PreviewConfigurationDraft, PreviewConfigurationEdit,
    PreviewConfigurationOutcome, PreviewConfigurationSource, PreviewExportOutcome, PreviewProposal,
    PreviewProposalLayer, PreviewReadiness, PreviewRejection, PreviewRequirement,
    PreviewUnavailable, applicable_preview_layer, resolve_preview_proposal, validate_preview_path,
};
use shared_types::repository_configuration::{ConfigurationScope, ResolutionContext};

use crate::bounded_yaml::{YamlLimits, bounded_options};
use crate::preview_guest_layers::required_layers;
use crate::preview_image_source::compose_name;
use crate::preview_recipe::{RECIPE_MARKERS, Recipes};
use crate::preview_registries::add_repository_registries;
use crate::preview_setup::PreviewSetupChoices;

const CONFIG_YAML: &str = ".gitvane/preview.yaml";
const CONFIG_YML: &str = ".gitvane/preview.yml";
const MAX_MARKER_BYTES: usize = 64 * 1024;
const MARKER_LIMIT: usize = 4096;
const MAX_MANAGER_VERSION_BYTES: usize = 64;
const DEFAULT_ROUTE: &str = "/";
const NODE_PORT: u16 = 3000;
const VITE_PORT: u16 = 5173;
const DJANGO_PORT: u16 = 8000;
const FLASK_PORT: u16 = 5000;
pub(crate) const NODE_TOOLCHAIN: &str = "node";
pub(crate) const PYTHON_TOOLCHAIN: &str = "python";
const PROJECT_MANIFESTS: [&str; 3] = ["package.json", "manage.py", "pyproject.toml"];
const MARKERS: [&str; 14] = [
    "package.json",
    "package-lock.json",
    "pnpm-lock.yaml",
    "yarn.lock",
    "vite.config.ts",
    "vite.config.js",
    "next.config.js",
    "next.config.mjs",
    "next.config.ts",
    "nuxt.config.ts",
    "svelte.config.js",
    "svelte.config.ts",
    "manage.py",
    "pyproject.toml",
];

pub fn write_preview_configuration(
    repository_path: &str,
    proposal: &PreviewProposal,
) -> PreviewExportOutcome {
    let yaml = match export_preview_yaml(proposal) {
        Ok(yaml) => yaml,
        Err(rejection) => return PreviewExportOutcome::Rejected(rejection),
    };
    match git_engine::export_preview_configuration_file(repository_path, proposal, &yaml) {
        Ok(outcome) => outcome,
        Err(_) => PreviewExportOutcome::Unavailable(PreviewUnavailable::Repository),
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct FileConfiguration {
    schema_version: u16,
    layers: Vec<FileLayer>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct FileLayer {
    scope: FileScope,
    proposal: FileProposal,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum FileScope {
    Repository,
    BranchPattern { pattern: String },
    Worktree { worktree_identity: String },
}

impl From<ConfigurationScope> for FileScope {
    fn from(value: ConfigurationScope) -> Self {
        match value {
            ConfigurationScope::Repository => Self::Repository,
            ConfigurationScope::BranchPattern { pattern } => Self::BranchPattern { pattern },
            ConfigurationScope::Worktree { worktree_identity } => {
                Self::Worktree { worktree_identity }
            }
        }
    }
}

impl From<FileScope> for ConfigurationScope {
    fn from(value: FileScope) -> Self {
        match value {
            FileScope::Repository => Self::Repository,
            FileScope::BranchPattern { pattern } => Self::BranchPattern { pattern },
            FileScope::Worktree { worktree_identity } => Self::Worktree { worktree_identity },
        }
    }
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct FileProposal {
    schema_version: u16,
    project_root: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    image: Option<String>,
    toolchain: String,
    install: PreviewCommand,
    start: PreviewCommand,
    readiness: PreviewReadiness,
    capabilities: PreviewCapabilities,
    requirements: Vec<FileRequirement>,
    #[serde(default)]
    egress_hosts: Vec<String>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct FileRequirement {
    name: String,
    seed_data: bool,
}

impl From<PreviewProposal> for FileProposal {
    fn from(proposal: PreviewProposal) -> Self {
        let requirements = proposal.requirements.into_iter();
        Self {
            schema_version: proposal.schema_version,
            project_root: proposal.project_root,
            image: Some(proposal.image),
            toolchain: proposal.toolchain,
            install: proposal.install,
            start: proposal.start,
            readiness: proposal.readiness,
            capabilities: proposal.capabilities,
            requirements: requirements
                .map(|requirement| FileRequirement {
                    name: requirement.name,
                    seed_data: requirement.seed_data,
                })
                .collect(),
            egress_hosts: proposal.egress_hosts,
        }
    }
}

fn install_hosts(toolchain: &str, named: Vec<String>) -> Vec<String> {
    PREVIEW_TOOLCHAIN_REGISTRIES
        .iter()
        .filter(|(name, _)| *name == toolchain)
        .flat_map(|(_, hosts)| hosts.iter().map(|host| (*host).to_owned()))
        .chain(named)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

fn proposal_from_file(
    proposal: FileProposal,
    managed_image: &dyn Fn(&str) -> Option<String>,
) -> Result<PreviewProposal, PreviewRejection> {
    let image = proposal
        .image
        .or_else(|| managed_image(&proposal.toolchain))
        .ok_or(PreviewRejection::MissingImage)?;
    let proposal = PreviewProposal {
        schema_version: proposal.schema_version,
        project_root: proposal.project_root,
        image,
        egress_hosts: install_hosts(&proposal.toolchain, proposal.egress_hosts),
        backend: None,
        recipe: None,
        toolchain: proposal.toolchain,
        install: proposal.install,
        start: proposal.start,
        readiness: proposal.readiness,
        capabilities: proposal.capabilities,
        requirements: proposal
            .requirements
            .into_iter()
            .map(|requirement| PreviewRequirement {
                name: requirement.name,
                seed_data: requirement.seed_data,
            })
            .collect(),
    };
    proposal.validate()?;
    Ok(proposal)
}

pub fn parse_preview_yaml(
    yaml: &str,
    managed_image: &dyn Fn(&str) -> Option<String>,
    context: &ResolutionContext,
) -> Result<PreviewConfigurationDraft, PreviewRejection> {
    draft_from_file(read_preview_yaml(yaml)?, managed_image, context)
}

fn read_preview_yaml(yaml: &str) -> Result<FileConfiguration, PreviewRejection> {
    if yaml.len() > MAX_PREVIEW_CONFIG_BYTES {
        return Err(PreviewRejection::ConfigurationTooLarge);
    }
    if yaml.contains(char::REPLACEMENT_CHARACTER) {
        return Err(PreviewRejection::InvalidConfiguration);
    }
    let file: FileConfiguration = serde_saphyr::from_str_with_options(
        yaml,
        bounded_options(YamlLimits::strict(MAX_PREVIEW_CONFIG_BYTES)),
    )
    .map_err(|_| PreviewRejection::InvalidConfiguration)?;
    if file.schema_version != PREVIEW_SCHEMA_VERSION {
        return Err(PreviewRejection::UnsupportedVersion);
    }
    Ok(file)
}

fn draft_from_file(
    file: FileConfiguration,
    managed_image: &dyn Fn(&str) -> Option<String>,
    context: &ResolutionContext,
) -> Result<PreviewConfigurationDraft, PreviewRejection> {
    let layers = file
        .layers
        .into_iter()
        .map(|layer| {
            Ok(PreviewProposalLayer {
                scope: layer.scope.into(),
                proposal: proposal_from_file(layer.proposal, managed_image)?,
            })
        })
        .collect::<Result<Vec<_>, PreviewRejection>>()?;
    let proposal = resolve_preview_proposal(&layers, context)?
        .ok_or(PreviewRejection::InvalidConfiguration)?;
    Ok(PreviewConfigurationDraft {
        source: PreviewConfigurationSource::File,
        context: context.clone(),
        layers,
        proposal,
    })
}

pub fn export_preview_yaml(proposal: &PreviewProposal) -> Result<String, PreviewRejection> {
    proposal.validate()?;
    write_preview_yaml(&FileConfiguration {
        schema_version: PREVIEW_SCHEMA_VERSION,
        layers: vec![FileLayer { scope: FileScope::Repository, proposal: proposal.clone().into() }],
    })
}

fn write_preview_yaml(file: &FileConfiguration) -> Result<String, PreviewRejection> {
    serde_saphyr::to_string(file).map_err(|_| PreviewRejection::InvalidConfiguration)
}

fn edit_preview_yaml(
    existing: Option<&str>,
    layers: Vec<PreviewProposalLayer>,
    edit: PreviewConfigurationEdit,
    managed_image: &dyn Fn(&str) -> Option<String>,
    context: &ResolutionContext,
) -> Result<(String, PreviewConfigurationDraft), PreviewRejection> {
    let mut file = match existing {
        Some(yaml) => read_preview_yaml(yaml)?,
        None => FileConfiguration {
            schema_version: PREVIEW_SCHEMA_VERSION,
            layers: layers
                .into_iter()
                .map(|layer| {
                    let mut proposal = FileProposal::from(layer.proposal);
                    if proposal.image == managed_image(&proposal.toolchain) {
                        proposal.image = None;
                    }
                    FileLayer { scope: layer.scope.into(), proposal }
                })
                .collect(),
        },
    };
    let current = draft_from_file(file.clone(), managed_image, context)?;
    let applicable = applicable_preview_layer(&current.layers, context)?
        .ok_or(PreviewRejection::InvalidConfiguration)?;
    let proposal = &mut file.layers[applicable].proposal;
    if let Some(install) = edit.install {
        proposal.install = install;
    }
    if let Some(start) = edit.start {
        proposal.start = start;
    }
    if let Some(port) = edit.port {
        proposal.readiness.port = port;
    }
    if let Some(environment) = edit.environment {
        let seeded: BTreeSet<String> = std::mem::take(&mut proposal.requirements)
            .into_iter()
            .filter(|requirement| requirement.seed_data)
            .map(|requirement| requirement.name)
            .collect();
        proposal.requirements = environment
            .into_iter()
            .map(|name| FileRequirement { seed_data: seeded.contains(&name), name })
            .collect();
    }
    let yaml = write_preview_yaml(&file)?;
    let draft = parse_preview_yaml(&yaml, managed_image, context)?;
    Ok((yaml, draft))
}

fn command(executable: &str, args: &[&str]) -> PreviewCommand {
    PreviewCommand {
        executable: executable.to_owned(),
        args: args.iter().map(|value| (*value).to_owned()).collect(),
    }
}

pub(crate) fn root_path(root: &str, file: &str) -> String {
    if root == "." { file.to_owned() } else { format!("{root}/{file}") }
}

fn project_dependency(manifest: &toml::Value, name: &str) -> bool {
    let declared = manifest
        .get("project")
        .and_then(|project| project.get("dependencies"))
        .and_then(toml::Value::as_array)
        .is_some_and(|dependencies| {
            dependencies.iter().filter_map(toml::Value::as_str).any(|dependency| {
                let lower = dependency.to_ascii_lowercase();
                lower == name
                    || lower.starts_with(&format!("{name}["))
                    || lower.starts_with(&format!("{name}="))
                    || lower.starts_with(&format!("{name}>"))
                    || lower.starts_with(&format!("{name}<"))
            })
        });
    declared
        || manifest
            .get("tool")
            .and_then(|tool| tool.get("poetry"))
            .and_then(|poetry| poetry.get("dependencies"))
            .and_then(|dependencies| dependencies.get(name))
            .is_some()
}

fn marker_text(
    reader: &RevisionBlobReader<'_>,
    root: &str,
    name: &str,
) -> Result<Option<String>, PreviewRejection> {
    let text = reader
        .read_blob_text(&root_path(root, name))
        .map_err(|_| PreviewRejection::InvalidConfiguration)?;
    if text.as_ref().is_some_and(|value| value.len() > MAX_MARKER_BYTES) {
        return Err(PreviewRejection::ConfigurationTooLarge);
    }
    if text.as_ref().is_some_and(|value| value.contains(char::REPLACEMENT_CHARACTER)) {
        return Err(PreviewRejection::InvalidConfiguration);
    }
    Ok(text)
}

fn leading_port(text: &str) -> Option<u16> {
    let value = text.trim_start_matches([' ', '=', ':']);
    let digits: String = value.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok().filter(|port| *port != 0)
}

fn script_port(script: &str) -> Option<u16> {
    ["--port", " -p "].into_iter().find_map(|flag| leading_port(script.split_once(flag)?.1))
}

fn config_port(config: &str) -> Option<u16> {
    let ports = config.lines().filter_map(|line| {
        let key = line.trim_start();
        Some((line.len() - key.len(), leading_port(key.strip_prefix("port:")?)?))
    });
    ports.min_by_key(|(indent, _)| *indent).map(|(_, port)| port)
}

fn pinned_manager(package: &serde_json::Value, manager: &str) -> String {
    let declared = package.get("packageManager").and_then(serde_json::Value::as_str);
    let version = declared.and_then(|declared| declared.strip_prefix(manager)?.strip_prefix('@'));
    let version =
        version.map(|version| version.split_once('+').map_or(version, |(plain, _)| plain));
    let exact = version.filter(|version| {
        version.len() <= MAX_MANAGER_VERSION_BYTES
            && version.starts_with(|first: char| first.is_ascii_digit())
            && version.chars().all(|part| part.is_ascii_alphanumeric() || ".-".contains(part))
    });
    match exact {
        Some(version) => format!("{manager}@{version}"),
        None => manager.to_owned(),
    }
}

fn detect_project(
    reader: &RevisionBlobReader<'_>,
    root: &str,
    names: &BTreeSet<String>,
    managed_image: &dyn Fn(&str) -> Option<String>,
) -> Result<Option<PreviewProposal>, PreviewRejection> {
    let has = |name: &str| names.contains(name);
    let (toolchain, install, start, port) = if has("package.json") {
        let text = marker_text(reader, root, "package.json")?
            .ok_or(PreviewRejection::InvalidConfiguration)?;
        let package: serde_json::Value =
            serde_json::from_str(&text).map_err(|_| PreviewRejection::InvalidConfiguration)?;
        let scripts = package
            .get("scripts")
            .and_then(serde_json::Value::as_object)
            .ok_or(PreviewRejection::InvalidConfiguration)?;
        let script = ["dev", "preview", "start"]
            .into_iter()
            .find(|name| scripts.get(*name).and_then(serde_json::Value::as_str).is_some());
        let Some(script) = script else { return Ok(None) };
        let manager = if has("pnpm-lock.yaml") {
            "pnpm"
        } else if has("yarn.lock") {
            "yarn"
        } else {
            "npm"
        };
        let pinned = pinned_manager(&package, manager);
        let install = if manager == "npm" && has("package-lock.json") {
            command("npm", &["ci"])
        } else if manager == "npm" {
            command("npm", &["install"])
        } else {
            command("npx", &["--yes", &pinned, "install", "--frozen-lockfile"])
        };
        let start = if manager == "npm" {
            command("npm", &["run", script])
        } else {
            command("npx", &["--yes", &pinned, "run", script])
        };
        let vite = ["vite.config.ts", "vite.config.js", "svelte.config.js", "svelte.config.ts"]
            .into_iter()
            .filter(|name| has(name))
            .collect::<Vec<_>>();
        let mut port =
            scripts.get(script).and_then(serde_json::Value::as_str).and_then(script_port);
        for name in &vite {
            if port.is_none() {
                port = marker_text(reader, root, name)?.as_deref().and_then(config_port);
            }
        }
        let port = match port {
            Some(port) => port,
            None if vite.is_empty() => NODE_PORT,
            None => VITE_PORT,
        };
        (NODE_TOOLCHAIN, install, start, port)
    } else if has("manage.py") {
        (
            PYTHON_TOOLCHAIN,
            command("python3", &["-m", "pip", "install", "-e", "."]),
            command("python3", &["manage.py", "runserver", "0.0.0.0:8000"]),
            DJANGO_PORT,
        )
    } else if has("pyproject.toml") {
        let text = marker_text(reader, root, "pyproject.toml")?
            .ok_or(PreviewRejection::InvalidConfiguration)?;
        let manifest: toml::Value =
            toml::from_str(&text).map_err(|_| PreviewRejection::InvalidConfiguration)?;
        let entry =
            |name: &str| matches!(reader.path_entry_exists(&root_path(root, name)), Ok(true));
        if project_dependency(&manifest, "uvicorn") && entry("main.py") {
            (
                PYTHON_TOOLCHAIN,
                command("python3", &["-m", "pip", "install", "-e", "."]),
                command("python3", &["-m", "uvicorn", "main:app", "--host", "0.0.0.0"]),
                DJANGO_PORT,
            )
        } else if project_dependency(&manifest, "flask") && (entry("app.py") || entry("wsgi.py")) {
            (
                PYTHON_TOOLCHAIN,
                command("python3", &["-m", "pip", "install", "-e", "."]),
                command("python3", &["-m", "flask", "run", "--host", "0.0.0.0"]),
                FLASK_PORT,
            )
        } else if ["django", "uvicorn", "flask"]
            .into_iter()
            .any(|name| project_dependency(&manifest, name))
        {
            return Err(PreviewRejection::UnknownStartCommand);
        } else {
            return Ok(None);
        }
    } else {
        return Ok(None);
    };
    let mut proposal = PreviewProposal {
        schema_version: PREVIEW_SCHEMA_VERSION,
        project_root: root.to_owned(),
        image: managed_image(toolchain).ok_or(PreviewRejection::MissingImage)?,
        toolchain: toolchain.to_owned(),
        install,
        start,
        readiness: PreviewReadiness { port, route: DEFAULT_ROUTE.to_owned() },
        capabilities: PreviewCapabilities { browser: true, screenshots: true, interaction: true },
        requirements: Vec::new(),
        egress_hosts: install_hosts(toolchain, Vec::new()),
        backend: None,
        recipe: None,
    };
    add_repository_registries(reader, &mut proposal)?;
    Ok(Some(proposal))
}

fn changed_paths(
    repository_path: &str,
    [base, head]: [&str; 2],
) -> shared_errors::Result<BTreeSet<Vec<u8>>> {
    let fork = match git_engine::resolve_merge_base(repository_path, base, head) {
        Ok(fork) => fork,
        Err(error) => return unranked_if_not_here(error),
    };
    let files =
        match ReviewDiffFileEvidence::tree_to_tree_changed_paths(repository_path, &fork, head) {
            Ok(files) => files,
            Err(error) => return unranked_if_not_here(error),
        };
    Ok(files.into_iter().flat_map(|file| [file.old_path, file.new_path]).flatten().collect())
}

fn unranked_if_not_here(error: Error) -> shared_errors::Result<BTreeSet<Vec<u8>>> {
    match error {
        Error::RevisionNotFound { .. }
        | Error::HistoryNotHere
        | Error::PartialCloneObjectMissing { .. }
        | Error::Git { .. } => Ok(BTreeSet::new()),
        error => Err(error),
    }
}

fn changed_counts<'roots>(
    roots: &'roots BTreeMap<String, BTreeSet<String>>,
    changed: &BTreeSet<Vec<u8>>,
) -> BTreeMap<&'roots str, usize> {
    let projects = roots
        .iter()
        .filter(|(_, names)| PROJECT_MANIFESTS.iter().any(|manifest| names.contains(*manifest)))
        .map(|(root, _)| root.as_str())
        .collect::<Vec<_>>();
    let contains = |root: &str, path: &[u8]| {
        root == "." || path.strip_prefix(root.as_bytes()).is_some_and(|rest| rest.starts_with(b"/"))
    };
    let depth = |root: &str| if root == "." { 0 } else { root.len() };
    let mut counts = BTreeMap::new();
    for path in changed {
        let nearest = projects
            .iter()
            .copied()
            .filter(|root| contains(root, path))
            .max_by_key(|root| depth(root));
        if let Some(root) = nearest {
            *counts.entry(root).or_insert(0) += 1;
        }
    }
    counts
}

fn detect(
    reader: &RevisionBlobReader<'_>,
    managed_image: &dyn Fn(&str) -> Option<String>,
    context: &ResolutionContext,
    (changed, choices): (&BTreeSet<Vec<u8>>, &PreviewSetupChoices),
) -> Result<PreviewConfigurationDraft, PreviewRejection> {
    let names =
        MARKERS.into_iter().chain(RECIPE_MARKERS).map(str::to_owned).collect::<BTreeSet<_>>();
    let listing = reader
        .list_blob_paths_matching(
            &|name| names.contains(name) || compose_name(name).is_some(),
            MARKER_LIMIT,
        )
        .map_err(|_| PreviewRejection::InvalidConfiguration)?;
    if listing.truncation != RevisionTreeListingTruncation::Complete {
        return Err(PreviewRejection::ConfigurationTooLarge);
    }
    let mut roots: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for path in listing.paths {
        let (root, name) = match path.rsplit_once('/') {
            Some((root, name)) => (root.to_owned(), name.to_owned()),
            None => (".".to_owned(), path),
        };
        roots.entry(root).or_default().insert(name);
    }
    let mut refusal = PreviewRejection::NoProjectDetected;
    let recipes = Recipes::read(reader, &roots, choices)?;
    let counts = changed_counts(&roots, changed);
    let mut candidates: Vec<_> = roots
        .iter()
        .filter(|(_, names)| MARKERS.iter().any(|marker| names.contains(*marker)))
        .collect();
    candidates.sort_by_cached_key(|(root, _)| {
        let (backend, frontend, composed) = recipes.rank(root);
        let changes = counts.get(root.as_str()).copied();
        (backend, Reverse(changes), Reverse(frontend), Reverse(composed))
    });
    for (root, names) in candidates {
        let detected = validate_preview_path(root)
            .and_then(|()| detect_project(reader, root, names, managed_image));
        if let Err(rejection) = &detected
            && refusal == PreviewRejection::NoProjectDetected
        {
            refusal = *rejection;
        }
        if let Ok(Some(proposal)) = detected {
            let proposal = recipes.apply(reader, proposal)?;
            let layers = vec![PreviewProposalLayer {
                scope: ConfigurationScope::Repository,
                proposal: proposal.clone(),
            }];
            return Ok(PreviewConfigurationDraft {
                source: PreviewConfigurationSource::Detected,
                context: context.clone(),
                layers,
                proposal,
            });
        }
    }
    Err(refusal)
}

fn file_draft(
    reader: &RevisionBlobReader<'_>,
    text: &str,
    managed_image: &dyn Fn(&str) -> Option<String>,
    context: &ResolutionContext,
) -> Result<PreviewConfigurationDraft, PreviewRejection> {
    let mut draft = parse_preview_yaml(text, managed_image, context)?;
    for layer in &draft.layers {
        if !reader
            .directory_exists(&layer.proposal.project_root)
            .map_err(|_| PreviewRejection::ProjectRootUnavailable)?
        {
            return Err(PreviewRejection::ProjectRootUnavailable);
        }
    }
    add_draft_registries(reader, &mut draft)?;
    Ok(draft)
}

fn add_draft_registries(
    reader: &RevisionBlobReader<'_>,
    draft: &mut PreviewConfigurationDraft,
) -> Result<(), PreviewRejection> {
    let applicable = applicable_preview_layer(&draft.layers, &draft.context)?
        .ok_or(PreviewRejection::InvalidConfiguration)?;
    let proposal = &mut draft.layers[applicable].proposal;
    add_repository_registries(reader, proposal)?;
    draft.proposal = proposal.clone();
    Ok(())
}

pub fn checkout_configuration(
    repository_path: &str,
    revision: &str,
    context: &ResolutionContext,
    managed_image: &dyn Fn(&str) -> Option<String>,
) -> shared_errors::Result<Option<Result<PreviewConfigurationDraft, PreviewRejection>>> {
    let source = RevisionBlobSource::open(repository_path)?;
    let reader = source.revision(revision)?;
    if reader.path_entry_exists(CONFIG_YAML)? || reader.path_entry_exists(CONFIG_YML)? {
        return Ok(None);
    }
    Ok(match git_engine::read_preview_configuration_file(repository_path) {
        Ok(text) => text.map(|text| file_draft(&reader, &text, managed_image, context)),
        Err(rejection) => Some(Err(rejection)),
    })
}

pub fn preview_configuration(
    repository_path: &str,
    revision: &str,
    context: &ResolutionContext,
    managed_image: &dyn Fn(&str) -> Option<String>,
    detection_only: bool,
    compared: Option<[&str; 2]>,
    choices: &PreviewSetupChoices,
) -> PreviewConfigurationOutcome {
    let source = match RevisionBlobSource::open(repository_path) {
        Ok(source) => source,
        Err(_) => return PreviewConfigurationOutcome::Unavailable(PreviewUnavailable::Repository),
    };
    let reader = match source.revision(revision) {
        Ok(reader) => reader,
        Err(_) => return PreviewConfigurationOutcome::Unavailable(PreviewUnavailable::Revision),
    };
    let parsed = (|| {
        if !detection_only {
            let yaml = reader
                .read_blob_text(CONFIG_YAML)
                .map_err(|_| PreviewRejection::InvalidConfiguration)?;
            let yml = reader
                .read_blob_text(CONFIG_YML)
                .map_err(|_| PreviewRejection::InvalidConfiguration)?;
            if yaml.is_none()
                && reader
                    .path_entry_exists(CONFIG_YAML)
                    .map_err(|_| PreviewRejection::InvalidConfiguration)?
                || yml.is_none()
                    && reader
                        .path_entry_exists(CONFIG_YML)
                        .map_err(|_| PreviewRejection::InvalidConfiguration)?
            {
                return Err(PreviewRejection::InvalidConfiguration);
            }
            let text = match (yaml, yml) {
                (Some(_), Some(_)) => return Err(PreviewRejection::InvalidConfiguration),
                (Some(text), None) | (None, Some(text)) => Some(text),
                (None, None) => None,
            };
            if let Some(text) = text {
                return file_draft(&reader, &text, managed_image, context);
            }
        }
        let changed = match compared {
            Some(revisions) => changed_paths(repository_path, revisions)
                .map_err(|_| PreviewRejection::InvalidConfiguration)?,
            None => BTreeSet::new(),
        };
        detect(&reader, managed_image, context, (&changed, choices))
    })();
    configuration_outcome(parsed)
}

pub(crate) fn configuration_has_comments(repository_path: &str) -> Result<bool, PreviewRejection> {
    let Some(yaml) = git_engine::read_preview_configuration_file(repository_path)? else {
        return Ok(false);
    };
    read_preview_yaml(&yaml)?;
    let report = check_yaml_budget(&yaml, Budget::default(), EnforcingPolicy::AllContent)
        .map_err(|_| PreviewRejection::InvalidConfiguration)?;
    Ok(report.total_comment_bytes > 0)
}

pub(crate) fn edit_preview_configuration(
    repository_path: &str,
    revision: &str,
    layers: Vec<PreviewProposalLayer>,
    edit: PreviewConfigurationEdit,
    managed_image: &dyn Fn(&str) -> Option<String>,
    context: &ResolutionContext,
) -> shared_errors::Result<PreviewConfigurationOutcome> {
    let edited =
        git_engine::read_preview_configuration_file(repository_path).and_then(|existing| {
            edit_preview_yaml(existing.as_deref(), layers, edit, managed_image, context)
        });
    let (yaml, mut draft) = match edited {
        Ok(edited) => edited,
        Err(rejection) => return Ok(configuration_outcome(Err(rejection))),
    };
    let source = RevisionBlobSource::open(repository_path)?;
    if let Err(rejection) = add_draft_registries(&source.revision(revision)?, &mut draft) {
        return Ok(configuration_outcome(Err(rejection)));
    }
    required_layers(&draft.proposal)?;
    let saved =
        git_engine::save_preview_configuration_file(repository_path, &draft.proposal, &yaml)?;
    Ok(match saved {
        PreviewExportOutcome::Exported => PreviewConfigurationOutcome::Draft(Box::new(draft)),
        PreviewExportOutcome::Rejected(rejection) => {
            PreviewConfigurationOutcome::Rejected(rejection)
        }
        PreviewExportOutcome::Unavailable(reason) => {
            PreviewConfigurationOutcome::Unavailable(reason)
        }
    })
}

fn configuration_outcome(
    parsed: Result<PreviewConfigurationDraft, PreviewRejection>,
) -> PreviewConfigurationOutcome {
    match parsed {
        Ok(draft) => PreviewConfigurationOutcome::Draft(Box::new(draft)),
        Err(PreviewRejection::ProjectRootUnavailable) => {
            PreviewConfigurationOutcome::Unavailable(PreviewUnavailable::ProjectRoot)
        }
        Err(PreviewRejection::MissingImage) => {
            PreviewConfigurationOutcome::Unavailable(PreviewUnavailable::GuestImage)
        }
        Err(PreviewRejection::UnknownStartCommand) => {
            PreviewConfigurationOutcome::Unavailable(PreviewUnavailable::StartCommand)
        }
        Err(rejection) => PreviewConfigurationOutcome::Rejected(rejection),
    }
}
