use std::ffi::OsString;

use git2::{Oid, Repository};
use shared_errors::Error;
use shared_types::PushWarning;

use crate::{
    command_failure::{bounded_failure_detail, printable},
    programs::hooks::{self, HookCall, HookName, HookOutcome},
};

const LFS_CALLS: [&str; 2] = ["git lfs", "git-lfs"];
const HOOK_NAME: &str = "pre-push";
const NOTHING_TO_PUSH: &str = "the push names neither a local nor a remote object";
const HOOK_DETAIL_CHARS: usize = 2048;
const DELETE_REF: &str = "(delete)";
const ABSENT_OBJECT_DIGIT: &str = "0";
const FIELD_SEPARATOR: &str = " ";
const LINE_END: &str = "\n";
const LFS_SKIP_PUSH_ENV: &str = "GIT_LFS_SKIP_PUSH";
const LFS_SKIP_PUSH_ENABLED: &str = "1";
pub(crate) struct PushRefs<'a> {
    pub(crate) skip_lfs_push: bool,
    pub(crate) local_ref: Option<&'a str>,
    pub(crate) local_oid: Option<Oid>,
    pub(crate) remote_ref: &'a str,
    pub(crate) remote_oid: Option<Oid>,
}

pub(crate) fn run(
    repo: &Repository,
    environment: crate::GitEnvironmentPolicy,
    remote_name: &str,
    remote_url: &str,
    refs: PushRefs<'_>,
) -> Result<Option<PushWarning>, Error> {
    let PushRefs { skip_lfs_push, local_ref, local_oid, remote_ref, remote_oid } = refs;
    let input = if local_oid == remote_oid {
        String::new()
    } else {
        let source_ref = match local_ref {
            Some(reference) => reference,
            None => DELETE_REF,
        };
        let object_name = local_oid
            .or(remote_oid)
            .ok_or_else(|| Error::Validation { reason: NOTHING_TO_PUSH.to_owned() })?;
        let absent_oid = ABSENT_OBJECT_DIGIT.repeat(object_name.to_string().len());
        let source_oid = match local_oid {
            Some(oid) => oid.to_string(),
            None => absent_oid.clone(),
        };
        let destination_oid = match remote_oid {
            Some(oid) => oid.to_string(),
            None => absent_oid,
        };
        format!(
            "{source_ref}{FIELD_SEPARATOR}{source_oid}{FIELD_SEPARATOR}{remote_ref}{FIELD_SEPARATOR}{destination_oid}{LINE_END}"
        )
    };
    run_hook(
        repo,
        environment,
        HOOK_NAME,
        &[remote_name, remote_url],
        &input,
        skip_lfs_push,
        |stderr| Error::PushHookRejected {
            remote_name: remote_name.to_owned(),
            hook: HOOK_NAME.to_owned(),
            stderr,
        },
    )
}

pub(crate) fn run_hook(
    repo: &Repository,
    environment: crate::GitEnvironmentPolicy,
    name: &str,
    arguments: &[&str],
    input: &str,
    skip_lfs_push: bool,
    rejected: impl FnOnce(String) -> Error,
) -> Result<Option<PushWarning>, Error> {
    let mut variables = Vec::new();
    if skip_lfs_push {
        variables.push((LFS_SKIP_PUSH_ENV, LFS_SKIP_PUSH_ENABLED.into()));
    }
    let call = HookCall {
        name: HookName::from_file_name(name)?,
        arguments: arguments.iter().map(OsString::from).collect(),
        input: Some(input.as_bytes()),
        environment: variables,
    };
    match hooks::run_hook(repo, environment, call, None)? {
        HookOutcome::Absent | HookOutcome::Passed(_) => Ok(None),
        HookOutcome::Ignored(ignored) => {
            Ok(Some(PushWarning::IgnoredHook { path: ignored.path.to_string_lossy().into_owned() }))
        }
        HookOutcome::Refused(output) => {
            let stdout = printable(&String::from_utf8_lossy(&output.stdout));
            let stderr = printable(&String::from_utf8_lossy(&output.stderr));
            Err(rejected(bounded_failure_detail(
                stdout.as_bytes(),
                stderr.as_bytes(),
                HOOK_DETAIL_CHARS,
            )))
        }
    }
}

pub(crate) fn hook_installed(
    repo: &Repository,
    environment: crate::GitEnvironmentPolicy,
    name: &str,
) -> Result<bool, Error> {
    hooks::hook_installed(repo, environment, HookName::from_file_name(name)?)
}

pub(crate) fn calls_git_lfs(
    repo: &Repository,
    environment: crate::GitEnvironmentPolicy,
) -> Result<bool, Error> {
    hooks::hook_mentions(repo, environment, HookName::PrePush, &LFS_CALLS)
}
