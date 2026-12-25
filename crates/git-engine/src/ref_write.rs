use crate::ref_transaction::transaction;
use git2::{ErrorCode, Oid, Reference, Repository};
use shared_errors::Error;
use shared_types::{RefDeleteRequest, RefSetRequest, RefWriteOutcome};

use crate::repository::{git_err, open_repository};
use crate::validation::validated_oid;
use crate::{
    branch_integration::REF_PREFIX, ref_prefixes::LOCAL_BRANCH_REF_PREFIX,
    review_branches::review_branches_glob,
};

const SET_REF: &str = "set_ref";
const DELETE_REF: &str = "delete_ref";
const READ_REF: &str = "read_ref";
const HEAD_REF: &str = "HEAD";
const PROTECTED_PREFIXES: [&str; 2] = [LOCAL_BRANCH_REF_PREFIX, "refs/tags/"];
const INVALID_REF_NAME: &str = "reference name is not valid";
const MISSING_REF: &str = "reference does not exist";
const ZERO_NEW_OID: &str = "new object id must not be all zeros; delete the reference instead";
const SET_REFLOG: &str = "gv ref set";

pub fn set_ref(
    repo_path: &str,
    request: &RefSetRequest,
    environment: crate::GitEnvironmentPolicy,
) -> Result<RefWriteOutcome, Error> {
    validated_ref_name(&request.ref_name, request.allow_protected)?;
    let new_oid = validated_oid(&request.new_oid)?;
    if new_oid.is_zero() {
        return Err(Error::Validation { reason: ZERO_NEW_OID.to_owned() });
    }
    let expected = request.expected_old_oid.as_deref().map(validated_oid).transpose()?;
    let repo = open_repository(repo_path)?;
    if let Some(branch) = strip_prefix_ignore_case(&request.ref_name, LOCAL_BRANCH_REF_PREFIX) {
        crate::ref_transaction::refuse_checked_out_branch(&repo, branch)?;
    }
    let mut transaction = transaction(&repo, environment, SET_REF)?;
    transaction.lock_ref(&request.ref_name)?;
    let current = current_target(&repo, &request.ref_name)?;
    check_expected(&request.ref_name, expected, current)?;
    transaction.set_target(&request.ref_name, new_oid, None, SET_REFLOG)?;
    let warnings = transaction.commit()?;
    Ok(RefWriteOutcome {
        warnings,
        ref_name: request.ref_name.clone(),
        old_oid: current.map(|oid| oid.to_string()),
        new_oid: Some(new_oid.to_string()),
    })
}

pub fn delete_ref(
    repo_path: &str,
    request: &RefDeleteRequest,
    environment: crate::GitEnvironmentPolicy,
) -> Result<RefWriteOutcome, Error> {
    if request.ref_name == HEAD_REF {
        return Err(Error::RefWriteProtected { ref_name: request.ref_name.clone() });
    }
    validated_ref_name(&request.ref_name, request.allow_protected)?;
    let expected = request.expected_old_oid.as_deref().map(validated_oid).transpose()?;
    let repo = open_repository(repo_path)?;
    if let Some(branch) = strip_prefix_ignore_case(&request.ref_name, LOCAL_BRANCH_REF_PREFIX) {
        crate::ref_transaction::refuse_branch_deletion(&repo, branch, |_| false)?;
    }
    let mut transaction = transaction(&repo, environment, DELETE_REF)?;
    transaction.lock_ref(&request.ref_name)?;
    let current = current_target(&repo, &request.ref_name)?;
    check_expected(&request.ref_name, expected, current)?;
    let current = current.ok_or_else(|| Error::Validation { reason: MISSING_REF.to_owned() })?;
    transaction.remove(&request.ref_name)?;
    let warnings = transaction.commit()?;
    Ok(RefWriteOutcome {
        warnings,
        ref_name: request.ref_name.clone(),
        old_oid: Some(current.to_string()),
        new_oid: None,
    })
}

pub fn review_branches(repo_path: &str) -> Result<Vec<(String, String)>, Error> {
    let failed = |error| git_err(READ_REF, error);
    let repo = open_repository(repo_path)?;
    let mut held = Vec::new();
    for reference in repo.references_glob(&review_branches_glob()).map_err(failed)? {
        let reference = reference.map_err(failed)?;
        let oid = reference.peel_to_commit().map_err(failed)?.id();
        held.push((reference.name().map_err(failed)?.to_owned(), oid.to_string()));
    }
    Ok(held)
}

pub(crate) fn validated_ref_name(ref_name: &str, allow_protected: bool) -> Result<(), Error> {
    let is_head = ref_name == HEAD_REF;
    if !is_head && !(ref_name.starts_with(REF_PREFIX) && Reference::is_valid_name(ref_name)) {
        return Err(Error::Validation { reason: INVALID_REF_NAME.to_owned() });
    }
    let protected = is_head
        || PROTECTED_PREFIXES
            .iter()
            .any(|prefix| strip_prefix_ignore_case(ref_name, prefix).is_some());
    if protected && !allow_protected {
        return Err(Error::RefWriteProtected { ref_name: ref_name.to_owned() });
    }
    Ok(())
}

pub(crate) fn strip_prefix_ignore_case<'a>(value: &'a str, prefix: &str) -> Option<&'a str> {
    let head = value.get(..prefix.len())?;
    head.eq_ignore_ascii_case(prefix).then(|| &value[prefix.len()..])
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
