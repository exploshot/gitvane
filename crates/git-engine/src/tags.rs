use std::cmp::Reverse;
use std::collections::BinaryHeap;

use crate::ref_transaction::transaction;

use git2::{ErrorCode, Object, ObjectType, Oid, Repository, Tag};
use serde::{Deserialize, Serialize};
use shared_errors::Error;
use shared_types::{TagCreateOutcome, TagCreateRequest};

use crate::git_environment::GitEnvironmentPolicy;
use crate::open_change::OpenChange;
use crate::programs::signer::{SignedObject, signing_wanted};
use crate::repository::{git_err, open_repository};
use crate::tag_sort::TagSort;
use crate::validation::validated_oid;

const MAX_TAG_MESSAGE_BYTES: usize = 16 * 1024;
const INVALID_TAG_NAME: &str = "tag name is not a valid reference name";
const INVALID_TAG_MESSAGE: &str = "annotated tag message must not contain NUL";
const TAG_MESSAGE_TOO_LONG: &str = "annotated tag message exceeds the maximum length";
const LIST_TAGS: &str = "list_tags";
const DELETE_TAG: &str = "delete_tag";
const CREATE_TAG: &str = "create_tag";
const SIGNED_TAG_REQUIRES_MESSAGE: &str = "signed tags require an annotation message";
const TAG_REFERENCE_GLOB: &str = "refs/tags/*";
const TAG_REFERENCE_PREFIX: &str = "refs/tags/";
const UNEXPECTED_TAG_REFERENCE: &str = "tag listing returned a reference outside refs/tags";
pub const TAG_LIST_LIMIT: usize = 100_000;
pub const MAX_LIST_TAG_BYTES: usize = 4 * 1024 * 1024;
const EDITOR_VARIABLE: &str = "GIT_EDITOR";
const VISUAL_VARIABLE: &str = "VISUAL";
const EDITOR_FALLBACK_VARIABLE: &str = "EDITOR";
const EDITOR_CONFIG_KEY: &str = "core.editor";
const DEFAULT_EDITOR: &str = "vi";
const TAG_EDIT_MESSAGE_FILE: &str = "TAG_EDITMSG";
const TAG_MESSAGE_EMPTY: &str = "tag message is empty";
const EDITOR_SHELL: &str = "sh";
const EDITOR_SHELL_FLAG: &str = "-c";
const EDITOR_FAILED: &str = "the tag message editor exited with a failure";

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TagList {
    pub names: Vec<String>,
    pub more: bool,
}

pub fn list_tags(repo_path: &str, environment: GitEnvironmentPolicy) -> Result<TagList, Error> {
    let repo = crate::caller_config::open(repo_path, environment)?;
    let references =
        repo.references_glob(TAG_REFERENCE_GLOB).map_err(|err| git_err(LIST_TAGS, err))?;
    let mut names = Vec::new();
    let mut bytes = 0;
    let mut more = false;
    for reference in references {
        let reference = reference.map_err(|err| git_err(LIST_TAGS, err))?;
        let name = tag_name(&reference)?;
        bytes += name.len();
        if names.len() == TAG_LIST_LIMIT || bytes > MAX_LIST_TAG_BYTES {
            names = newest_tags(&repo)?;
            more = true;
            break;
        }
        names.push(name);
    }
    let config = repo.config().map_err(|error| git_err(LIST_TAGS, error))?;
    TagSort::configured(&config)?.sort(&mut names);
    Ok(TagList { names, more })
}

fn tag_name(reference: &git2::Reference<'_>) -> Result<String, Error> {
    let full_name = std::str::from_utf8(reference.name_bytes())
        .map_err(|err| Error::Git { operation: LIST_TAGS, detail: err.to_string() })?;
    let name = full_name.strip_prefix(TAG_REFERENCE_PREFIX).ok_or_else(|| Error::Git {
        operation: LIST_TAGS,
        detail: UNEXPECTED_TAG_REFERENCE.to_owned(),
    })?;
    Ok(name.to_owned())
}

