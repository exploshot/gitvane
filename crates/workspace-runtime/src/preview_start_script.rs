use git_engine::{RevisionBlobReader, RevisionTreeListingTruncation};
use shared_types::preview::PreviewRejection;
use shared_types::preview_recipe::PreviewRecipeFile;

use crate::preview_recipe::{fingerprint, read};

const SCRIPT_EXTENSION: &str = ".sh";
const MAX_SCRIPT_CANDIDATES: usize = 128;
const COMPOSE_COMMAND: &str = "docker compose";
const UP_WORD: &str = "up";

fn starts_compose(script: &str, compose_name: &str) -> bool {
    let code = || script.lines().map(str::trim_start).filter(|line| !line.starts_with('#'));
    code().any(|line| line.contains(COMPOSE_COMMAND))
        && code().any(|line| line.contains(compose_name))
        && code().any(|line| line.split_whitespace().any(|word| word == UP_WORD))
}

pub fn start_scripts(
    reader: &RevisionBlobReader<'_>,
    compose_file: &str,
) -> Result<Vec<PreviewRecipeFile>, PreviewRejection> {
    let compose_name = match compose_file.rsplit_once('/') {
        Some((_, name)) => name,
        None => compose_file,
    };
    let listing = reader
        .list_blob_paths_matching(&|path| path.ends_with(SCRIPT_EXTENSION), MAX_SCRIPT_CANDIDATES)
        .map_err(|_| PreviewRejection::InvalidConfiguration)?;
    if listing.truncation != RevisionTreeListingTruncation::Complete {
        return Ok(Vec::new());
    }
    let mut scripts = Vec::new();
    for path in listing.paths {
        let text = read(reader, &path)?.filter(|text| starts_compose(text, compose_name));
        scripts.extend(text.map(|text| fingerprint(&path, &text)));
    }
    scripts.sort_by_key(|script| (script.path.matches('/').count(), script.path.clone()));
    Ok(scripts)
}

pub fn start_script(
    reader: &RevisionBlobReader<'_>,
    compose_file: &str,
    kept: Option<&str>,
) -> Result<Option<PreviewRecipeFile>, PreviewRejection> {
    let scripts = start_scripts(reader, compose_file)?;
    Ok(match kept {
        Some(kept) => scripts.into_iter().find(|script| script.path == kept),
        None => match scripts.as_slice() {
            [only] => Some(only.clone()),
            _ => None,
        },
    })
}
