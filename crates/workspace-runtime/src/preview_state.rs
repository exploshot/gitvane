use engine_git::{RevisionBlobReader, RevisionTreeListingTruncation};
use sha2::{Digest, Sha256};
use shared_errors::Result;
use shared_types::preview_services::{PreviewPlanService, PreviewPlanSource};

const STATE_DIRECTORIES: [&str; 6] =
    ["migrations", "migration", "migrate", "seeds", "seed", "seeders"];
const STATE_NAME_PREFIXES: [&str; 3] = ["seed", "schema.", "requirements"];
const STATE_EXTENSIONS: [&str; 1] = [".sql"];
const DEPENDENCY_FILES: [&str; 12] = [
    "package.json",
    "package-lock.json",
    "npm-shrinkwrap.json",
    "yarn.lock",
    "pnpm-lock.yaml",
    ".npmrc",
    "pyproject.toml",
    "poetry.lock",
    "uv.lock",
    "Pipfile.lock",
    "Cargo.toml",
    "Cargo.lock",
];

fn shapes_state(path: &str, mounted: &[&str]) -> bool {
    let (directories, name) = match path.rsplit_once('/') {
        Some((directories, name)) => (directories, name),
        None => ("", path),
    };
    DEPENDENCY_FILES.contains(&name)
        || STATE_NAME_PREFIXES.iter().any(|prefix| name.starts_with(prefix))
        || STATE_EXTENSIONS.iter().any(|extension| name.ends_with(extension))
        || directories.split('/').any(|directory| STATE_DIRECTORIES.contains(&directory))
        || mounted.iter().any(|source| {
            source.is_empty()
                || *source == "."
                || path
                    .strip_prefix(source)
                    .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        })
}

pub fn preview_state_inputs(
    reader: &RevisionBlobReader<'_>,
    scope: &str,
    services: &[PreviewPlanService],
) -> Result<Option<String>> {
    let listing = reader.list_agent_setup_input_paths()?;
    if listing.truncation != RevisionTreeListingTruncation::Complete {
        return Ok(None);
    }
    let mounted: Vec<&str> = services
        .iter()
        .flat_map(|service| &service.mounts)
        .filter_map(|mount| match &mount.source {
            PreviewPlanSource::Repository(path) => Some(path.as_str()),
            _ => None,
        })
        .collect();
    let mut digest = Sha256::new();
    digest.update((scope.len() as u64).to_be_bytes());
    digest.update(scope);
    for path in listing.paths.iter().filter(|path| shapes_state(path, &mounted)) {
        let Some(oid) = reader.blob_oid(path)? else { continue };
        for part in [path, &oid] {
            digest.update((part.len() as u64).to_be_bytes());
            digest.update(part);
        }
    }
    Ok(Some(format!("{:x}", digest.finalize())))
}
