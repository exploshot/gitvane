use std::path::{Path, PathBuf};

use shared_errors::Error;

#[cfg(unix)]
use crate::validation::{reject_git_directory_path, validated_path};
use crate::{repository::open_repository, validation::canonical_existing_repo_path};

#[cfg(unix)]
const GIT_DIRECTORY: &str = ".git";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ExecutablePolicy {
    Allowed,
    Refused,
}

#[derive(Debug)]
pub struct VerifiedWorkdirFile {
    requested: String,
    path: PathBuf,
    handle: platform::Handle,
    executable_policy: ExecutablePolicy,
}

impl VerifiedWorkdirFile {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn reverified_path(&self) -> Result<&Path, Error> {
        platform::confirm_unchanged(&self.handle, &self.path, &self.requested)?;
        if self.executable_policy == ExecutablePolicy::Refused {
            platform::reject_executable(&self.handle, &self.path, &self.requested)?;
        }
        Ok(&self.path)
    }

    fn verified(
        requested: &str,
        path: PathBuf,
        handle: platform::Handle,
        executable_policy: ExecutablePolicy,
    ) -> Result<Self, Error> {
        let verified = Self { requested: requested.to_string(), path, handle, executable_policy };
        verified.reverified_path()?;
        Ok(verified)
    }
}

pub fn resolve_workdir_file(repo_path: &str, path: &str) -> Result<VerifiedWorkdirFile, Error> {
    verified_workdir_file(repo_path, path, ExecutablePolicy::Allowed)
}

pub fn resolve_workdir_file_for_open(
    repo_path: &str,
    path: &str,
) -> Result<VerifiedWorkdirFile, Error> {
    verified_workdir_file(repo_path, path, ExecutablePolicy::Refused)
}

#[cfg(unix)]
pub fn resolve_workdir_file_at(
    directory: &std::fs::File,
    repo_path: &Path,
    path: &str,
) -> Result<VerifiedWorkdirFile, Error> {
    verified_workdir_file_at(directory, repo_path, path, ExecutablePolicy::Allowed)
}

#[cfg(unix)]
pub fn resolve_workdir_file_for_open_at(
    directory: &std::fs::File,
    repo_path: &Path,
    path: &str,
) -> Result<VerifiedWorkdirFile, Error> {
    verified_workdir_file_at(directory, repo_path, path, ExecutablePolicy::Refused)
}

#[cfg(unix)]
fn verified_workdir_file_at(
    directory: &std::fs::File,
    repo_path: &Path,
    path: &str,
    executable_policy: ExecutablePolicy,
) -> Result<VerifiedWorkdirFile, Error> {
    let relative = validated_path(path)?;
    if relative
        .components()
        .any(|component| component.as_os_str() == std::ffi::OsStr::new(GIT_DIRECTORY))
    {
        return Err(Error::GitDirectoryAccessRefused { path: path.to_string() });
    }
    platform::confirm_directory_unchanged(directory, repo_path, path)?;
    let target = repo_path
        .canonicalize()
        .map_err(|_| Error::WorkdirFileReplaced { path: path.to_string() })?
        .join(&relative);
    let repository_path = repo_path
        .to_str()
        .ok_or_else(|| Error::RepositoryPathUnavailable { path: repo_path.to_path_buf() })?;
    let repo = open_repository(repository_path)?;
    platform::confirm_directory_unchanged(directory, repo_path, path)?;
    let handle = platform::open_verified_at(directory, &relative, path)?;
    let resolved_target =
        target.canonicalize().map_err(|_| Error::WorkdirFileReplaced { path: path.to_string() })?;
    platform::confirm_unchanged(&handle, &resolved_target, path)?;
    reject_git_directory_path(&repo, path, &resolved_target)?;
    VerifiedWorkdirFile::verified(path, target, handle, executable_policy)
}

fn verified_workdir_file(
    repo_path: &str,
    path: &str,
    executable_policy: ExecutablePolicy,
) -> Result<VerifiedWorkdirFile, Error> {
    let repo = open_repository(repo_path)?;
    let target = canonical_existing_repo_path(&repo, path)?;
    let handle = platform::open_verified(&target, path)?;
    VerifiedWorkdirFile::verified(path, target, handle, executable_policy)
}

#[cfg(unix)]
mod platform {
    use std::fs::File;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use std::path::Path;

    use rustix::fs::{Mode, OFlags, open, openat};
    use rustix::io::Errno;
    use shared_errors::Error;

    const EXECUTE_PERMISSION_MASK: u32 = 0o111;

    #[derive(Debug)]
    pub(super) struct Handle {
        file: File,
        device: u64,
        inode: u64,
    }

    pub(super) fn confirm_directory_unchanged(
        directory: &File,
        repo_path: &Path,
        requested: &str,
    ) -> Result<(), Error> {
        let replaced = || Error::WorkdirFileReplaced { path: requested.to_string() };
        let held = directory.metadata().map_err(|_| replaced())?;
        let named = std::fs::symlink_metadata(repo_path).map_err(|_| replaced())?;
        if !held.is_dir()
            || !named.is_dir()
            || held.dev() != named.dev()
            || held.ino() != named.ino()
        {
            return Err(replaced());
        }
        Ok(())
    }

