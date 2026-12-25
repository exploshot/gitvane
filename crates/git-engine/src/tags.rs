use crate::ref_transaction::transaction;

use git2::{ErrorCode, Object, ObjectType, Oid, Repository, Tag};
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
const MAX_LIST_TAG_COUNT: usize = 100_000;
const MAX_LIST_TAG_BYTES: usize = 4 * 1024 * 1024;

pub fn list_tags(repo_path: &str, environment: GitEnvironmentPolicy) -> Result<Vec<String>, Error> {
    let repo = crate::caller_config::open(repo_path, environment)?;
    let references =
        repo.references_glob(TAG_REFERENCE_GLOB).map_err(|err| git_err(LIST_TAGS, err))?;
    let mut tags = Vec::new();
    let mut total_bytes = 0usize;
    for reference in references {
        let reference = reference.map_err(|err| git_err(LIST_TAGS, err))?;
        let full_name = std::str::from_utf8(reference.name_bytes())
            .map_err(|err| Error::Git { operation: LIST_TAGS, detail: err.to_string() })?;
        let name = full_name.strip_prefix(TAG_REFERENCE_PREFIX).ok_or_else(|| Error::Git {
            operation: LIST_TAGS,
            detail: UNEXPECTED_TAG_REFERENCE.to_owned(),
        })?;
        if tags.len() == MAX_LIST_TAG_COUNT {
            return Err(Error::TagCountLimitExceeded {
                operation: LIST_TAGS,
                limit: MAX_LIST_TAG_COUNT,
            });
        }
        total_bytes += name.len();
        if total_bytes > MAX_LIST_TAG_BYTES {
            return Err(Error::OutputLimitExceeded {
                operation: LIST_TAGS,
                limit: MAX_LIST_TAG_BYTES,
            });
        }
        tags.push(name.to_owned());
    }
    let config = repo.config().map_err(|error| git_err(LIST_TAGS, error))?;
    TagSort::configured(&config)?.sort(&mut tags);
    Ok(tags)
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
        if targets.len() == MAX_LIST_TAG_COUNT {
            return Err(Error::TagCountLimitExceeded {
                operation: LIST_TAGS,
                limit: MAX_LIST_TAG_COUNT,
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
) -> Result<(), Error> {
    validated_tag_name(tag_name)?;
    let change = OpenChange::begin(DELETE_TAG)?;
    let repo = crate::caller_config::open(repo_path, environment)?;
    let name = format!("{TAG_REFERENCE_PREFIX}{tag_name}");
    let mut transaction = transaction(&repo, environment, DELETE_TAG)?;
    transaction.lock_ref(&name)?;
    repo.find_reference(&name).map_err(|err| git_err(DELETE_TAG, err))?;
    transaction.remove(&name)?;
    transaction.finish()?;
    change.complete();
    Ok(())
}

pub fn create_tag(
    repo_path: &str,
    request: &TagCreateRequest,
    environment: GitEnvironmentPolicy,
) -> Result<TagCreateOutcome, Error> {
    validated_tag_name(&request.tag_name)?;
    if request.sign && request.annotation.is_none() {
        return Err(Error::Validation { reason: SIGNED_TAG_REQUIRES_MESSAGE.to_string() });
    }
    let change = OpenChange::begin(CREATE_TAG)?;
    let repo = crate::caller_config::open(repo_path, environment)?;
    let target_oid = validated_oid(&request.target_oid)?;
    let target_object =
        resolve_tag_target(&repo, &request.tag_name, &request.target_oid, target_oid)?;

    let sign = request.sign
        || signing_wanted(
            &repo.config().map_err(|error| git_err(CREATE_TAG, error))?,
            SignedObject::Tag,
        )?;
    ensure_tag_absent(&repo, &request.tag_name)?;
    if sign && request.annotation.is_none() {
        return Err(Error::Validation { reason: SIGNED_TAG_REQUIRES_MESSAGE.to_owned() });
    }
    let oid = match &request.annotation {
        None => target_object.id(),
        Some(annotation) => {
            let message = validated_tag_message(&annotation.message)?;
            let clean_up = match environment {
                GitEnvironmentPolicy::ScrubInherited => crate::commit_writer::CleanUp::Whitespace,
                GitEnvironmentPolicy::HonourCaller => crate::commit_writer::CleanUp::Strip,
            };
            let message = crate::commit_message::clean_message(
                message.as_bytes(),
                clean_up,
                &crate::commit_writer::comment_string(
                    &repo.config().map_err(|error| git_err(CREATE_TAG, error))?,
                    message.as_bytes(),
                )?,
            );
            let tagger = crate::commit_writer::identity(&repo, environment, false, None)?;
            crate::tag_writer::write_tag_object(
                &repo,
                environment,
                &request.tag_name,
                target_object.id(),
                &tagger,
                &message,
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
        &format!("tag: tagging {}", target_object.id()),
    )?;
    transaction.finish()?;
    change.complete();
    Ok(TagCreateOutcome {
        tag_name: request.tag_name.clone(),
        tag_oid: oid.to_string(),
        target_oid: target_object.id().to_string(),
        annotated: request.annotation.is_some(),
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
