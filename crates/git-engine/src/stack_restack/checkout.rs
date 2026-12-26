use crate::checkout_filters::guarded_checkout;
use std::collections::BTreeSet;
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};

use git2::Repository;
use git2::build::CheckoutBuilder;
use rustix::fs::{
    AtFlags, Dir, FileType, Mode, OFlags, mkdirat, openat, renameat, statat, unlinkat,
};
use shared_errors::Error;

use super::refs::OPERATION;
use crate::repository::{LinkedWorktreeWriteGuard, git_err};

const STAGING_PREFIX: &str = ".gitvane-stack-checkout-";
const CHECKOUT_PATH_INVALID: &str = "checkout contains an invalid path";
const CHECKOUT_WORKDIR_REQUIRED: &str = "checkout refresh requires a working repository";
const CHECKOUT_DIRECTORY_BLOCKED: &str = "checkout target directory contains untracked entries";
const CHECKOUT_DIRECTORY_MODE: Mode = Mode::RWXU.union(Mode::RWXG).union(Mode::RWXO);
const GITLINK_MODE: u32 = 0o160000;

// Entries outside the sparse cone are never staged. See NGG-4426.
pub(super) fn checkout_head(
    repository: &Repository,
    guard: &LinkedWorktreeWriteGuard,
    included: &[Vec<u8>],
) -> Result<(), Error> {
    repository
        .workdir()
        .ok_or_else(|| Error::Validation { reason: CHECKOUT_WORKDIR_REQUIRED.to_owned() })?;
    guard.verify()?;
    let checkout_path = guard.checkout_path()?;
    let staging = tempfile::Builder::new()
        .prefix(STAGING_PREFIX)
        .tempdir_in(&checkout_path)
        .map_err(|error| checkout_io(&checkout_path, error))?;
    guard.confirm_checkout_path(&checkout_path)?;
    guard.verify()?;
    let stage_pin =
        File::open(staging.path()).map_err(|error| checkout_io(staging.path(), error))?;
    let index = repository.index().map_err(|error| git_err(OPERATION, error))?;
    let rewritten = included.iter().map(Vec::as_slice).collect::<BTreeSet<_>>();
    let old_paths = index
        .iter()
        .filter(|entry| rewritten.contains(entry.path.as_slice()))
        .map(|entry| {
            let path = PathBuf::from(OsStr::from_bytes(&entry.path));
            validate_path(&path)?;
            Ok((path, entry.mode == GITLINK_MODE))
        })
        .collect::<Result<Vec<_>, Error>>()?;
    let mut builder = CheckoutBuilder::new();
    builder.force().target_dir(staging.path()).disable_pathspec_match(true);
    for path in included {
        builder.path(path.as_slice()).map_err(|error| git_err(OPERATION, error))?;
    }
    guard.verify()?;
    let checked_out = guarded_checkout(repository, None, None, &builder)?.run(|| {
        repository.checkout_head(Some(&mut builder)).map_err(|error| git_err(OPERATION, error))
    });
    guard.verify()?;
    checked_out?;

    let mut directories = Vec::new();
    let mut files = Vec::new();
    collect_staged(staging.path(), Path::new(""), &mut directories, &mut files)?;
    guard.verify()?;
    let tracked = old_paths.iter().map(|(path, _)| path.clone()).collect::<BTreeSet<_>>();
    for path in &files {
        check_directory_replacement(guard.workdir_pin(), path, &tracked)?;
    }
    guard.verify()?;
    for (path, is_gitlink) in &old_paths {
        if *is_gitlink {
            remove_empty_directory(guard.workdir_pin(), path)?;
        } else {
            remove_old_file(guard.workdir_pin(), path)?;
        }
    }
    let mut old_directories = BTreeSet::new();
    for (path, _) in &old_paths {
        for ancestor in path.ancestors().skip(1) {
            if !ancestor.as_os_str().is_empty() {
                old_directories.insert(ancestor.to_path_buf());
            }
        }
    }
    let mut old_directories = old_directories.into_iter().collect::<Vec<_>>();
    old_directories.sort_by_key(|path| std::cmp::Reverse(path.components().count()));
    for path in &old_directories {
        remove_empty_directory(guard.workdir_pin(), path)?;
    }
    for path in &directories {
        create_directory(guard.workdir_pin(), path)?;
    }
    for path in &files {
        guard.verify()?;
        let (parent, name) = checkout_parent(guard.workdir_pin(), path, true)?
            .ok_or_else(|| Error::Validation { reason: CHECKOUT_PATH_INVALID.to_owned() })?;
        renameat(&stage_pin, path, &parent, &name).map_err(|error| checkout_io(path, error))?;
    }
    guard.verify()
}

fn check_directory_replacement(
    root: &File,
    path: &Path,
    tracked: &BTreeSet<PathBuf>,
) -> Result<(), Error> {
    let Some((parent, name)) = checkout_parent(root, path, false)? else {
        return Ok(());
    };
    let info = match statat(&parent, &name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(info) => info,
        Err(rustix::io::Errno::NOENT) => return Ok(()),
        Err(error) => return Err(checkout_io(path, error)),
    };
    if FileType::from_raw_mode(info.st_mode) != FileType::Directory {
        return Ok(());
    }
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let directory = File::from(
        openat(&parent, &name, flags, Mode::empty()).map_err(|error| checkout_io(path, error))?,
    );
    check_tracked_directory(&directory, path, tracked)
}

