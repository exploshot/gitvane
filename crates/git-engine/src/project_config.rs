use std::fs;
use std::io;
use std::path::Path;

use shared_errors::Error;
use shared_types::ProjectFileWrite;

use crate::atomic_write::{publish, publish_if_matches};
use crate::repository::open_repository;
use crate::validation::validated_path;

const WRITE_PROJECT_CONFIG: &str = "write_project_config";
const WORKDIR_REQUIRED: &str = "project config needs a working directory";
const PATH_OUTSIDE_ROOT: &str = "project config path leaves the repository root";

fn failure(path: &Path, source: io::Error) -> Error {
    Error::Repo {
        operation: WRITE_PROJECT_CONFIG,
        path: Some(path.to_owned()),
        detail: source.to_string(),
    }
}

fn preimage_holds(target: &Path, preimage: Option<&str>) -> io::Result<bool> {
    match (fs::read(target), preimage) {
        (Ok(current), Some(expected)) => Ok(current == expected.as_bytes()),
        (Ok(_), None) => Ok(false),
        (Err(error), None) if error.kind() == io::ErrorKind::NotFound => Ok(true),
        (Err(error), Some(_)) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        (Err(error), _) => Err(error),
    }
}

pub fn write_project_files(repo_path: &str, files: &[ProjectFileWrite]) -> Result<usize, Error> {
    let repo = open_repository(repo_path)?;
    let workdir = repo
        .workdir()
        .ok_or_else(|| Error::Validation { reason: WORKDIR_REQUIRED.to_owned() })?
        .canonicalize()
        .map_err(|source| failure(Path::new(repo_path), source))?;
    let mut targets = Vec::with_capacity(files.len());
    for file in files {
        let target = workdir.join(validated_path(&file.path)?);
        let parent = target
            .parent()
            .ok_or_else(|| Error::Validation { reason: PATH_OUTSIDE_ROOT.to_owned() })?;
        fs::create_dir_all(parent).map_err(|source| failure(parent, source))?;
        let resolved = parent.canonicalize().map_err(|source| failure(parent, source))?;
        if !resolved.starts_with(&workdir) {
            return Err(Error::Validation { reason: PATH_OUTSIDE_ROOT.to_owned() });
        }
        if !preimage_holds(&target, file.preimage.as_deref())
            .map_err(|source| failure(&target, source))?
        {
            return Err(Error::WorkingFileStale { path: file.path.clone() });
        }
        targets.push(target);
    }
    for (file, target) in files.iter().zip(&targets) {
        let published = match &file.preimage {
            Some(expected) => {
                publish_if_matches(target, file.content.as_bytes(), expected.as_bytes())
            }
            None => publish(target, file.content.as_bytes(), true).map(|()| true),
        };
        match published {
            Ok(true) => {}
            Ok(false) => return Err(Error::WorkingFileStale { path: file.path.clone() }),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                return Err(Error::WorkingFileStale { path: file.path.clone() });
            }
            Err(error) => return Err(failure(target, error)),
        }
    }
    Ok(files.len())
}
