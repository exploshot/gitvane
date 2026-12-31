use std::collections::BTreeSet;

use git_engine::RevisionBlobReader;
use shared_errors::Error;
use shared_types::microvm::valid_egress_host_pattern;
use shared_types::preview::{PREVIEW_TOOLCHAIN_REGISTRIES, PreviewProposal, PreviewRejection};
use url::Url;

use crate::preview_build::dockerfile_hosts;
use crate::preview_configuration::{NODE_TOOLCHAIN, PYTHON_TOOLCHAIN, root_path};
use crate::preview_recipe::{compose_dockerfiles, parent};

const MAX_REGISTRY_FILE_BYTES: usize = 16 * 1024 * 1024;
const MAX_PYTHON_MANIFEST_BYTES: usize = 1024 * 1024;
const PYTHON_MANIFEST: &str = "pyproject.toml";
const LOCKFILE_KEYS: &[&str] = &["resolved", "tarball"];
const REGISTRY_KEYS: &[&str] = &["registry", "npmRegistryServer"];
const NODE_REGISTRY_FILES: [(&str, &[&str]); 7] = [
    ("package-lock.json", LOCKFILE_KEYS),
    ("npm-shrinkwrap.json", LOCKFILE_KEYS),
    ("yarn.lock", LOCKFILE_KEYS),
    ("pnpm-lock.yaml", LOCKFILE_KEYS),
    (".npmrc", REGISTRY_KEYS),
    (".yarnrc", REGISTRY_KEYS),
    (".yarnrc.yml", REGISTRY_KEYS),
];
const CRATE_REGISTRIES: &[&str] = &["index.crates.io", "static.crates.io"];
const PYTHON_REGISTRIES: &[&str] = &["pypi.org", "files.pythonhosted.org"];
const DEFAULT_BUILD_REGISTRIES: [(&str, &[&str]); 5] = [
    ("Cargo.lock", CRATE_REGISTRIES),
    ("requirements.txt", PYTHON_REGISTRIES),
    ("pyproject.toml", PYTHON_REGISTRIES),
    ("package.json", &["registry.npmjs.org"]),
    ("go.sum", &["proxy.golang.org", "sum.golang.org"]),
];
const KEY_VALUE_SEPARATORS: [char; 5] = ['"', '\'', ':', '=', ' '];
const COMMENT_PREFIXES: [char; 2] = ['#', ';'];
const AUTHORITY_ENDS: [char; 17] =
    ['/', '\\', '?', '#', '"', '\'', ',', '}', ' ', '\t', ';', ')', '|', '&', '<', '>', '`'];
const SECURE_URL_PREFIX: &str = "https://";
const DOCKERFILE_MARK: &str = "dockerfile";
const MAX_COMPOSE_BYTES: usize = 1024 * 1024;

pub(crate) fn add_repository_registries(
    reader: &RevisionBlobReader<'_>,
    proposal: &mut PreviewProposal,
) -> Result<(), PreviewRejection> {
    let root = &proposal.project_root;
    let mut hosts: BTreeSet<String> = proposal.egress_hosts.iter().cloned().collect();
    match proposal.toolchain.as_str() {
        NODE_TOOLCHAIN => {
            for (file, keys) in NODE_REGISTRY_FILES {
                if let Some(text) = registry_text(reader, root, file, MAX_REGISTRY_FILE_BYTES)? {
                    hosts.extend(keyed_hosts(&text, keys));
                }
            }
        }
        PYTHON_TOOLCHAIN => {
            if let Some(text) =
                registry_text(reader, root, PYTHON_MANIFEST, MAX_PYTHON_MANIFEST_BYTES)?
            {
                hosts.extend(direct_dependency_hosts(&text)?);
            }
        }
        _ => {}
    }
    let contexts: BTreeSet<&String> = proposal
        .recipe
        .iter()
        .flat_map(|recipe| &recipe.services)
        .filter(|service| !service.frontend)
        .filter_map(|service| service.build.as_ref())
        .collect();
    for context in &contexts {
        add_build_registries(reader, context, &mut hosts)?;
    }
    for path in dockerfile_paths(reader, proposal, &contexts)? {
        if let Some(text) = registry_text(reader, ".", &path, MAX_COMPOSE_BYTES)? {
            hosts.extend(dockerfile_hosts(&text).all());
        }
    }
    proposal.egress_hosts = hosts.into_iter().collect();
    proposal.validate()
}