fn newest_tags(repo: &git2::Repository) -> Result<Vec<String>, Error> {
    let failed = |err| git_err(LIST_TAGS, err);
    let mut newest = BinaryHeap::new();
    for reference in repo.references_glob(TAG_REFERENCE_GLOB).map_err(failed)? {
        let reference = reference.map_err(failed)?;
        newest.push(Reverse((tagged_at(repo, &reference)?, tag_name(&reference)?)));
        if newest.len() > TAG_LIST_LIMIT {
            newest.pop();
        }
    }
    let mut bytes = 0;
    Ok(newest
        .into_sorted_vec()
        .into_iter()
        .map(|Reverse((_, name))| name)
        .take_while(|name| {
            bytes += name.len();
            bytes <= MAX_LIST_TAG_BYTES
        })
        .collect())
}

fn tagged_at(
    repo: &git2::Repository,
    reference: &git2::Reference<'_>,
) -> Result<Option<i64>, Error> {
    let failed = |err| git_err(LIST_TAGS, err);
    let target = reference.resolve().map_err(failed)?.target().ok_or_else(|| Error::Git {
        operation: LIST_TAGS,
        detail: UNEXPECTED_TAG_REFERENCE.to_owned(),
    })?;
    let object = repo.find_object(target, None).map_err(failed)?;
    if let Some(tagger) = object.as_tag().and_then(git2::Tag::tagger) {
        return Ok(Some(tagger.when().seconds()));
    }
    match object.peel_to_commit() {
        Ok(commit) => Ok(Some(commit.time().seconds())),
        Err(err) if matches!(err.code(), ErrorCode::InvalidSpec | ErrorCode::Peel) => Ok(None),
        Err(err) => Err(failed(err)),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagTarget {
    pub name: String,
    pub object: String,
    pub commit: Option<String>,
}

pub fn tag_targets(repo_path: &str) -> Result<Vec<TagTarget>, Error> {
    let repo = open_repository(repo_path)?;
    let failed = |err| git_err(LIST_TAGS, err);
    let mut targets = Vec::new();
    for reference in repo.references_glob(TAG_REFERENCE_GLOB).map_err(failed)? {
        let reference = reference.map_err(failed)?;
        let name = std::str::from_utf8(reference.name_bytes())
            .ok()
            .and_then(|full| full.strip_prefix(TAG_REFERENCE_PREFIX))
            .ok_or_else(|| Error::Git {
                operation: LIST_TAGS,
                detail: UNEXPECTED_TAG_REFERENCE.to_owned(),
            })?;
        let object = reference.resolve().map_err(failed)?.target().ok_or_else(|| Error::Git {
            operation: LIST_TAGS,
            detail: UNEXPECTED_TAG_REFERENCE.to_owned(),
        })?;
        let peeled = repo.find_object(object, None).map_err(failed)?.peel(ObjectType::Commit);
        let commit = match peeled {
            Ok(commit) => Some(commit.id().to_string()),
            Err(err) if matches!(err.code(), ErrorCode::InvalidSpec | ErrorCode::Peel) => None,
            Err(err) => return Err(failed(err)),
        };
        if targets.len() == TAG_LIST_LIMIT {
            return Err(Error::TagCountLimitExceeded {
                operation: LIST_TAGS,
                limit: TAG_LIST_LIMIT,
            });
        }
        targets.push(TagTarget { name: name.to_owned(), object: object.to_string(), commit });
    }
    Ok(targets)
}

pub fn delete_tag(
    repo_path: &str,
    tag_name: &str,
    environment: GitEnvironmentPolicy,
) -> Result<String, Error> {
    validated_tag_name(tag_name)?;
    let change = OpenChange::begin(DELETE_TAG)?;
    let repo = crate::caller_config::open(repo_path, environment)?;
    let name = format!("{TAG_REFERENCE_PREFIX}{tag_name}");
    let mut transaction = transaction(&repo, environment, DELETE_TAG)?;
    transaction.lock_ref(&name)?;
    let object = repo.refname_to_id(&name).map_err(|err| git_err(DELETE_TAG, err))?;
    transaction.remove(&name)?;
    transaction.finish()?;
    change.complete();
    Ok(object.to_string())
}

pub fn tag_object(repo_path: &str, tag_name: &str) -> Result<String, Error> {
    validated_tag_name(tag_name)?;
    open_repository(repo_path)?
        .refname_to_id(&format!("{TAG_REFERENCE_PREFIX}{tag_name}"))
        .map(|object| object.to_string())
        .map_err(|err| git_err(LIST_TAGS, err))
}

pub fn create_tag(
    repo_path: &str,
    request: &TagCreateRequest,
    environment: GitEnvironmentPolicy,
) -> Result<TagCreateOutcome, Error> {
    validated_tag_name(&request.tag_name)?;
    let change = OpenChange::begin(CREATE_TAG)?;
    let repo = crate::caller_config::open(repo_path, environment)?;
    let target_oid = validated_oid(&request.target_oid)?;
    let target_object =
        resolve_tag_target(&repo, &request.tag_name, &request.target_oid, target_oid)?;
    let config = repo.config().map_err(|error| git_err(CREATE_TAG, error))?;
    let object = match request.annotation {
        Some(_) => SignedObject::AnnotatedTag,
        None => SignedObject::Tag,
    };
    let sign = request.sign || signing_wanted(&config, object)?;
    ensure_tag_absent(&repo, &request.tag_name)?;
    let annotation_message = match &request.annotation {
        Some(annotation) => Some(validated_tag_message(&annotation.message)?.to_owned()),
        None if request.sign => {
            return Err(Error::Validation { reason: SIGNED_TAG_REQUIRES_MESSAGE.to_owned() });
        }
        None if sign && environment == GitEnvironmentPolicy::HonourCaller => {
            Some(edited_tag_message(&repo, environment, &config, &request.tag_name)?)
        }
        None if sign => {
            return Err(Error::Validation { reason: SIGNED_TAG_REQUIRES_MESSAGE.to_owned() });
        }
        None => None,
    };
    let annotated = annotation_message.is_some();
    let oid = match annotation_message {
        None => target_object.id(),
        Some(message) => {
            let cleaned;
            let message: &[u8] = if sign || environment == GitEnvironmentPolicy::HonourCaller {
                cleaned = crate::commit_message::clean_message(
                    message.as_bytes(),
                    crate::commit_writer::CleanUp::Strip,
                    &crate::commit_writer::comment_string(&config, message.as_bytes())?,
                );
                &cleaned
            } else {
                message.as_bytes()
            };
            let tagger = crate::commit_writer::identity(&repo, environment, false, None)?;
            crate::tag_writer::write_tag_object(
                &repo,
                environment,
                &request.tag_name,
                target_object.id(),
                &tagger,
                message,
                sign,
            )?
        }
    };
    let reference = format!("{TAG_REFERENCE_PREFIX}{}", request.tag_name);
    let mut transaction = transaction(&repo, environment, CREATE_TAG)?;
    transaction.lock_ref(&reference)?;
    ensure_tag_absent(&repo, &request.tag_name)?;
    transaction.set_target(
        &reference,
        oid,
        None,
        format!("tag: tagging {}", target_object.id()),
    )?;
    transaction.finish()?;
    change.complete();
    Ok(TagCreateOutcome {
        tag_name: request.tag_name.clone(),
        tag_oid: oid.to_string(),
        target_oid: target_object.id().to_string(),
        annotated,
    })
}

fn ensure_tag_absent(repo: &Repository, tag_name: &str) -> Result<(), Error> {
    match repo.find_reference(&format!("refs/tags/{tag_name}")) {
        Ok(_) => Err(Error::TagExists { tag_name: tag_name.to_string() }),
        Err(err) if err.code() == ErrorCode::NotFound => Ok(()),
        Err(err) => Err(git_err(CREATE_TAG, err)),
    }
}

fn validated_tag_name(tag_name: &str) -> Result<(), Error> {
    if tag_name.as_bytes().contains(&0) {
        return Err(Error::Validation { reason: INVALID_TAG_NAME.to_string() });
    }
    if !Tag::is_valid_name(tag_name) {
        return Err(Error::Validation { reason: INVALID_TAG_NAME.to_string() });
    }
    Ok(())
}

fn resolve_tag_target<'repo>(
    repo: &'repo Repository,
    tag_name: &str,
    target_oid_text: &str,
    target_oid: Oid,
) -> Result<Object<'repo>, Error> {
    repo.find_object(target_oid, None).map_err(|err| Error::TagTargetInvalid {
        tag_name: tag_name.to_string(),
        target_oid: target_oid_text.to_string(),
        detail: err.message().to_string(),
    })
}