    pub(super) fn open_verified(target: &Path, requested: &str) -> Result<Handle, Error> {
        let descriptor = open(
            target,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK,
            Mode::empty(),
        )
        .map_err(|error| open_failure(requested, error))?;
        let file = File::from(descriptor);
        let metadata = file.metadata().map_err(|error| unreadable(requested, &error))?;
        if !metadata.is_file() {
            return Err(Error::NonRegularFileAccessRefused { path: requested.to_string() });
        }
        Ok(Handle { file, device: metadata.dev(), inode: metadata.ino() })
    }

    pub(super) fn open_verified_at(
        directory: &File,
        relative: &Path,
        requested: &str,
    ) -> Result<Handle, Error> {
        let mut parent = directory.try_clone().map_err(|error| unreadable(requested, &error))?;
        let mut components = relative.components().peekable();
        while let Some(component) = components.next() {
            let flags = if components.peek().is_some() {
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC
            } else {
                OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK
            };
            let descriptor = openat(&parent, component.as_os_str(), flags, Mode::empty())
                .map_err(|error| open_failure(requested, error))?;
            parent = File::from(descriptor);
        }
        let metadata = parent.metadata().map_err(|error| unreadable(requested, &error))?;
        if !metadata.is_file() {
            return Err(Error::NonRegularFileAccessRefused { path: requested.to_string() });
        }
        Ok(Handle { file: parent, device: metadata.dev(), inode: metadata.ino() })
    }

    pub(super) fn confirm_unchanged(
        handle: &Handle,
        target: &Path,
        requested: &str,
    ) -> Result<(), Error> {
        let held = handle.file.metadata().map_err(|error| unreadable(requested, &error))?;
        let named = std::fs::symlink_metadata(target)
            .map_err(|_| Error::WorkdirFileReplaced { path: requested.to_string() })?;
        let unchanged = held.dev() == handle.device
            && held.ino() == handle.inode
            && named.dev() == handle.device
            && named.ino() == handle.inode;
        if !unchanged {
            return Err(Error::WorkdirFileReplaced { path: requested.to_string() });
        }
        if !held.is_file() {
            return Err(Error::NonRegularFileAccessRefused { path: requested.to_string() });
        }
        Ok(())
    }

    pub(super) fn reject_executable(
        handle: &Handle,
        _target: &Path,
        requested: &str,
    ) -> Result<(), Error> {
        let metadata = handle.file.metadata().map_err(|error| unreadable(requested, &error))?;
        if metadata.permissions().mode() & EXECUTE_PERMISSION_MASK != 0 {
            return Err(Error::ExecutableFileAccessRefused { path: requested.to_string() });
        }
        Ok(())
    }

    fn open_failure(requested: &str, error: Errno) -> Error {
        if error == Errno::LOOP || error == Errno::NOENT || error == Errno::NOTDIR {
            return Error::WorkdirFileReplaced { path: requested.to_string() };
        }
        Error::Validation {
            reason: format!("path '{requested}' cannot be opened: {}", std::io::Error::from(error)),
        }
    }

    fn unreadable(requested: &str, error: &std::io::Error) -> Error {
        Error::Repo {
            operation: "read path metadata",
            path: Some(std::path::PathBuf::from(requested)),
            detail: error.to_string(),
        }
    }
}

#[cfg(not(unix))]
mod platform {
    use std::fs::File;
    use std::path::Path;

    use shared_errors::Error;

    const EXECUTABLE_FILE_EXTENSIONS: &[&str] = &[
        "bat", "cmd", "com", "cpl", "exe", "hta", "js", "jse", "lnk", "msc", "msi", "msp", "pif",
        "ps1", "reg", "scr", "vbe", "vbs", "wsf", "wsh",
    ];

    #[derive(Debug)]
    pub(super) struct Handle {
        file: File,
    }

    pub(super) fn open_verified(target: &Path, requested: &str) -> Result<Handle, Error> {
        let named = std::fs::symlink_metadata(target)
            .map_err(|_| Error::WorkdirFileReplaced { path: requested.to_string() })?;
        if !named.is_file() {
            return Err(Error::NonRegularFileAccessRefused { path: requested.to_string() });
        }
        let file = File::open(target).map_err(|error| unreadable(requested, &error))?;
        Ok(Handle { file })
    }

    pub(super) fn confirm_unchanged(
        handle: &Handle,
        target: &Path,
        requested: &str,
    ) -> Result<(), Error> {
        let held = handle.file.metadata().map_err(|error| unreadable(requested, &error))?;
        let named = std::fs::symlink_metadata(target)
            .map_err(|_| Error::WorkdirFileReplaced { path: requested.to_string() })?;
        if !held.is_file() || !named.is_file() {
            return Err(Error::NonRegularFileAccessRefused { path: requested.to_string() });
        }
        Ok(())
    }

    pub(super) fn reject_executable(
        _handle: &Handle,
        target: &Path,
        requested: &str,
    ) -> Result<(), Error> {
        let Some(extension) = target.extension() else {
            return Ok(());
        };
        let extension = extension.to_string_lossy();
        let executable = EXECUTABLE_FILE_EXTENSIONS
            .iter()
            .any(|candidate| extension.eq_ignore_ascii_case(candidate));
        if executable {
            return Err(Error::ExecutableFileAccessRefused { path: requested.to_string() });
        }
        Ok(())
    }

    fn unreadable(requested: &str, error: &std::io::Error) -> Error {
        Error::Repo {
            operation: "read path metadata",
            path: Some(std::path::PathBuf::from(requested)),
            detail: error.to_string(),
        }
    }
}
