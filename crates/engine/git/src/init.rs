use crate::validation::local_branch_name_is_valid;
use git2::{ErrorCode, ObjectFormat, Repository, RepositoryInitOptions, RepositoryOpenFlags};
use shared_errors::{Error, Result};
use std::path::{Path, PathBuf};

pub const INIT_OPERATION: &str = "init_repository";
const INVALID_BRANCH: &str = "initial branch must be a valid local branch name";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RepositoryObjectFormat {
    Sha1,
    Sha256,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InitRepositoryOptions {
    pub object_format: RepositoryObjectFormat,
    pub initial_branch: Option<String>,
    pub bare: bool,
}

pub fn init_repository(path: &Path, options: &InitRepositoryOptions) -> Result<PathBuf> {
    match Repository::open_ext(path, RepositoryOpenFlags::NO_SEARCH, std::iter::empty::<&Path>()) {
        Ok(_) => return Err(Error::RepositoryAlreadyExists { path: path.to_path_buf() }),
        Err(error) if error.code() == ErrorCode::NotFound => {}
        Err(error) => return Err(init_error(error)),
    }
    let mut init = RepositoryInitOptions::new();
    init.no_reinit(true).bare(options.bare).external_template(false).object_format(
        match options.object_format {
            RepositoryObjectFormat::Sha1 => ObjectFormat::Sha1,
            RepositoryObjectFormat::Sha256 => ObjectFormat::Sha256,
        },
    );
    if let Some(branch) = &options.initial_branch {
        if !local_branch_name_is_valid(branch).map_err(init_error)? {
            return Err(Error::Validation { reason: INVALID_BRANCH.to_owned() });
        }
        init.initial_head(branch).map_err(init_error)?;
    }
    let repository = Repository::init_opts(path, &init).map_err(|error| {
        if error.code() == ErrorCode::Exists {
            Error::RepositoryAlreadyExists { path: path.to_path_buf() }
        } else {
            init_error(error)
        }
    })?;
    let path = match repository.workdir() {
        Some(workdir) => workdir,
        None => repository.path(),
    };
    Ok(path.components().collect())
}

fn init_error(error: git2::Error) -> Error {
    Error::Git { operation: INIT_OPERATION, detail: error.to_string() }
}
