use git2::ErrorCode;
use shared_errors::Error;
use shared_types::{CommitMessageRule, MaterialOmission};
use std::path::Path;

use crate::git_environment::GitEnvironmentPolicy;
use crate::project_config::{ProjectFileProblem, checked_project_file};
use crate::repository::git_err;

const OPERATION: &str = "commit_message_rules";
const TEMPLATE_KEY: &str = "commit.template";
const GITMESSAGE_RELATIVE: &str = ".gitmessage";
const MAX_RULE_BYTES: u64 = 8 * 1024;
const TEMPLATE_NOT_UTF8: &str = "its path is not UTF-8";
const WORKDIR_REQUIRED: &str = "commit message rules need a working directory";

fn rule(source: &str, outcome: Result<String, MaterialOmission>) -> CommitMessageRule {
    let (content, omission) = match outcome {
        Ok(content) => (content, None),
        Err(omission) => (String::new(), Some(omission)),
    };
    CommitMessageRule { source: source.to_owned(), content, omission }
}

fn unreadable(detail: impl ToString) -> MaterialOmission {
    MaterialOmission::Unreadable { detail: detail.to_string() }
}

fn read_rule(workdir: &Path, relative: &str) -> Result<String, MaterialOmission> {
    match checked_project_file(workdir, relative, MAX_RULE_BYTES) {
        Ok(Some(content)) => Ok(content),
        Ok(None) => Err(MaterialOmission::Missing),
        Err(ProjectFileProblem::TooLarge) => Err(MaterialOmission::TooLarge),
        Err(ProjectFileProblem::Outside(_)) => Err(MaterialOmission::OutsideRepository),
        Err(ProjectFileProblem::NotRegular) => Err(MaterialOmission::NotRegularFile),
        Err(ProjectFileProblem::Failed(error)) => Err(unreadable(error)),
    }
}

fn read_template(workdir: &Path, template: &Path) -> Result<String, MaterialOmission> {
    let inside = template.strip_prefix(workdir).ok().and_then(Path::to_str);
    let relative =
        inside.or_else(|| template.to_str()).ok_or_else(|| unreadable(TEMPLATE_NOT_UTF8))?;
    read_rule(workdir, relative)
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
    let config = repo.config().map_err(|error| git_err(OPERATION, error))?;
    match config.get_path(TEMPLATE_KEY) {
        Ok(template) => rules.push(rule(TEMPLATE_KEY, read_template(&workdir, &template))),
        Err(error) if error.code() == ErrorCode::NotFound => {}
        Err(error) => rules.push(rule(TEMPLATE_KEY, Err(unreadable(error.message())))),
    }
    if gitmessage_is_tracked(&repo)? {
        rules.push(rule(GITMESSAGE_RELATIVE, read_rule(&workdir, GITMESSAGE_RELATIVE)));
    }
    Ok(rules)
}
