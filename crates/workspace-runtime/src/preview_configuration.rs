use std::collections::{BTreeMap, BTreeSet};

use git_engine::{RevisionBlobReader, RevisionBlobSource, RevisionTreeListingTruncation};
use serde::{Deserialize, Serialize};
use serde_saphyr::options::{DuplicateKeyPolicy, MergeKeyPolicy};
use shared_types::preview::{
    MAX_PREVIEW_CONFIG_BYTES, PREVIEW_SCHEMA_VERSION, PreviewCapabilities, PreviewCommand,
    PreviewConfigurationDraft, PreviewConfigurationOutcome, PreviewConfigurationSource,
    PreviewExportOutcome, PreviewProposal, PreviewProposalLayer, PreviewReadiness,
    PreviewRejection, PreviewRequirement, PreviewUnavailable, resolve_preview_proposal,
    validate_preview_path,
};
use shared_types::repository_configuration::{ConfigurationScope, ResolutionContext};

const CONFIG_YAML: &str = ".gitvane/preview.yaml";
const CONFIG_YML: &str = ".gitvane/preview.yml";
const MAX_MARKER_BYTES: usize = 64 * 1024;
const MAX_YAML_DEPTH: usize = 16;
const MAX_YAML_EVENTS: usize = 2048;
const MAX_YAML_NODES: usize = 1024;
const DEFAULT_ROUTE: &str = "/";
const NODE_PORT: u16 = 3000;
const VITE_PORT: u16 = 5173;
const DJANGO_PORT: u16 = 8000;
const FLASK_PORT: u16 = 5000;
const TRUNK_PORT: u16 = 8080;
const NODE_TOOLCHAIN: &str = "node";
const PYTHON_TOOLCHAIN: &str = "python";
const RUST_TOOLCHAIN: &str = "rust";
const MARKERS: [&str; 17] = [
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
    "Trunk.toml",
    "Cargo.toml",
    "Dioxus.toml",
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
    image: Option<String>,
    toolchain: String,
    install: PreviewCommand,
    start: PreviewCommand,
    readiness: PreviewReadiness,
    capabilities: PreviewCapabilities,
    requirements: Vec<FileRequirement>,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct FileRequirement {
    name: String,
    seed_data: bool,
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
    if yaml.len() > MAX_PREVIEW_CONFIG_BYTES {
        return Err(PreviewRejection::ConfigurationTooLarge);
    }
    if yaml.contains(char::REPLACEMENT_CHARACTER) {
        return Err(PreviewRejection::InvalidConfiguration);
    }
    let options = serde_saphyr::options! {
        budget: serde_saphyr::budget! {
            max_anchors: 0,
            max_aliases: 0,
            max_depth: MAX_YAML_DEPTH,
            max_events: MAX_YAML_EVENTS,
            max_nodes: MAX_YAML_NODES,
            max_total_scalar_bytes: MAX_PREVIEW_CONFIG_BYTES,
            max_total_comment_bytes: MAX_PREVIEW_CONFIG_BYTES,
            max_reader_input_bytes: Some(MAX_PREVIEW_CONFIG_BYTES),
            max_documents: 1,
        },
        duplicate_keys: DuplicateKeyPolicy::Error,
        merge_keys: MergeKeyPolicy::Error,
        strict_booleans: true,
        no_schema: true,
        reject_unsupported_tags: true,
    };
    let file: FileConfiguration = serde_saphyr::from_str_with_options(yaml, options)
        .map_err(|_| PreviewRejection::InvalidConfiguration)?;
    if file.schema_version != PREVIEW_SCHEMA_VERSION {
        return Err(PreviewRejection::UnsupportedVersion);
    }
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
    let file = FileConfiguration {
        schema_version: PREVIEW_SCHEMA_VERSION,
        layers: vec![FileLayer {
            scope: FileScope::Repository,
            proposal: FileProposal {
                schema_version: proposal.schema_version,
                project_root: proposal.project_root.clone(),
                image: Some(proposal.image.clone()),
                toolchain: proposal.toolchain.clone(),
                install: proposal.install.clone(),
                start: proposal.start.clone(),
                readiness: proposal.readiness.clone(),
                capabilities: proposal.capabilities.clone(),
                requirements: proposal
                    .requirements
                    .iter()
                    .map(|requirement| FileRequirement {
                        name: requirement.name.clone(),
                        seed_data: requirement.seed_data,
                    })
                    .collect(),
            },
        }],
    };
    serde_saphyr::to_string(&file).map_err(|_| PreviewRejection::InvalidConfiguration)
}

fn command(executable: &str, args: &[&str]) -> PreviewCommand {
    PreviewCommand {
        executable: executable.to_owned(),
        args: args.iter().map(|value| (*value).to_owned()).collect(),
    }
}

fn root_path(root: &str, file: &str) -> String {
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

fn cargo_dependency(manifest: &toml::Value, name: &str) -> bool {
    manifest.get("dependencies").and_then(|dependencies| dependencies.get(name)).is_some()
        || manifest
            .get("workspace")
            .and_then(|workspace| workspace.get("dependencies"))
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
        let install = if manager == "npm" && has("package-lock.json") {
            command("npm", &["ci"])
        } else if manager == "npm" {
            command("npm", &["install"])
        } else {
            command("npx", &["--yes", manager, "install", "--frozen-lockfile"])
        };
        let start = if manager == "npm" {
            command("npm", &["run", script])
        } else {
            command("npx", &["--yes", manager, "run", script])
        };
        let port = if ["vite.config.ts", "vite.config.js", "svelte.config.js", "svelte.config.ts"]
            .into_iter()
            .any(has)
        {
            VITE_PORT
        } else {
            NODE_PORT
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
        if project_dependency(&manifest, "django") {
            (
                PYTHON_TOOLCHAIN,
                command("python3", &["-m", "pip", "install", "-e", "."]),
                command("python3", &["-m", "django", "runserver", "0.0.0.0:8000"]),
                DJANGO_PORT,
            )
        } else if project_dependency(&manifest, "uvicorn") {
            (
                PYTHON_TOOLCHAIN,
                command("python3", &["-m", "pip", "install", "-e", "."]),
                command("python3", &["-m", "uvicorn", "main:app", "--host", "0.0.0.0"]),
                DJANGO_PORT,
            )
        } else if project_dependency(&manifest, "flask") {
            (
                PYTHON_TOOLCHAIN,
                command("python3", &["-m", "pip", "install", "-e", "."]),
                command("python3", &["-m", "flask", "run", "--host", "0.0.0.0"]),
                FLASK_PORT,
            )
        } else {
            return Ok(None);
        }
    } else if has("Trunk.toml") {
        (
            RUST_TOOLCHAIN,
            command("cargo", &["fetch"]),
            command("cargo", &["trunk", "serve", "--address", "0.0.0.0"]),
            TRUNK_PORT,
        )
    } else if has("Dioxus.toml") {
        (
            RUST_TOOLCHAIN,
            command("cargo", &["fetch"]),
            command("cargo", &["dx", "serve", "--address", "0.0.0.0"]),
            TRUNK_PORT,
        )
    } else if has("Cargo.toml") {
        let text = marker_text(reader, root, "Cargo.toml")?
            .ok_or(PreviewRejection::InvalidConfiguration)?;
        let manifest: toml::Value =
            toml::from_str(&text).map_err(|_| PreviewRejection::InvalidConfiguration)?;
        if cargo_dependency(&manifest, "dioxus") {
            (
                RUST_TOOLCHAIN,
                command("cargo", &["fetch"]),
                command("cargo", &["dx", "serve", "--address", "0.0.0.0"]),
                TRUNK_PORT,
            )
        } else if cargo_dependency(&manifest, "leptos") {
            (
                RUST_TOOLCHAIN,
                command("cargo", &["fetch"]),
                command("cargo", &["leptos", "watch"]),
                NODE_PORT,
            )
        } else {
            return Ok(None);
        }
    } else {
        return Ok(None);
    };
    let proposal = PreviewProposal {
        schema_version: PREVIEW_SCHEMA_VERSION,
        project_root: root.to_owned(),
        image: managed_image(toolchain).ok_or(PreviewRejection::MissingImage)?,
        toolchain: toolchain.to_owned(),
        install,
        start,
        readiness: PreviewReadiness { port, route: DEFAULT_ROUTE.to_owned() },
        capabilities: PreviewCapabilities { browser: true, screenshots: true, interaction: true },
        requirements: Vec::new(),
    };
    proposal.validate()?;
    Ok(Some(proposal))
}

fn detect(
    reader: &RevisionBlobReader<'_>,
    managed_image: &dyn Fn(&str) -> Option<String>,
    context: &ResolutionContext,
) -> Result<PreviewConfigurationDraft, PreviewRejection> {
    let names = MARKERS.into_iter().map(str::to_owned).collect::<BTreeSet<_>>();
    let listing = reader
        .list_blob_paths_by_name(&names)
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
    for (root, names) in roots {
        validate_preview_path(&root)?;
        if let Some(proposal) = detect_project(reader, &root, &names, managed_image)? {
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
    Err(PreviewRejection::NoProjectDetected)
}

pub fn preview_configuration(
    repository_path: &str,
    revision: &str,
    context: &ResolutionContext,
    managed_image: &dyn Fn(&str) -> Option<String>,
    detection_only: bool,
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
            match (yaml, yml) {
                (Some(_), Some(_)) => return Err(PreviewRejection::InvalidConfiguration),
                (Some(text), None) | (None, Some(text)) => {
                    let draft = parse_preview_yaml(&text, managed_image, context)?;
                    for layer in &draft.layers {
                        if !reader
                            .directory_exists(&layer.proposal.project_root)
                            .map_err(|_| PreviewRejection::ProjectRootUnavailable)?
                        {
                            return Err(PreviewRejection::ProjectRootUnavailable);
                        }
                    }
                    return Ok(draft);
                }
                (None, None) => {}
            }
        }
        detect(&reader, managed_image, context)
    })();
    match parsed {
        Ok(draft) => PreviewConfigurationOutcome::Draft(Box::new(draft)),
        Err(PreviewRejection::ProjectRootUnavailable) => {
            PreviewConfigurationOutcome::Unavailable(PreviewUnavailable::ProjectRoot)
        }
        Err(PreviewRejection::MissingImage) => {
            PreviewConfigurationOutcome::Unavailable(PreviewUnavailable::Guest)
        }
        Err(rejection) => PreviewConfigurationOutcome::Rejected(rejection),
    }
}
