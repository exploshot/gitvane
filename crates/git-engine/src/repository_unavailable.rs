use std::path::Path;

use shared_types::RepositoryUnavailableReason;

const GIT_DIRECTORY: &str = ".git";
const HEAD_FILE: &str = "HEAD";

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
        Ok(metadata) if metadata.is_file() => match std::fs::File::open(git_directory) {
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
                RepositoryUnavailableReason::PermissionDenied
            }
            _ => RepositoryUnavailableReason::InvalidRepository,
        },
        Ok(_) => RepositoryUnavailableReason::InvalidRepository,
    }
}
