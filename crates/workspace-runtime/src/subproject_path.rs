use shared_errors::{Error, Result};
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};

const PATH_OUTSIDE_REPOSITORY: &str = "path must be inside the selected repository";
const SUBPROJECT_SYMLINK_COMPONENT: &str = "subproject path contains a symlink component";
const PATH_ARGUMENT_OPERATION: &str = "subproject_path_argument";

pub fn validate_subproject_path(repository: &Path, value: &Path) -> Result<PathBuf> {
    let mut relative = PathBuf::new();
    for component in value.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !relative.pop() {
                    return Err(Error::Validation { reason: PATH_OUTSIDE_REPOSITORY.to_owned() });
                }
            }
            Component::Normal(segment) => {
                relative.push(segment);
                let candidate = repository.join(&relative);
                match candidate.symlink_metadata() {
                    Ok(metadata) if metadata.file_type().is_symlink() => {
                        return Err(Error::Validation {
                            reason: SUBPROJECT_SYMLINK_COMPONENT.to_owned(),
                        });
                    }
                    Ok(_) => {}
                    Err(error)
                        if matches!(
                            error.kind(),
                            ErrorKind::NotFound | ErrorKind::NotADirectory
                        ) => {}
                    Err(error) => {
                        return Err(Error::Repo {
                            operation: PATH_ARGUMENT_OPERATION,
                            path: Some(candidate),
                            detail: error.to_string(),
                        });
                    }
                }
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err(Error::Validation { reason: PATH_OUTSIDE_REPOSITORY.to_owned() });
            }
        }
    }
    Ok(relative)
}
