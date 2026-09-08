use git2::{Commit, ErrorCode, Oid, Repository, Tag};
use shared_errors::Error;
use shared_types::{Signature, TagCreateOutcome, TagCreateRequest};

use crate::commit::{build_signature, signature_fields_are_valid};
use crate::repository::{git_err, open_repository};
use crate::validation::validated_oid;

const MAX_TAG_MESSAGE_BYTES: usize = 16 * 1024;
const INVALID_TAG_NAME: &str = "tag name is not a valid reference name";
const INVALID_TAG_MESSAGE: &str = "annotated tag message must not contain NUL";
const TAG_MESSAGE_TOO_LONG: &str = "annotated tag message exceeds the maximum length";
const INVALID_TAGGER_SIGNATURE: &str = "tag signature is malformed";
const TAG_SIGNATURE: &str = "tag_signature";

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
            let tagger = validated_tag_signature(&annotation.tagger)?;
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

fn validated_tag_signature(signature: &Signature) -> Result<git2::Signature<'static>, Error> {
    if !signature_fields_are_valid(signature) {
        return Err(Error::Validation { reason: INVALID_TAGGER_SIGNATURE.to_string() });
    }
    build_signature(signature).map_err(|err| git_err(TAG_SIGNATURE, err))
}
