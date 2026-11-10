use std::process::{Command, Output, Stdio};

use git2::{ErrorCode, Object, Oid, Repository, Tag};
use shared_errors::Error;
use shared_types::{Signature, TagCreateOutcome, TagCreateRequest};

use crate::commit::signature_fields_are_valid;
use crate::git_environment::{GitEnvironmentPolicy, select_repository_location};
use crate::repository::{git_err, open_repository};
use crate::tag_sort::TagSort;
use crate::validation::validated_oid;

const MAX_TAG_MESSAGE_BYTES: usize = 16 * 1024;
const INVALID_TAG_NAME: &str = "tag name is not a valid reference name";
const INVALID_TAG_MESSAGE: &str = "annotated tag message must not contain NUL";
const TAG_MESSAGE_TOO_LONG: &str = "annotated tag message exceeds the maximum length";
const INVALID_TAGGER_SIGNATURE: &str = "tag signature is malformed";
const TAG_SIGNATURE: &str = "tag_signature";
const MISSING_TAG_IDENTITY: &str =
    "configure repository user.name and user.email before creating an annotated tag";
const GIT_PROGRAM: &str = "git";
const GIT_DIRECTORY_FLAG: &str = "-C";
const GIT_TAG: &str = "tag";
const GIT_DELETE: &str = "-d";
const GIT_CONFIG: &str = "config";
const GIT_GET: &str = "--get";
const GIT_BOOL: &str = "--bool";
const GIT_SIGN: &str = "-s";
const GIT_ANNOTATE: &str = "-a";
const GIT_MESSAGE: &str = "-m";
const GIT_END_OPTIONS: &str = "--";
const LIST_TAGS: &str = "list_tags";
const DELETE_TAG: &str = "delete_tag";
const CREATE_TAG: &str = "create_tag";
const SIGNED_TAG_REQUIRES_MESSAGE: &str = "signed tags require an annotation message";
const SIGNED_TAG_REFERENCE_MISSING: &str = "Git did not create a direct tag reference";
const TAG_GPG_SIGN: &str = "tag.gpgSign";
const GIT_CONFIG_MISSING_EXIT_CODE: i32 = 1;
const GIT_CONFIG_TRUE: &[u8] = b"true\n";
const GIT_CONFIG_FALSE: &[u8] = b"false\n";
const INVALID_TAG_SIGNING_CONFIG: &str = "Git returned an invalid tag.gpgSign value";
const MAX_ERROR_CHARS: usize = 4096;
const DELETE_EXIT_UNAVAILABLE: &str = "git tag -d terminated without an exit code";
const TAG_REFERENCE_GLOB: &str = "refs/tags/*";
const TAG_REFERENCE_PREFIX: &str = "refs/tags/";
const UNEXPECTED_TAG_REFERENCE: &str = "tag listing returned a reference outside refs/tags";
const MAX_LIST_TAG_COUNT: usize = 100_000;
const MAX_LIST_TAG_BYTES: usize = 4 * 1024 * 1024;

pub fn list_tags(repo_path: &str) -> Result<Vec<String>, Error> {
    let repo = open_repository(repo_path)?;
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
    let config = repo.config().map_err(|err| git_err(LIST_TAGS, err))?;
    TagSort::configured(&config)?.sort(&mut tags);
    Ok(tags)
}

pub fn delete_tag(
    repo_path: &str,
    tag_name: &str,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    validated_tag_name(tag_name)?;
    let repo = open_repository(repo_path)?;
    let output = git_command(repo_path, &repo, environment)?
        .args([GIT_TAG, GIT_DELETE, tag_name])
        .output()
        .map_err(|err| Error::Git { operation: DELETE_TAG, detail: err.to_string() })?;
    let status = output.status.code().ok_or_else(|| Error::Git {
        operation: DELETE_TAG,
        detail: DELETE_EXIT_UNAVAILABLE.to_owned(),
    })?;
    let exit_code = u8::try_from(status)
        .map_err(|err| Error::Git { operation: DELETE_TAG, detail: err.to_string() })?;
    if !output.status.success() {
        return Err(Error::GitExit {
            operation: DELETE_TAG,
            exit_code,
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        });
    }
    Ok(())
}

fn git_command(
    repo_path: &str,
    repo: &Repository,
    environment: GitEnvironmentPolicy,
) -> Result<Command, Error> {
    let mut command = Command::new(GIT_PROGRAM);
    command.arg(GIT_DIRECTORY_FLAG).arg(repo_path);
    select_repository_location(&mut command, repo, environment)?;
    command.stdin(Stdio::null());
    Ok(command)
}

