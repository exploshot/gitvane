use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use engine_lore_wire::refused;
use lore::interface::{LoreArray, LoreString};
use lore_revision::repository::is_reserved_node_name;
use lore_revision::util::path::resolves_elsewhere;
use shared_errors::{LoreRefusal, Result};

pub(crate) fn named(root: &Path, paths: &[PathBuf]) -> Result<LoreArray<LoreString>> {
    let paths = paths.iter().map(|path| inside(root, path)).collect::<Result<Vec<_>>>()?;
    Ok(LoreArray::from_vec(paths))
}

fn inside(root: &Path, path: &Path) -> Result<LoreString> {
    let taken = |part: Component<'_>| match part {
        Component::Normal(name) => name
            .to_str()
            .is_some_and(|name| !is_reserved_node_name(name) && !resolves_elsewhere(name)),
        _ => false,
    };
    if path.components().all(taken) {
        let whole = path.as_os_str().is_empty();
        return Ok(if whole { root.into() } else { root.join(path).into() });
    }
    Err(refused(LoreRefusal::PathRefused, path.display().to_string()))
}

pub(crate) fn require_taken(root: &Path, paths: &[PathBuf], left_out: &[String]) -> Result<()> {
    let asked = |left_out: &&String| {
        let left_out = Path::new(left_out);
        paths.iter().any(|path| left_out == path || left_out == root.join(path))
    };
    match left_out.iter().find(asked) {
        None => Ok(()),
        Some(path) => Err(refused(LoreRefusal::PathRefused, path)),
    }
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