fn dockerfile_paths(
    reader: &RevisionBlobReader<'_>,
    proposal: &PreviewProposal,
    contexts: &BTreeSet<&String>,
) -> Result<BTreeSet<String>, PreviewRejection> {
    let (mut paths, mut built, mut unused) = (BTreeSet::new(), BTreeSet::new(), BTreeSet::new());
    for file in proposal.recipe.iter().flat_map(|recipe| &recipe.files) {
        let name = match file.path.rsplit_once('/') {
            Some((_, name)) => name,
            None => &file.path,
        };
        if name.to_ascii_lowercase().contains(DOCKERFILE_MARK) {
            paths.insert(file.path.clone());
        } else if let Some(text) = registry_text(reader, ".", &file.path, MAX_COMPOSE_BYTES)? {
            for (context, dockerfile) in compose_dockerfiles(parent(&file.path), &text) {
                match contexts.contains(&context) {
                    true => built.insert(dockerfile),
                    false => unused.insert(dockerfile),
                };
            }
        }
    }
    paths.retain(|path| !unused.contains(path));
    paths.extend(built);
    Ok(paths)
}

pub(crate) fn package_registry(host: &str) -> bool {
    PREVIEW_TOOLCHAIN_REGISTRIES
        .iter()
        .chain(&DEFAULT_BUILD_REGISTRIES)
        .any(|(_, registries)| registries.contains(&host))
}

pub(crate) fn secure_hosts(text: &str) -> impl Iterator<Item = String> + '_ {
    text.match_indices(SECURE_URL_PREFIX).filter_map(|(start, _)| secure_host(&text[start..]))
}

fn add_build_registries(
    reader: &RevisionBlobReader<'_>,
    context: &str,
    hosts: &mut BTreeSet<String>,
) -> Result<(), PreviewRejection> {
    for (file, keys) in NODE_REGISTRY_FILES {
        if let Some(text) = registry_text(reader, context, file, MAX_REGISTRY_FILE_BYTES)? {
            hosts.extend(keyed_hosts(&text, keys));
        }
    }
    if let Some(text) = registry_text(reader, context, PYTHON_MANIFEST, MAX_PYTHON_MANIFEST_BYTES)?
    {
        hosts.extend(direct_dependency_hosts(&text)?);
    }
    for (file, registries) in DEFAULT_BUILD_REGISTRIES {
        let path = root_path(context, file);
        if reader.path_entry_exists(&path).map_err(|_| PreviewRejection::InvalidConfiguration)? {
            hosts.extend(registries.iter().map(|host| (*host).to_owned()));
        }
    }
    Ok(())
}

fn registry_text(
    reader: &RevisionBlobReader<'_>,
    root: &str,
    file: &str,
    max_bytes: usize,
) -> Result<Option<String>, PreviewRejection> {
    reader.read_blob_text_bounded(&root_path(root, file), max_bytes).map_err(|error| match error {
        Error::CodeIndexSkipped { .. } => PreviewRejection::ConfigurationTooLarge,
        _ => PreviewRejection::InvalidConfiguration,
    })
}

fn keyed_hosts<'text>(
    text: &'text str,
    keys: &'text [&'text str],
) -> impl Iterator<Item = String> + 'text {
    text.lines()
        .filter(|line| !line.trim_start().starts_with(COMMENT_PREFIXES))
        .flat_map(move |line| {
            keys.iter().flat_map(move |key| {
                line.match_indices(*key).map(move |(start, key)| &line[start + key.len()..])
            })
        })
        .filter_map(|rest| secure_host(rest.trim_start_matches(KEY_VALUE_SEPARATORS)))
}

fn direct_dependency_hosts(manifest: &str) -> Result<Vec<String>, PreviewRejection> {
    let manifest: toml::Value =
        toml::from_str(manifest).map_err(|_| PreviewRejection::InvalidConfiguration)?;
    Ok(manifest
        .get("project")
        .and_then(|project| project.get("dependencies"))
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(toml::Value::as_str)
        .filter_map(|dependency| secure_host(dependency.split_once('@')?.1.trim_start()))
        .collect())
}

fn secure_host(value: &str) -> Option<String> {
    let authority = value.strip_prefix(SECURE_URL_PREFIX)?.split(AUTHORITY_ENDS).next()?;
    let url = Url::parse(&format!("{SECURE_URL_PREFIX}{authority}")).ok()?;
    let host = url.host_str()?;
    (url.port().is_none() && !host.contains('*') && valid_egress_host_pattern(host))
        .then(|| host.to_owned())
}