fn successful_output(output: &Output, operation: &'static str) -> Result<(), Error> {
    if output.status.success() {
        return Ok(());
    }
    let detail =
        String::from_utf8_lossy(&output.stderr).trim().chars().take(MAX_ERROR_CHARS).collect();
    Err(Error::Git { operation, detail })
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
    let repo = open_repository(repo_path)?;
    let target_oid = validated_oid(&request.target_oid)?;
    let target_object =
        resolve_tag_target(&repo, &request.tag_name, &request.target_oid, target_oid)?;

    match &request.annotation {
        None => {
            if configured_tag_signing(repo_path, &repo, environment)? {
                return create_signed_tag(
                    repo_path,
                    &repo,
                    environment,
                    &request.tag_name,
                    &target_object,
                    None,
                );
            }
            let oid = repo
                .tag_lightweight(&request.tag_name, &target_object, false)
                .map_err(|err| tag_create_error(&request.tag_name, err))?;
            Ok(TagCreateOutcome {
                tag_name: request.tag_name.clone(),
                tag_oid: oid.to_string(),
                target_oid: target_object.id().to_string(),
                annotated: false,
            })
        }
        Some(annotation) => {
            let message = validated_tag_message(&annotation.message)?;
            if request.sign || configured_tag_signing(repo_path, &repo, environment)? {
                return create_signed_tag(
                    repo_path,
                    &repo,
                    environment,
                    &request.tag_name,
                    &target_object,
                    Some(message),
                );
            }
            if environment == GitEnvironmentPolicy::HonourCaller {
                return create_annotated_tag(
                    repo_path,
                    &repo,
                    environment,
                    &request.tag_name,
                    &target_object,
                    message,
                );
            }
            let tagger = repository_tag_signature(&repo)?;
            let oid = repo
                .tag(&request.tag_name, &target_object, &tagger, message, false)
                .map_err(|err| tag_create_error(&request.tag_name, err))?;
            Ok(TagCreateOutcome {
                tag_name: request.tag_name.clone(),
                tag_oid: oid.to_string(),
                target_oid: target_object.id().to_string(),
                annotated: true,
            })
        }
    }
}

fn configured_tag_signing(
    repo_path: &str,
    repo: &Repository,
    environment: GitEnvironmentPolicy,
) -> Result<bool, Error> {
    let output = git_command(repo_path, repo, environment)?
        .args([GIT_CONFIG, GIT_GET, GIT_BOOL, TAG_GPG_SIGN])
        .output()
        .map_err(|err| Error::Git { operation: CREATE_TAG, detail: err.to_string() })?;
    if output.status.code() == Some(GIT_CONFIG_MISSING_EXIT_CODE)
        && output.stdout.is_empty()
        && output.stderr.is_empty()
    {
        return Ok(false);
    }
    successful_output(&output, CREATE_TAG)?;
    match output.stdout.as_slice() {
        GIT_CONFIG_TRUE => Ok(true),
        GIT_CONFIG_FALSE => Ok(false),
        _ => Err(Error::Git {
            operation: CREATE_TAG,
            detail: INVALID_TAG_SIGNING_CONFIG.to_string(),
        }),
    }
}

fn create_signed_tag(
    repo_path: &str,
    repo: &Repository,
    environment: GitEnvironmentPolicy,
    tag_name: &str,
    target_object: &Object<'_>,
    message: Option<&str>,
) -> Result<TagCreateOutcome, Error> {
    ensure_tag_absent(repo, tag_name)?;
    let mut command = git_command(repo_path, repo, environment)?;
    command.arg(GIT_TAG);
    if let Some(message) = message {
        command.args([GIT_SIGN, GIT_MESSAGE, message]);
    }
    let output = command
        .args([GIT_END_OPTIONS, tag_name])
        .arg(target_object.id().to_string())
        .output()
        .map_err(|err| Error::Git { operation: CREATE_TAG, detail: err.to_string() })?;
    if !output.status.success() {
        ensure_tag_absent(repo, tag_name)?;
    }
    successful_output(&output, CREATE_TAG)?;
    let reference = repo
        .find_reference(&format!("refs/tags/{tag_name}"))
        .map_err(|err| git_err(CREATE_TAG, err))?;
    let oid = reference.target().ok_or_else(|| Error::Git {
        operation: CREATE_TAG,
        detail: SIGNED_TAG_REFERENCE_MISSING.to_string(),
    })?;
    Ok(TagCreateOutcome {
        tag_name: tag_name.to_string(),
        tag_oid: oid.to_string(),
        target_oid: target_object.id().to_string(),
        annotated: true,
    })
}

fn create_annotated_tag(
    repo_path: &str,
    repo: &Repository,
    environment: GitEnvironmentPolicy,
    tag_name: &str,
    target_object: &Object<'_>,
    message: &str,
) -> Result<TagCreateOutcome, Error> {
    ensure_tag_absent(repo, tag_name)?;
    let output = git_command(repo_path, repo, environment)?
        .args([GIT_TAG, GIT_ANNOTATE, GIT_MESSAGE, message, GIT_END_OPTIONS, tag_name])
        .arg(target_object.id().to_string())
        .output()
        .map_err(|err| Error::Git { operation: CREATE_TAG, detail: err.to_string() })?;
    if !output.status.success() {
        ensure_tag_absent(repo, tag_name)?;
    }
    successful_output(&output, CREATE_TAG)?;
    let reference = repo
        .find_reference(&format!("refs/tags/{tag_name}"))
        .map_err(|err| git_err(CREATE_TAG, err))?;
    let oid = reference.target().ok_or_else(|| Error::Git {
        operation: CREATE_TAG,
        detail: SIGNED_TAG_REFERENCE_MISSING.to_string(),
    })?;
    Ok(TagCreateOutcome {
        tag_name: tag_name.to_string(),
        tag_oid: oid.to_string(),
        target_oid: target_object.id().to_string(),
        annotated: true,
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
