use std::collections::{BTreeMap, BTreeSet};
use std::fs::{Metadata, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use git2::{Index, Oid, Repository};
use shared_errors::Result;

use super::split_changes::{failed, invalid, io_error};

const MAX_RECOVERY_BYTES: u64 = 512 * 1024 * 1024;
const MAX_RECOVERY_PATHS: usize = 100_000;
const BUFFER_BYTES: usize = 64 * 1024;
const LIMIT: &str =
    "split recovery supports at most 100000 filesystem entries and 512 MiB of working content";
const CHANGED: &str = "working files changed during split capture; list blocks again";
const SPECIAL: &str = "split recovery requires regular files or symlinks";
const FILE_MODE: u32 = 0o100644;
const EXECUTABLE_MODE: u32 = 0o100755;
const LINK_MODE: u32 = 0o120000;
const EXECUTE_BITS: u32 = 0o111;

#[derive(Clone, PartialEq, Eq)]
struct Stamp {
    device: u64,
    inode: u64,
    size: u64,
    mode: u32,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl From<&Metadata> for Stamp {
    fn from(value: &Metadata) -> Self {
        Self {
            device: value.dev(),
            inode: value.ino(),
            size: value.len(),
            mode: value.mode(),
            modified: (value.mtime(), value.mtime_nsec()),
            changed: (value.ctime(), value.ctime_nsec()),
        }
    }
}

struct Image {
    stamp: Stamp,
    oid: Oid,
    mode: u32,
}

pub(super) struct WorkingTree {
    images: BTreeMap<PathBuf, Image>,
    pub tree: Oid,
}

impl WorkingTree {
    pub fn capture(repo: &Repository, checkpoint: &dyn Fn() -> Result<()>) -> Result<Self> {
        let root = crate::working_file::working_root(repo)?;
        let mut images = BTreeMap::new();
        let mut remaining = MAX_RECOVERY_BYTES;
        for (path, metadata) in paths(&root, checkpoint)? {
            checkpoint()?;
            let image = image(repo, &root, &path, &metadata, &mut remaining, checkpoint)?;
            images.insert(path, image);
        }
        let mut index = Index::new_ext(repo.object_format()).map_err(failed)?;
        for (path, image) in &images {
            index
                .add(&crate::discard::index_entry(
                    path.as_os_str().as_bytes().to_vec(),
                    image.oid,
                    image.mode,
                ))
                .map_err(failed)?;
        }
        let tree = index.write_tree_to(repo).map_err(failed)?;
        Ok(Self { images, tree })
    }

    pub fn changed_paths(
        &self,
        repo: &Repository,
        checkpoint: &dyn Fn() -> Result<()>,
    ) -> Result<Vec<String>> {
        let root = crate::working_file::working_root(repo)?;
        let current = paths(&root, checkpoint)?;
        let mut changed = BTreeSet::new();
        for (path, metadata) in &current {
            checkpoint()?;
            if self.images.get(path).is_none_or(|image| image.stamp != Stamp::from(metadata)) {
                changed.insert(path.clone());
            }
        }
        for path in self.images.keys() {
            if !current.contains_key(path) {
                changed.insert(path.clone());
            }
        }
        Ok(changed
            .iter()
            .map(|path| crate::path_identity::encode(path.as_os_str().as_bytes()))
            .collect())
    }
}

fn paths(root: &Path, checkpoint: &dyn Fn() -> Result<()>) -> Result<BTreeMap<PathBuf, Metadata>> {
    let mut pending = vec![PathBuf::new()];
    let mut paths = BTreeMap::new();
    let mut population = 0usize;
    while let Some(directory) = pending.pop() {
        checkpoint()?;
        for entry in std::fs::read_dir(root.join(&directory)).map_err(io_error)? {
            checkpoint()?;
            let entry = entry.map_err(io_error)?;
            if entry.file_name().as_bytes().eq_ignore_ascii_case(b".git") {
                continue;
            }
            population += 1;
            if population > MAX_RECOVERY_PATHS {
                return Err(invalid(LIMIT));
            }
            let path = directory.join(entry.file_name());
            let metadata = std::fs::symlink_metadata(root.join(&path)).map_err(io_error)?;
            if metadata.is_dir() {
                if !crate::discard::holds_repository(&root.join(&path))? {
                    pending.push(path);
                }
            } else {
                paths.insert(path, metadata);
            }
        }
    }
    Ok(paths)
}

fn image(
    repo: &Repository,
    root: &Path,
    relative: &Path,
    metadata: &Metadata,
    remaining: &mut u64,
    checkpoint: &dyn Fn() -> Result<()>,
) -> Result<Image> {
    let stamp = Stamp::from(metadata);
    *remaining = remaining.checked_sub(metadata.len()).ok_or_else(|| invalid(LIMIT))?;
    let encoded = crate::path_identity::encode(relative.as_os_str().as_bytes());
    let path = crate::validation::validated_diff_index_entry_path(repo, &encoded)?;
    if path != root.join(relative) {
        return Err(invalid(CHANGED));
    }
    let (oid, mode) = if metadata.is_symlink() {
        let target = std::fs::read_link(&path).map_err(io_error)?;
        (repo.blob(target.as_os_str().as_bytes()).map_err(failed)?, LINK_MODE)
    } else if metadata.is_file() {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(&path)
            .map_err(io_error)?;
        if Stamp::from(&file.metadata().map_err(io_error)?) != stamp {
            return Err(invalid(CHANGED));
        }
        let mut source = file.take(metadata.len() + 1);
        let mut writer = repo.blob_writer(None).map_err(failed)?;
        let mut buffer = [0; BUFFER_BYTES];
        let mut total = 0u64;
        loop {
            checkpoint()?;
            let size = source.read(&mut buffer).map_err(io_error)?;
            if size == 0 {
                break;
            }
            total += size as u64;
            if total > metadata.len() {
                return Err(invalid(CHANGED));
            }
            writer.write_all(&buffer[..size]).map_err(io_error)?;
        }
        if total != metadata.len() {
            return Err(invalid(CHANGED));
        }
        let mode = if metadata.mode() & EXECUTE_BITS == 0 { FILE_MODE } else { EXECUTABLE_MODE };
        (writer.commit().map_err(failed)?, mode)
    } else {
        return Err(invalid(&format!("{SPECIAL}: {}", relative.display())));
    };
    if Stamp::from(&std::fs::symlink_metadata(path).map_err(io_error)?) != stamp {
        return Err(invalid(CHANGED));
    }
    Ok(Image { stamp, oid, mode })
}
