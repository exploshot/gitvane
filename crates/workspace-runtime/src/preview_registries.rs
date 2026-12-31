use std::collections::BTreeSet;

use git_engine::RevisionBlobReader;
use shared_types::microvm::valid_egress_host_pattern;
use shared_types::preview::{PreviewProposal, PreviewProposalLayer, PreviewRejection};
use url::Url;

const MAX_REGISTRY_FILE_BYTES: usize = 16 * 1024 * 1024;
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
const SECURE_URL_PREFIX: &str = "https://";

pub(crate) fn add_layer_registries(
    reader: &RevisionBlobReader<'_>,
    layers: &mut [PreviewProposalLayer],
) -> Result<(), PreviewRejection> {
    layers.iter_mut().try_for_each(|layer| add_repository_registries(reader, &mut layer.proposal))
}

pub(crate) fn add_repository_registries(
    reader: &RevisionBlobReader<'_>,
    proposal: &mut PreviewProposal,
) -> Result<(), PreviewRejection> {
    let mut hosts: BTreeSet<String> = proposal.egress_hosts.iter().cloned().collect();
    match proposal.toolchain.as_str() {
        "node" => {
            for (file, keys) in NODE_REGISTRY_FILES {
                if let Some(text) = registry_text(reader, &proposal.project_root, file)? {
                    hosts.extend(keyed_hosts(&text, keys));
                }
            }
        }
        "python" => {
            if let Some(text) = registry_text(reader, &proposal.project_root, PYTHON_MANIFEST)? {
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
) -> Result<Option<String>, PreviewRejection> {
    let path = if root == "." { file.to_owned() } else { format!("{root}/{file}") };
    reader
        .read_blob_text_bounded(&path, MAX_REGISTRY_FILE_BYTES)
        .map_err(|_| PreviewRejection::ConfigurationTooLarge)
}

fn keyed_hosts<'text>(
    text: &'text str,
    keys: &'text [&str],
) -> impl Iterator<Item = String> + 'text {
    text.lines()
        .filter(|line| !line.trim_start().starts_with(COMMENT_PREFIXES))
        .flat_map(move |line| keys.iter().flat_map(move |key| line.split(*key).skip(1)))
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
    if !value.starts_with(SECURE_URL_PREFIX) {
        return None;
    }
    let end = value.find(['"', '\'', ',', '}', ' ']);
    let url = Url::parse(match end {
        Some(end) => &value[..end],
        None => value,
    })
    .ok()?;
    let host = url.host_str()?;
    (url.port().is_none() && !host.contains('*') && valid_egress_host_pattern(host))
        .then(|| host.to_owned())
}
