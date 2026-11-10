use std::process::Output;

use git2::{ErrorCode, Oid, Reference, Repository};
use shared_errors::Error;
use shared_types::{RefDeleteRequest, RefSetRequest, RefWriteOutcome};

use crate::git_environment::GitEnvironmentPolicy;
use crate::repository::{git_err, open_repository};
use crate::tags::git_command;
use crate::validation::validated_oid;

const SET_REF: &str = "set_ref";
const DELETE_REF: &str = "delete_ref";
const READ_REF: &str = "read_ref";
const HEAD_REF: &str = "HEAD";
const REF_PREFIX: &str = "refs/";
const PROTECTED_PREFIXES: [&str; 2] = ["refs/heads/", "refs/tags/"];
const INVALID_REF_NAME: &str = "reference name is not valid";
const MISSING_REF: &str = "reference does not exist";
const UPDATE_REF: &str = "update-ref";
const NO_DEREF: &str = "--no-deref";
const DELETE_FLAG: &str = "-d";
const GIT_END_OPTIONS: &str = "--";
const EXIT_UNAVAILABLE: &str = "git update-ref terminated without an exit code";

pub fn set_ref(
    repo_path: &str,
    request: &RefSetRequest,
    environment: GitEnvironmentPolicy,
) -> Result<RefWriteOutcome, Error> {
    validated_ref_name(&request.ref_name, request.allow_protected)?;
    let new_oid = validated_oid(&request.new_oid)?;
    let expected = request.expected_old_oid.as_deref().map(validated_oid).transpose()?;
    let repo = open_repository(repo_path)?;
    let current = current_target(&repo, &request.ref_name)?;
    check_expected(&request.ref_name, expected, current)?;
    let mut command = git_command(repo_path, &repo, environment)?;
    command.args([UPDATE_REF, NO_DEREF, GIT_END_OPTIONS, &request.ref_name]);
    command.arg(new_oid.to_string());
    if let Some(expected) = expected {
        command.arg(expected.to_string());
    }
    finished(command.output(), SET_REF)?;
    Ok(RefWriteOutcome {
        ref_name: request.ref_name.clone(),
        old_oid: current.map(|oid| oid.to_string()),
        new_oid: Some(new_oid.to_string()),
    })
}

pub fn delete_ref(
    repo_path: &str,
    request: &RefDeleteRequest,
    environment: GitEnvironmentPolicy,
) -> Result<RefWriteOutcome, Error> {
    validated_ref_name(&request.ref_name, request.allow_protected)?;
    let expected = request.expected_old_oid.as_deref().map(validated_oid).transpose()?;
    let repo = open_repository(repo_path)?;
    let current = current_target(&repo, &request.ref_name)?;
    check_expected(&request.ref_name, expected, current)?;
    let current = current.ok_or_else(|| Error::Validation { reason: MISSING_REF.to_owned() })?;
    let mut command = git_command(repo_path, &repo, environment)?;
    command.args([UPDATE_REF, NO_DEREF, DELETE_FLAG, GIT_END_OPTIONS, &request.ref_name]);
    command.arg(current.to_string());
    finished(command.output(), DELETE_REF)?;
    Ok(RefWriteOutcome {
        ref_name: request.ref_name.clone(),
        old_oid: Some(current.to_string()),
        new_oid: None,
    })
}

fn validated_ref_name(ref_name: &str, allow_protected: bool) -> Result<(), Error> {
    let is_head = ref_name == HEAD_REF;
    if !is_head && !(ref_name.starts_with(REF_PREFIX) && Reference::is_valid_name(ref_name)) {
        return Err(Error::Validation { reason: INVALID_REF_NAME.to_owned() });
    }
    let protected = is_head || PROTECTED_PREFIXES.iter().any(|prefix| ref_name.starts_with(prefix));
    if protected && !allow_protected {
        return Err(Error::RefWriteProtected { ref_name: ref_name.to_owned() });
    }
    Ok(())
}

fn current_target(repo: &Repository, ref_name: &str) -> Result<Option<Oid>, Error> {
    match repo.refname_to_id(ref_name) {
        Ok(oid) => Ok(Some(oid)),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
        Err(error) => Err(git_err(READ_REF, error)),
    }
}

fn check_expected(
    ref_name: &str,
    expected: Option<Oid>,
    current: Option<Oid>,
) -> Result<(), Error> {
    let Some(expected) = expected else {
        return Ok(());
    };
    let matches = match current {
        Some(current) => current == expected,
        None => expected.is_zero(),
    };
    if matches {
        return Ok(());
    }
    Err(Error::RefOldValueMismatch {
        ref_name: ref_name.to_owned(),
        expected: expected.to_string(),
        actual: current.map(|oid| oid.to_string()),
    })
}

fn finished(output: std::io::Result<Output>, operation: &'static str) -> Result<(), Error> {
    let output = output.map_err(|err| Error::Git { operation, detail: err.to_string() })?;
    if output.status.success() {
        return Ok(());
    }
    let status = output
        .status
        .code()
        .ok_or_else(|| Error::Git { operation, detail: EXIT_UNAVAILABLE.to_owned() })?;
    let exit_code =
        u8::try_from(status).map_err(|err| Error::Git { operation, detail: err.to_string() })?;
    Err(Error::GitExit {
        operation,
        exit_code,
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    })
}
