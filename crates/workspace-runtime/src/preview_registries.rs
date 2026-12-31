use std::collections::BTreeSet;

use git_engine::RevisionBlobReader;
use shared_errors::Error;
use shared_types::microvm::valid_egress_host_pattern;
use shared_types::preview::{PreviewProposal, PreviewRejection};
use url::Url;

use crate::preview_configuration::{NODE_TOOLCHAIN, PYTHON_TOOLCHAIN, root_path};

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
const KEY_VALUE_SEPARATORS: [char; 5] = ['"', '\'', ':', '=', ' '];
const COMMENT_PREFIXES: [char; 2] = ['#', ';'];
const AUTHORITY_ENDS: [char; 10] = ['/', '\\', '?', '#', '"', '\'', ',', '}', ' ', '\t'];
const SECURE_URL_PREFIX: &str = "https://";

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
    proposal.egress_hosts = hosts.into_iter().collect();
    proposal.validate()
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
