use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use engine_lore_wire::refused;
use lore::interface::{LoreArray, LoreString};
use shared_errors::{LoreRefusal, Result};

pub(crate) fn named(root: &Path, paths: &[PathBuf]) -> Result<LoreArray<LoreString>> {
    let paths = paths.iter().map(|path| inside(root, path)).collect::<Result<Vec<_>>>()?;
    Ok(LoreArray::from_vec(paths))
}

fn inside(root: &Path, path: &Path) -> Result<LoreString> {
    let plain = path.components().all(|part| matches!(part, Component::Normal(_)));
    if plain && path.to_str().is_some() {
        let whole = path.as_os_str().is_empty();
        return Ok(if whole { root.into() } else { root.join(path).into() });
    }
    Err(refused(LoreRefusal::Failed, format!("{path:?} is not a path inside the repository")))
}

pub(crate) fn require_no_link<'a>(
    root: &Path,
    paths: impl IntoIterator<Item = &'a Path>,
) -> Result<()> {
    paths.into_iter().try_for_each(|path| {
        if leads_through_link(root, path)? {
            return Err(refused(LoreRefusal::LinkInPath, path.display().to_string()));
        }
        Ok(())
    })
}

fn leads_through_link(root: &Path, path: &Path) -> Result<bool> {
    let mut at = root.to_path_buf();
    for part in path.components() {
        at.push(part);
        match std::fs::symlink_metadata(&at) {
            Ok(found) if found.file_type().is_symlink() => return Ok(true),
            Ok(_) => {}
            Err(error)
                if matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) =>
            {
                return Ok(false);
            }
            Err(error) => {
                return Err(refused(LoreRefusal::Failed, format!("{}: {error}", at.display())));
            }
        }
    }
    Ok(false)
}
