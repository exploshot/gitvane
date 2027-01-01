use std::collections::hash_map::Entry;
use std::collections::{BTreeSet, HashMap};
use std::ffi::OsStr;
use std::fs::FileType;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

use engine_lore::LoreLink;
use engine_lore_wire::refused;
use lore::interface::{LoreArray, LoreString};
use lore_revision::repository::is_reserved_node_name;
use lore_revision::util::path::resolves_elsewhere;
use shared_errors::{Error, LoreRefusal, Result, is_git_directory_name};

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

pub(crate) fn require_taken(root: &Path, paths: &[PathBuf], left_out: &[&str]) -> Result<()> {
    let asked = |left_out: &&&str| {
        let left_out = Path::new(left_out);
        paths.iter().any(|path| left_out == path || left_out == root.join(path))
    };
    match left_out.iter().find(asked) {
        None => Ok(()),
        Some(path) => Err(refused(LoreRefusal::PathRefused, *path)),
    }
}

pub(crate) fn require_no_link<'a>(
    root: &Path,
    paths: impl IntoIterator<Item = &'a Path>,
) -> Result<()> {
    let mut folders = Folders::new();
    paths.into_iter().try_for_each(|path| held(root, path, &mut folders).map(drop))
}

pub(crate) fn require_free<'a>(
    root: &Path,
    paths: impl IntoIterator<Item = &'a Path>,
) -> Result<()> {
    let mut folders = Folders::new();
    paths.into_iter().try_for_each(|path| {
        if held(root, path, &mut folders)?.iter().any(|(_, kind)| !kind.is_dir()) {
            return Err(refused(LoreRefusal::LocalChangeInTheWay, path.display().to_string()));
        }
        Ok(())
    })
}

pub fn require_no_git<'a>(paths: impl IntoIterator<Item = &'a Path>) -> Result<()> {
    let is_git = |part: Component<'_>| is_git_directory_name(&part.as_os_str().to_string_lossy());
    match paths.into_iter().find(|path| path.components().any(is_git)) {
        Some(path) => Err(refused(LoreRefusal::PathRefused, path.display().to_string())),
        None => Ok(()),
    }
}

pub fn require_known_links(
    before: &BTreeSet<LoreLink>,
    arriving: &BTreeSet<LoreLink>,
) -> Result<()> {
    match arriving.difference(before).next() {
        Some(link) => Err(refused(LoreRefusal::LinkedRepositoryArrives, link.path.as_str())),
        None => Ok(()),
    }
}

pub fn require_no_git_inside(root: &Path) -> Result<()> {
    let mut folders = vec![PathBuf::new()];
    while let Some(folder) = folders.pop() {
        let place = root.join(&folder);
        for entry in std::fs::read_dir(&place).map_err(|error| unread(&place, &error))? {
            let entry = entry.map_err(|error| unread(&place, &error))?;
            let path = folder.join(entry.file_name());
            require_no_git([path.as_path()])?;
            if entry.file_type().map_err(|error| unread(&entry.path(), &error))?.is_dir() {
                folders.push(path);
            }
        }
    }
    Ok(())
}

pub(crate) fn require_files(root: &Path, paths: &[PathBuf]) -> Result<()> {
    let mut folders = Folders::new();
    paths.iter().try_for_each(|path| {
        if held(root, path, &mut folders)?.iter().any(|(_, kind)| kind.is_dir()) {
            return Err(refused(LoreRefusal::Failed, format!("{path:?} is a folder")));
        }
        Ok(())
    })
}

type Held = Vec<(PathBuf, FileType)>;
type Folders = HashMap<PathBuf, HashMap<String, Held>>;

fn held(root: &Path, path: &Path, folders: &mut Folders) -> Result<Held> {
    let kind = std::fs::metadata(root).map_err(|error| unread(root, &error))?.file_type();
    let mut places = vec![(root.to_path_buf(), kind)];
    for part in path.components() {
        let mut inside = Held::new();
        for (place, _) in &places {
            inside.extend(spelled(place, part.as_os_str(), folders)?);
        }
        if inside.iter().any(|(_, kind)| kind.is_symlink()) {
            return Err(refused(LoreRefusal::LinkInPath, path.display().to_string()));
        }
        places = inside;
    }
    Ok(places)
}

fn spelled(place: &Path, name: &OsStr, folders: &mut Folders) -> Result<Held> {
    let exact = place.join(name);
    match std::fs::symlink_metadata(&exact) {
        Ok(found) => return Ok(vec![(exact, found.file_type())]),
        Err(error) if missing(&error) => {}
        Err(error) => return Err(unread(&exact, &error)),
    }
    let listed = match folders.entry(place.to_path_buf()) {
        Entry::Occupied(known) => known.into_mut(),
        Entry::Vacant(unknown) => unknown.insert(listed(place)?),
    };
    Ok(listed.get(&folded(name)).into_iter().flatten().cloned().collect())
}

fn listed(place: &Path) -> Result<HashMap<String, Held>> {
    let mut names = HashMap::<String, Held>::new();
    let entries = match std::fs::read_dir(place) {
        Ok(entries) => entries,
        Err(error) if missing(&error) => return Ok(names),
        Err(error) => return Err(unread(place, &error)),
    };
    for entry in entries {
        let entry = entry.map_err(|error| unread(place, &error))?;
        let kind = entry.file_type().map_err(|error| unread(&entry.path(), &error))?;
        names.entry(folded(&entry.file_name())).or_default().push((entry.path(), kind));
    }
    Ok(names)
}

fn folded(name: &OsStr) -> String {
    name.to_string_lossy().to_lowercase()
}

fn missing(error: &std::io::Error) -> bool {
    matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory)
}

fn unread(path: &Path, error: &std::io::Error) -> Error {
    refused(LoreRefusal::Failed, format!("{}: {error}", path.display()))
}
