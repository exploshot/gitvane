use std::fs;
use std::io::{self, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use shared_errors::Error;
use shared_types::ProjectFileWrite;

use crate::atomic_write::{publish, publish_if_matches};
use crate::repository::open_repository;
use crate::validation::validated_path;

const WRITE_PROJECT_CONFIG: &str = "write_project_config";
const WORKDIR_REQUIRED: &str = "project config needs a working directory";
const NOT_REGULAR: &str = "project config path is a symlink or not a regular file";
const TOO_LARGE: &str = "project config file exceeds the size limit";
const NOT_ALLOWED: &str = "is not a project config path";
const PATH_OUTSIDE_ROOT: &str = "project config path leaves the repository root";

#[derive(Debug)]
pub(crate) enum ProjectFileProblem {
    TooLarge,
    Outside(Error),
    NotRegular,
    Failed(Error),
}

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

fn contained_target(workdir: &Path, relative: &str) -> Result<PathBuf, Error> {
    let target = workdir.join(validated_path(relative)?);
    let nearest = target
        .ancestors()
        .skip(1)
        .find(|ancestor| ancestor.exists())
        .ok_or_else(|| Error::Validation { reason: PATH_OUTSIDE_ROOT.to_owned() })?;
    let resolved = nearest.canonicalize().map_err(|source| failure(nearest, source))?;
    if resolved.starts_with(workdir) {
        Ok(target)
    } else {
        Err(Error::Validation { reason: format!("{relative}: {PATH_OUTSIDE_ROOT}") })
    }
}

pub fn read_project_file(root: &Path, relative: &str, limit: u64) -> Result<Option<String>, Error> {
    let invalid = |reason: &str| Error::Validation { reason: format!("{relative}: {reason}") };
    checked_project_file(root, relative, limit).map_err(|problem| match problem {
        ProjectFileProblem::TooLarge => invalid(TOO_LARGE),
        ProjectFileProblem::NotRegular => invalid(NOT_REGULAR),
        ProjectFileProblem::Outside(error) | ProjectFileProblem::Failed(error) => error,
    })
}

pub(crate) fn checked_project_file(
    root: &Path,
    relative: &str,
    limit: u64,
) -> Result<Option<String>, ProjectFileProblem> {
    let failed = |path: &Path, source| ProjectFileProblem::Failed(failure(path, source));
    let workdir = root.canonicalize().map_err(|source| failed(root, source))?;
    let target = contained_target(&workdir, relative).map_err(|error| match error {
        Error::Validation { .. } => ProjectFileProblem::Outside(error),
        error => ProjectFileProblem::Failed(error),
    })?;
    match fs::symlink_metadata(&target) {
        Ok(metadata) if metadata.is_file() => {
            if metadata.len() > limit {
                return Err(ProjectFileProblem::TooLarge);
            }
        }
        Ok(_) => return Err(ProjectFileProblem::NotRegular),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(failed(&target, error)),
    }
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&target)
        .map_err(|source| failed(&target, source))?;
    let mut content = String::new();
    file.take(limit + 1).read_to_string(&mut content).map_err(|source| failed(&target, source))?;
    if u64::try_from(content.len()).is_ok_and(|length| length > limit) {
        return Err(ProjectFileProblem::TooLarge);
    }
    Ok(Some(content))
}

pub fn write_project_files(
    repo_path: &str,
    files: &[ProjectFileWrite],
    allowed: &[&str],
) -> Result<usize, Error> {
    if let Some(file) = files.iter().find(|file| !allowed.contains(&file.path.as_str())) {
        return Err(Error::Validation { reason: format!("{} {NOT_ALLOWED}", file.path) });
    }
    let repo = open_repository(repo_path)?;
    let workdir = repo
        .workdir()
        .ok_or_else(|| Error::Validation { reason: WORKDIR_REQUIRED.to_owned() })?
        .canonicalize()
        .map_err(|source| failure(Path::new(repo_path), source))?;
    let mut targets = Vec::with_capacity(files.len());
    for file in files {
        let target = contained_target(&workdir, &file.path)?;
        if !preimage_holds(&target, file.preimage.as_deref())
            .map_err(|source| failure(&target, source))?
        {
            return Err(Error::WorkingFileStale { path: file.path.clone() });
        }
        targets.push(target);
    }
    for (file, target) in files.iter().zip(&targets) {
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|source| failure(parent, source))?;
        }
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