fn validated_tag_message(message: &str) -> Result<&str, Error> {
    if message.as_bytes().contains(&0) {
        return Err(Error::Validation { reason: INVALID_TAG_MESSAGE.to_string() });
    }
    if message.len() > MAX_TAG_MESSAGE_BYTES {
        return Err(Error::Validation { reason: TAG_MESSAGE_TOO_LONG.to_string() });
    }
    Ok(message)
}

fn edited_tag_message(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
    config: &git2::Config,
    tag_name: &str,
) -> Result<String, Error> {
    let failed = |detail: String| Error::Git { operation: CREATE_TAG, detail };
    let path = repo.path().join(TAG_EDIT_MESSAGE_FILE);
    let comment = crate::commit_writer::comment_string(config, &[])?;
    let template = format!(
        "\n{comment}\n{comment} Write a message for tag:\n{comment}   {tag_name}\n{comment} Lines starting with '{comment}' will be ignored.\n"
    );
    std::fs::write(&path, &template).map_err(|error| failed(error.to_string()))?;
    let editor = resolve_editor(config, environment)?;
    let mut script = editor.into_bytes();
    script.push(b' ');
    script.extend(crate::operation_state::quote_shell(path.as_os_str().as_encoded_bytes()));
    let script = String::from_utf8_lossy(&script).into_owned();
    let directory = match repo.workdir() {
        Some(workdir) => workdir,
        None => repo.path(),
    };
    let status = shared_types::child_environment::command(EDITOR_SHELL)
        .arg(EDITOR_SHELL_FLAG)
        .arg(&script)
        .current_dir(directory)
        .status()
        .map_err(|error| failed(error.to_string()))?;
    if !status.success() {
        return Err(Error::Validation { reason: EDITOR_FAILED.to_owned() });
    }
    let edited = std::fs::read(&path).map_err(|error| failed(error.to_string()))?;
    let message = crate::commit_message::clean_message(
        &edited,
        crate::commit_writer::CleanUp::Strip,
        &comment,
    );
    if message.is_empty() {
        return Err(Error::Validation { reason: TAG_MESSAGE_EMPTY.to_owned() });
    }
    let message = String::from_utf8(message)
        .map_err(|_| Error::Validation { reason: INVALID_TAG_MESSAGE.to_owned() })?;
    validated_tag_message(&message)?;
    let _ = std::fs::remove_file(&path);
    Ok(message)
}

fn resolve_editor(
    config: &git2::Config,
    environment: GitEnvironmentPolicy,
) -> Result<String, Error> {
    if environment == GitEnvironmentPolicy::HonourCaller
        && let Ok(value) = std::env::var(EDITOR_VARIABLE)
    {
        return Ok(value);
    }
    if let Some(value) = crate::commit_writer::optional(config, EDITOR_CONFIG_KEY)? {
        return Ok(value);
    }
    if environment == GitEnvironmentPolicy::HonourCaller {
        for variable in [VISUAL_VARIABLE, EDITOR_FALLBACK_VARIABLE] {
            if let Ok(value) = std::env::var(variable) {
                return Ok(value);
            }
        }
    }
    Ok(DEFAULT_EDITOR.to_owned())
}
