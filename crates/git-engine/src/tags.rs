use git2::{Commit, ErrorCode, Oid, Repository, Tag};
use shared_errors::Error;
use shared_types::{Signature, TagCreateOutcome, TagCreateRequest};

use crate::commit::signature_fields_are_valid;
use crate::repository::{git_err, open_repository};
use crate::validation::validated_oid;

const MAX_TAG_MESSAGE_BYTES: usize = 16 * 1024;
const INVALID_TAG_NAME: &str = "tag name is not a valid reference name";
const INVALID_TAG_MESSAGE: &str = "annotated tag message must not contain NUL";
const TAG_MESSAGE_TOO_LONG: &str = "annotated tag message exceeds the maximum length";
const INVALID_TAGGER_SIGNATURE: &str = "tag signature is malformed";
const TAG_SIGNATURE: &str = "tag_signature";
const MISSING_TAG_IDENTITY: &str =
    "configure repository user.name and user.email before creating an annotated tag";
const MISSING_TAG_NAME: &str = "tag name is missing";

pub fn list_tags(repo_path: &str) -> Result<Vec<String>, Error> {
    let repo = open_repository(repo_path)?;
    let names = repo.tag_names(None).map_err(|err| git_err("list_tags", err))?;
    let mut tags = Vec::with_capacity(names.len());
    for name in names.iter() {
        let name = name.map_err(|err| git_err("list_tag_name", err))?.ok_or_else(|| {
            Error::Git { operation: "list_tag_name", detail: MISSING_TAG_NAME.to_owned() }
        })?;
        tags.push(name.to_owned());
    }
    tags.sort();
    Ok(tags)
}

pub fn delete_tag(repo_path: &str, tag_name: &str) -> Result<(), Error> {
    validated_tag_name(tag_name)?;
    let repo = open_repository(repo_path)?;
    repo.tag_delete(tag_name).map_err(|err| git_err("delete_tag", err))
}

pub fn create_tag(repo_path: &str, request: &TagCreateRequest) -> Result<TagCreateOutcome, Error> {
    validated_tag_name(&request.tag_name)?;
    let repo = open_repository(repo_path)?;
    let target_oid = validated_oid(&request.target_oid)?;
    let target_commit =
        resolve_tag_target(&repo, &request.tag_name, &request.target_oid, target_oid)?;

    match &request.annotation {
        None => {
            let oid = repo
                .tag_lightweight(&request.tag_name, target_commit.as_object(), false)
                .map_err(|err| tag_create_error(&request.tag_name, err))?;
            Ok(TagCreateOutcome {
                tag_name: request.tag_name.clone(),
                tag_oid: oid.to_string(),
                target_oid: target_commit.id().to_string(),
                annotated: false,
            })
        }
        Some(annotation) => {
            let message = validated_tag_message(&annotation.message)?;
            let tagger = repository_tag_signature(&repo)?;
            let oid = repo
                .tag(&request.tag_name, target_commit.as_object(), &tagger, message, false)
                .map_err(|err| tag_create_error(&request.tag_name, err))?;
            Ok(TagCreateOutcome {
                tag_name: request.tag_name.clone(),
                tag_oid: oid.to_string(),
                target_oid: target_commit.id().to_string(),
                annotated: true,
            })
        }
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
) -> Result<Commit<'repo>, Error> {
    let object = repo.find_object(target_oid, None).map_err(|err| Error::TagTargetInvalid {
        tag_name: tag_name.to_string(),
        target_oid: target_oid_text.to_string(),
        detail: err.message().to_string(),
    })?;
    object.peel_to_commit().map_err(|err| Error::TagTargetInvalid {
        tag_name: tag_name.to_string(),
        target_oid: target_oid_text.to_string(),
        detail: err.message().to_string(),
    })
}

fn tag_create_error(tag_name: &str, err: git2::Error) -> Error {
    if err.code() == ErrorCode::Exists {
        Error::TagExists { tag_name: tag_name.to_string() }
    } else {
        git_err("create_tag", err)
    }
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

fn repository_tag_signature(repo: &Repository) -> Result<git2::Signature<'static>, Error> {
    let tagger = repo.signature().map_err(|err| {
        if err.code() == ErrorCode::NotFound {
            Error::Validation { reason: MISSING_TAG_IDENTITY.to_string() }
        } else {
            git_err(TAG_SIGNATURE, err)
        }
    })?;
    let signature = Signature {
        name: tagger.name().map_err(|err| git_err(TAG_SIGNATURE, err))?.to_string(),
        email: tagger.email().map_err(|err| git_err(TAG_SIGNATURE, err))?.to_string(),
        timestamp: tagger.when().seconds(),
        offset_minutes: tagger.when().offset_minutes(),
    };
    if !signature_fields_are_valid(&signature) {
        return Err(Error::Validation { reason: INVALID_TAGGER_SIGNATURE.to_string() });
    }
    Ok(tagger)
}
