use git2::{ErrorCode, FileMode, IndexEntry, Repository};
use shared_errors::Error;
use shared_types::{CommitMessageRule, MaterialOmission};
use std::path::Path;

use crate::git_environment::GitEnvironmentPolicy;
use crate::project_config::{ProjectFileProblem, checked_project_file};
use crate::repository::git_err;

const OPERATION: &str = "commit_message_rules";
const TEMPLATE_KEY: &str = "commit.template";
const GITMESSAGE_RELATIVE: &str = ".gitmessage";
const GIT_DIRECTORY: &str = ".git";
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

fn real_path(workdir: &Path, relative: &str) -> Result<String, MaterialOmission> {
    let root = workdir.canonicalize().map_err(unreadable)?;
    let target = root.join(relative).canonicalize().map_err(unreadable)?;
    let inside = target.strip_prefix(&root).map_err(|_| MaterialOmission::OutsideRepository)?;
    if inside.starts_with(GIT_DIRECTORY) {
        return Err(MaterialOmission::OutsideRepository);
    }
    inside.to_str().map(str::to_owned).ok_or_else(|| unreadable(TEMPLATE_NOT_UTF8))
}

fn unless_ignored(
    repo: &Repository,
    path: &str,
    content: String,
) -> Result<String, MaterialOmission> {
    match repo.is_path_ignored(Path::new(path)) {
        Ok(false) => Ok(content),
        Ok(true) => Err(MaterialOmission::Ignored),
        Err(error) => Err(unreadable(error.message())),
    }
}

fn template_rule(repo: &Repository, workdir: &Path, template: &Path) -> CommitMessageRule {
    let inside = template.strip_prefix(workdir).ok();
    let Some(relative) = inside.or(Some(template)).and_then(Path::to_str) else {
        return rule(TEMPLATE_KEY, Err(unreadable(TEMPLATE_NOT_UTF8)));
    };
    let content = match read_rule(workdir, relative) {
        Ok(content) => content,
        Err(omission) => return rule(relative, Err(omission)),
    };
    match real_path(workdir, relative) {
        Ok(path) => rule(&path, unless_ignored(repo, &path, content)),
        Err(omission) => rule(relative, Err(omission)),
    }
}

fn staged_rule(repo: &Repository, entry: &IndexEntry) -> Result<String, MaterialOmission> {
    if entry.mode == u32::from(FileMode::Link) || entry.mode == u32::from(FileMode::Commit) {
        return Err(MaterialOmission::NotRegularFile);
    }
    let blob = repo.find_blob(entry.id).map_err(|error| unreadable(error.message()))?;
    if u64::try_from(blob.size()).is_ok_and(|size| size > MAX_RULE_BYTES) {
        return Err(MaterialOmission::TooLarge);
    }
    let content = std::str::from_utf8(blob.content()).map_err(unreadable)?;
    unless_ignored(repo, GITMESSAGE_RELATIVE, content.to_owned())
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
        Ok(template) => rules.push(template_rule(&repo, &workdir, &template)),
        Err(error) if error.code() == ErrorCode::NotFound => {}
        Err(error) => rules.push(rule(TEMPLATE_KEY, Err(unreadable(error.message())))),
    }
    let index = repo.index().map_err(|error| git_err(OPERATION, error))?;
    if let Some(entry) = index.get_path(Path::new(GITMESSAGE_RELATIVE), 0)
        && rules.iter().all(|rule| rule.source != GITMESSAGE_RELATIVE)
    {
        rules.push(rule(GITMESSAGE_RELATIVE, staged_rule(&repo, &entry)));
    }
    Ok(rules)
}