fn check_tracked_directory(
    directory: &File,
    path: &Path,
    tracked: &BTreeSet<PathBuf>,
) -> Result<(), Error> {
    for entry in Dir::read_from(directory).map_err(|error| checkout_io(path, error))? {
        let entry = entry.map_err(|error| checkout_io(path, error))?;
        let name = entry.file_name();
        if matches!(name.to_bytes(), b"." | b"..") {
            continue;
        }
        let child = path.join(OsStr::from_bytes(name.to_bytes()));
        let info = statat(directory, name, AtFlags::SYMLINK_NOFOLLOW)
            .map_err(|error| checkout_io(&child, error))?;
        if FileType::from_raw_mode(info.st_mode) == FileType::Directory {
            let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            let nested = File::from(
                openat(directory, name, flags, Mode::empty())
                    .map_err(|error| checkout_io(&child, error))?,
            );
            check_tracked_directory(&nested, &child, tracked)?;
        } else if !tracked.contains(&child) {
            return Err(Error::Validation { reason: CHECKOUT_DIRECTORY_BLOCKED.to_owned() });
        }
    }
    Ok(())
}

fn collect_staged(
    root: &Path,
    relative: &Path,
    directories: &mut Vec<PathBuf>,
    files: &mut Vec<PathBuf>,
) -> Result<(), Error> {
    for entry in
        std::fs::read_dir(root.join(relative)).map_err(|error| checkout_io(relative, error))?
    {
        let entry = entry.map_err(|error| checkout_io(relative, error))?;
        let path = relative.join(entry.file_name());
        validate_path(&path)?;
        let kind = entry.file_type().map_err(|error| checkout_io(&path, error))?;
        if kind.is_dir() {
            directories.push(path.clone());
            collect_staged(root, &path, directories, files)?;
        } else if kind.is_file() || kind.is_symlink() {
            files.push(path);
        } else {
            return Err(Error::Validation { reason: CHECKOUT_PATH_INVALID.to_owned() });
        }
    }
    Ok(())
}

fn validate_path(path: &Path) -> Result<(), Error> {
    let valid = !path.as_os_str().is_empty()
        && path.components().all(|component| match component {
            Component::Normal(name) => !name.as_bytes().eq_ignore_ascii_case(b".git"),
            _ => false,
        });
    if !valid {
        return Err(Error::Validation { reason: CHECKOUT_PATH_INVALID.to_owned() });
    }
    Ok(())
}

fn checkout_parent(
    root: &File,
    path: &Path,
    create: bool,
) -> Result<Option<(File, OsString)>, Error> {
    validate_path(path)?;
    let mut components = path.components().peekable();
    let mut parent = root.try_clone().map_err(|error| checkout_io(path, error))?;
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    while let Some(component) = components.next() {
        let Component::Normal(name) = component else {
            return Err(Error::Validation { reason: CHECKOUT_PATH_INVALID.to_owned() });
        };
        if components.peek().is_none() {
            return Ok(Some((parent, name.to_os_string())));
        }
        parent = match openat(&parent, name, flags, Mode::empty()) {
            Ok(directory) => File::from(directory),
            Err(rustix::io::Errno::NOENT) if create => {
                mkdirat(&parent, name, CHECKOUT_DIRECTORY_MODE)
                    .map_err(|error| checkout_io(path, error))?;
                File::from(
                    openat(&parent, name, flags, Mode::empty())
                        .map_err(|error| checkout_io(path, error))?,
                )
            }
            Err(rustix::io::Errno::NOENT) => return Ok(None),
            Err(error) => return Err(checkout_io(path, error)),
        };
    }
    Err(Error::Validation { reason: CHECKOUT_PATH_INVALID.to_owned() })
}

fn remove_old_file(root: &File, path: &Path) -> Result<(), Error> {
    let Some((parent, name)) = checkout_parent(root, path, false)? else {
        return Ok(());
    };
    match unlinkat(&parent, &name, AtFlags::empty()) {
        Ok(()) | Err(rustix::io::Errno::NOENT) => Ok(()),
        Err(error) => Err(checkout_io(path, error)),
    }
}

fn remove_empty_directory(root: &File, path: &Path) -> Result<(), Error> {
    let Some((parent, name)) = checkout_parent(root, path, false)? else {
        return Ok(());
    };
    match unlinkat(&parent, &name, AtFlags::REMOVEDIR) {
        Ok(()) | Err(rustix::io::Errno::NOENT | rustix::io::Errno::NOTEMPTY) => Ok(()),
        Err(error) => Err(checkout_io(path, error)),
    }
}

fn create_directory(root: &File, path: &Path) -> Result<(), Error> {
    let (parent, name) = checkout_parent(root, path, true)?
        .ok_or_else(|| Error::Validation { reason: CHECKOUT_PATH_INVALID.to_owned() })?;
    match mkdirat(&parent, &name, CHECKOUT_DIRECTORY_MODE) {
        Ok(()) | Err(rustix::io::Errno::EXIST) => {}
        Err(error) => return Err(checkout_io(path, error)),
    }
    let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    openat(&parent, &name, flags, Mode::empty()).map_err(|error| checkout_io(path, error))?;
    Ok(())
}

fn checkout_io(path: &Path, error: impl std::fmt::Display) -> Error {
    Error::Repo { operation: OPERATION, path: Some(path.to_path_buf()), detail: error.to_string() }
}
