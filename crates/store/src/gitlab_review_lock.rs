use std::path::Path;

#[cfg(unix)]
use std::path::PathBuf;

#[cfg(unix)]
use sha2::{Digest, Sha256};
use shared_errors::Result;

#[cfg(unix)]
use crate::error::store_err;
#[cfg(not(unix))]
use crate::error::store_failure;
#[cfg(unix)]
use crate::secure_fs::create_private_file;

const REVIEW_LOCK_OPERATION: &str = "gitlab_review_lock";
const REVIEW_LOCK_SUBJECT: &str = "gitlab_review_submissions";
#[cfg(unix)]
const REVIEW_LOCK_PREFIX: &str = "gitlab-review-";
#[cfg(unix)]
const REVIEW_LOCK_SUFFIX: &str = ".lock";

pub struct GitlabReviewLockGuard {
    #[cfg(unix)]
    _file: std::os::fd::OwnedFd,
}

#[cfg(unix)]
pub fn acquire_gitlab_review_lock(
    app_data_dir: &Path,
    account: &str,
    repository: &str,
    number: u64,
) -> Result<GitlabReviewLockGuard> {
    use rustix::fs::{FlockOperation, Mode, OFlags, flock, open};

    let mut digest = Sha256::new();
    digest.update(account.as_bytes());
    digest.update([0]);
    digest.update(repository.as_bytes());
    digest.update([0]);
    digest.update(number.to_be_bytes());
    let path: PathBuf = app_data_dir
        .join(format!("{REVIEW_LOCK_PREFIX}{:x}{REVIEW_LOCK_SUFFIX}", digest.finalize()));
    create_private_file(&path)?;
    let file = open(&path, OFlags::RDWR | OFlags::NOFOLLOW | OFlags::CLOEXEC, Mode::empty())
        .map_err(store_err(REVIEW_LOCK_OPERATION, REVIEW_LOCK_SUBJECT))?;
    flock(&file, FlockOperation::LockExclusive)
        .map_err(store_err(REVIEW_LOCK_OPERATION, REVIEW_LOCK_SUBJECT))?;
    Ok(GitlabReviewLockGuard { _file: file })
}

#[cfg(not(unix))]
pub fn acquire_gitlab_review_lock(
    _: &Path,
    _: &str,
    _: &str,
    _: u64,
) -> Result<GitlabReviewLockGuard> {
    Err(store_failure(
        REVIEW_LOCK_OPERATION,
        REVIEW_LOCK_SUBJECT,
        "cross-process GitLab review locking requires Unix",
    ))
}
