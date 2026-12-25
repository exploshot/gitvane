use git2::ErrorCode;
use shared_errors::Error;
use shared_types::CommitMessageRule;
use std::path::Path;

use crate::git_environment::GitEnvironmentPolicy;
use crate::project_config::read_project_file;
use crate::repository::git_err;

const OPERATION: &str = "commit_message_rules";
const TEMPLATE_KEY: &str = "commit.template";
const TEMPLATE_SOURCE: &str = "commit.template";
const GITMESSAGE_RELATIVE: &str = ".gitmessage";
const GITMESSAGE_SOURCE: &str = ".gitmessage";
const MAX_RULE_BYTES: u64 = 8 * 1024;
const WORKDIR_REQUIRED: &str = "commit message rules need a working directory";

fn configured_template(repo: &git2::Repository) -> Result<Option<String>, Error> {
    let config = repo.config().map_err(|error| git_err(OPERATION, error))?;
    match config.get_string(TEMPLATE_KEY) {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
        Err(error) => Err(git_err(OPERATION, error)),
    }
}

fn read_contained_rule(
    workdir: &Path,
    relative: &str,
    source: &str,
) -> Result<Option<CommitMessageRule>, Error> {
    match read_project_file(workdir, relative, MAX_RULE_BYTES) {
        Ok(Some(content)) => Ok(Some(CommitMessageRule { source: source.to_owned(), content })),
        Ok(None) => Ok(None),
        Err(Error::Validation { .. }) => Ok(None),
        Err(error) => Err(error),
    }
}

fn gitmessage_is_tracked(repo: &git2::Repository) -> Result<bool, Error> {
    let index = repo.index().map_err(|error| git_err(OPERATION, error))?;
    Ok(index.get_path(Path::new(GITMESSAGE_RELATIVE), 0).is_some())
}

pub fn commit_message_rules(
    repo_path: &str,
    environment: GitEnvironmentPolicy,
) -> Result<Vec<CommitMessageRule>, Error> {
    let repo = crate::caller_config::open(repo_path, environment)?;
    let workdir = repo
        .workdir()
        .ok_or_else(|| Error::Validation { reason: WORKDIR_REQUIRED.to_owned() })?
        .to_path_buf();
    let mut rules = Vec::new();
    if let Some(relative) = configured_template(&repo)?
        && let Some(rule) = read_contained_rule(&workdir, &relative, TEMPLATE_SOURCE)?
    {
        rules.push(rule);
    }
    if gitmessage_is_tracked(&repo)?
        && let Some(rule) = read_contained_rule(&workdir, GITMESSAGE_RELATIVE, GITMESSAGE_SOURCE)?
    {
        rules.push(rule);
    }
    Ok(rules)
}
