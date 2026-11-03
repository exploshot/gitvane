use std::ffi::OsStr;
use std::path::Path;

use git2::{Repository, RepositoryOpenFlags};
use shared_types::RepositoryUnavailableReason;

const GIT_DIRECTORY: &str = ".git";
const GIT_DIRECTORY_POINTER_PREFIX: &str = "gitdir:";
const HEAD_FILE: &str = "HEAD";

pub fn git_directory_unavailable_reason(path: &Path) -> Option<RepositoryUnavailableReason> {
    match std::fs::metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Some(RepositoryUnavailableReason::Missing);
        }
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            return Some(RepositoryUnavailableReason::PermissionDenied);
        }
        Err(_) => return Some(RepositoryUnavailableReason::InvalidRepository),
        Ok(metadata) if !metadata.is_dir() => {
            return Some(RepositoryUnavailableReason::InvalidRepository);
        }
        Ok(_) => {}
    }
    match std::fs::File::open(path.join(HEAD_FILE)) {
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            return Some(RepositoryUnavailableReason::PermissionDenied);
        }
        Err(_) => return Some(RepositoryUnavailableReason::InvalidRepository),
        Ok(_) => {}
    }
    match Repository::open_ext(
        path,
        RepositoryOpenFlags::NO_SEARCH | RepositoryOpenFlags::NO_DOTGIT,
        &[] as &[&OsStr],
    ) {
        Ok(_) => None,
        Err(_) => Some(RepositoryUnavailableReason::InvalidRepository),
    }
}

pub fn repository_unavailable_reason(path: &Path) -> RepositoryUnavailableReason {
    match std::fs::metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            RepositoryUnavailableReason::Missing
        }
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            RepositoryUnavailableReason::PermissionDenied
        }
        Err(_) => RepositoryUnavailableReason::InvalidRepository,
        Ok(_) => unavailable_inside(path),
    }
}

fn unavailable_inside(path: &Path) -> RepositoryUnavailableReason {
    let git_directory = path.join(GIT_DIRECTORY);
    match std::fs::metadata(&git_directory) {
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            RepositoryUnavailableReason::PermissionDenied
        }
        Err(_) => RepositoryUnavailableReason::InvalidRepository,
        Ok(metadata) if metadata.is_dir() => {
            match std::fs::File::open(git_directory.join(HEAD_FILE)) {
                Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
                    RepositoryUnavailableReason::PermissionDenied
                }
                _ => RepositoryUnavailableReason::InvalidRepository,
            }
        }
        Ok(metadata) if metadata.is_file() => unavailable_gitdir_file(path, &git_directory),
        Ok(_) => RepositoryUnavailableReason::InvalidRepository,
    }
}

fn unavailable_gitdir_file(worktree: &Path, git_directory: &Path) -> RepositoryUnavailableReason {
    let contents = match std::fs::read_to_string(git_directory) {
        Ok(contents) => contents,
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            return RepositoryUnavailableReason::PermissionDenied;
        }
        Err(_) => return RepositoryUnavailableReason::InvalidRepository,
    };
    let Some(target) = contents
        .lines()
        .next()
        .and_then(|line| line.strip_prefix(GIT_DIRECTORY_POINTER_PREFIX))
        .map(str::trim)
        .filter(|target| !target.is_empty())
    else {
        return RepositoryUnavailableReason::InvalidRepository;
    };
    let target = Path::new(target);
    let target = if target.is_absolute() { target.to_path_buf() } else { worktree.join(target) };
    match std::fs::metadata(&target) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            RepositoryUnavailableReason::Missing
        }
        Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
            RepositoryUnavailableReason::PermissionDenied
        }
        Err(_) => RepositoryUnavailableReason::InvalidRepository,
        Ok(metadata) if metadata.is_dir() => match std::fs::File::open(target.join(HEAD_FILE)) {
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
                RepositoryUnavailableReason::PermissionDenied
            }
            _ => RepositoryUnavailableReason::InvalidRepository,
        },
        Ok(_) => RepositoryUnavailableReason::InvalidRepository,
    }
}
