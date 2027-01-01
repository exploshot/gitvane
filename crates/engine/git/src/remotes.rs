use std::collections::{BTreeMap, BTreeSet};
use std::{
    borrow::Cow,
    cell::{Cell, RefCell},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use git2::{
    AutotagOption, Branch, Direction, ErrorCode, FetchOptions, FetchPrune, IntoCString, ObjectType,
    Oid, ProxyOptions, PushOptions, Remote, RemoteCallbacks, RemoteHead, RemoteRedirect,
    RemoteUpdateFlags, Repository, TreeWalkMode,
};
use shared_errors::{
    AccessRefusal, AutomaticFetchQuestion, AutomaticFetchRefusal, DispatchPhase, Error,
    PushRejection, StackRejection,
};
use shared_types::remote_clone::CloneUrl;
use shared_types::{
    automatic_fetch::{AutomaticFetchChoice, AutomaticFetchStatus},
    branch_push_ref,
};

use crate::partial_history::complete_from_local;
use crate::promisor::{PushContents, fetch_for_push, is_partial};
use crate::pull_request_branch::PULL_REQUEST_REMOTE_KEY;
use crate::wildmatch::{WildOptions, wildmatch};
use crate::{
    GitEnvironmentPolicy,
    credentials::{CredentialSource, RemoteIdentity, RemoteIntent, RemoteScheme},
    git_environment::{config_values, optional_config},
    lfs_push,
    managed_review::{MAX_ADVERTISED_REFS, MAX_ADVERTISEMENT_BYTES},
    open_change::OpenChange,
    pre_push_hook,
    ref_prefixes::{LOCAL_BRANCH_REF_PREFIX, REMOTE_BRANCH_REF_PREFIX},
    ref_write::strip_prefix_ignore_case,
    remote_address::{displayed_url, validated_remote_url},
    remote_guard::{
        CredentialAttempts, FirstSeen, bounded_push_rejections, certificate_pin,
        classify_remote_error, credential_request, into_cred, is_scp_like_remote_url,
        sanitized_rejected_ref_name, scrub_userinfo, scrubbed_detail, url_without_userinfo,
        validated_fetch_refspec, validated_push_refspec,
    },
    repository::{git_err, open_repository, open_repository_path},
    review_branches::PRIVATE_REF_PREFIX,
    validation::canonical_input_path,
    watch_paths::WORKTREE_METADATA_DIRECTORY,
};

#[path = "remote_urls.rs"]
pub(crate) mod remote_urls;
#[path = "ssh_identity.rs"]
mod ssh_identity;
#[path = "ssh_session.rs"]
mod ssh_session;

pub(crate) use remote_urls::{blob_config_url, is_ssh};
pub(crate) use ssh_identity::ssh_host_name;
pub use ssh_identity::ssh_login_user;
use ssh_session::SshSession;
pub(crate) use ssh_session::{SshContext, run_over_ssh};

const REF_SEPARATOR: char = '/';
const NON_UTF8_REPOSITORY_PATH: &str = "the repository path is not valid UTF-8";
const UNSHALLOW_DEPTH: i32 = i32::MAX;
const UNSHALLOW_CANCELLED: &str = "the fetch of the full history was cancelled";
const HTTP_PREFIX: &str = "http://";
const HTTPS_PREFIX: &str = "https://";
const GIT_PREFIX: &str = "git://";
const BRANCH_CONFIG_PREFIX: &str = "branch.";
const BRANCH_REMOTE_SUFFIX: &str = ".remote";
const BRANCH_PUSH_REMOTE_SUFFIX: &str = ".pushremote";
const BRANCH_PUSH_REMOTE_CANONICAL_SUFFIX: &str = ".pushRemote";
const REMOTE_PUSH_DEFAULT_KEY: &str = "remote.pushdefault";
const REMOTE_PUSH_DEFAULT_CANONICAL_KEY: &str = "remote.pushDefault";
const BRANCH_MERGE_SUFFIX: &str = ".merge";
const BRANCH_REBASE_SUFFIX: &str = ".rebase";
const BRANCH_REBASE_PATTERN: &str = "^branch\\..*\\.rebase$";
const REBASE_INTERACTIVE: &str = "interactive";
const REBASE_INTERACTIVE_SHORT: &str = "i";
const REBASE_MERGES: &str = "merges";
const REBASE_MERGES_SHORT: &str = "m";
const REBASE_PRESERVE: &str = "preserve";
const REBASE_PRESERVE_SHORT: &str = "p";
const BRANCH_REMOTE_PATTERN: &str = "^branch\\..*\\.remote$";
const HEAD_REF_BYTES: &[u8] = b"HEAD";
const MIRROR_SUFFIX: &str = ".mirror";
const SCHEME_SEPARATOR: &str = "://";
pub(crate) const FILE_SCHEME_PREFIX: &str = "file://";
const FORCE_REFSPEC_PREFIX: &str = "+";
const PLAIN_REFSPEC_PREFIX: &str = "";
const NON_FAST_FORWARD_STATUS: &str = "non-fast-forward";
const FETCH_FIRST_STATUS: &str = "fetch first";
const MAX_REMOTE_NAME_LENGTH: usize = 255;
const MAX_BRANCH_NAME_LENGTH: usize = 255;
const INVALID_REMOTE_BRANCH_OID: &str = "expected remote oid is not a full hexadecimal object id";
const REJECTED_PUSH_BRANCH_REQUIRED: &str = "only a rejected push to a branch can be compared";
const INVALID_PUSH_SOURCE: &str = "push source must resolve to a local commit";
const INVALID_EFFECTIVE_REMOTE_URL: &str = "effective remote URL is invalid";
const DELETE_NEGOTIATION_REFUSED: &str = "remote branch deletion negotiation refused";

const OP_REMOTES: &str = "remotes";
const OP_FIND_REMOTE: &str = "find_remote";
const REMOTE_CONFIG_PREFIX: &str = "remote.";
const REMOTE_CONFIG_URL_SUFFIX: &str = ".url";
const REMOTE_CONFIG_PUSH_URL_SUFFIX: &str = ".pushurl";
const URL_CONFIG_PREFIX: &str = "url.";
const URL_CONFIG_INSTEAD_OF_SUFFIX: &str = ".insteadof";
const OP_CONNECT_REMOTE: &str = "connect_remote";
const OP_LIST_REMOTE_HEADS: &str = "list_remote_heads";
const OP_FETCH: &str = "fetch";
const OP_PUSH: &str = "push";
const OP_FIND_LOCAL_BRANCH: &str = "find_local_branch";
const OP_FIND_LOCAL_TAG: &str = "find_local_tag";
const OP_FIND_REMOTE_COMMIT: &str = "find_remote_commit";
const OP_GRAPH_DESCENDANT: &str = "graph_descendant_of";
const OP_BRANCH_NAME_IS_VALID: &str = "branch_name_is_valid";
const OP_REMOTE_TRACKING_SNAPSHOT: &str = "remote_tracking_snapshot";
const OP_FIND_REVIEW_COMMIT: &str = "find_review_commit";
const FULL_REF_PREFIX: &str = "refs/";
const REVIEW_REFSPEC_WILDCARD: char = '*';
const REVIEW_REFSPEC_SEPARATOR: char = ':';
const EMPTY_REVIEW_COMMIT_SET: &str = "review commit set is empty";
const MALFORMED_REVIEW_COMMIT_OID: &str = "review commit oid is not a full hexadecimal object id";
const MALFORMED_REVIEW_SOURCE_REF: &str =
    "review source ref is not a single fully qualified reference";

const INVALID_REMOTE_NAME: &str = "remote name is not a well-formed git remote name";
const INVALID_BRANCH_NAME: &str = "branch name is not a well-formed git branch name";
const INVALID_PUSH_TAG_NAME: &str = "tag name is not a well-formed git tag name";
const INVALID_PUSH_DESTINATION_REF: &str =
    "push destination is not a well-formed full git reference";
const MAX_PUSH_DESTINATION_REF_LENGTH: usize = 1024;
const REFSPEC_REQUIRED: &str = "fetch requires at least one explicit refspec";
const FETCH_HEAD_FILE: &str = "FETCH_HEAD";
const CORE_SSH_COMMAND_KEY: &str = "core.sshcommand";
const CORE_ASKPASS_KEY: &str = "core.askpass";
const CORE_GIT_PROXY_KEY: &str = "core.gitproxy";
const CREDENTIAL_HELPER_PREFIX: &str = "credential.";
const CREDENTIAL_HELPER_SUFFIX: &str = ".helper";
const PROTOCOL_EXT_PREFIX: &str = "protocol.ext.";
const REMOTE_PROXY_SUFFIX: &str = ".proxy";
const SKIP_FETCH_SUFFIXES: [&str; 2] = [".skipFetchAll", ".skipDefaultUpdate"];
const OP_AUTOMATIC_FETCH_STATUS: &str = "automatic_fetch_status";
const FETCH_CHECKED_OUT_BRANCH_REFUSED: &str =
    "fetch refspec would overwrite the checked-out branch";
const REFSPEC_DESTINATION_SEPARATOR: char = ':';
const REFSPEC_FORCE_PREFIX: char = '+';
const REFSPEC_NEGATIVE_PREFIX: char = '^';
const REFSPEC_WILDCARD: char = '*';
const ADVERTISED_REF_NAME_INVALID: &str = "remote advertised a reference name that is not UTF-8";
const NON_UTF8_REMOTE_NAME: &str = "remote name is not UTF-8";
const NON_UTF8_REMOTE_URL: &str = "remote URL is not UTF-8";
const BRANCH_WITHOUT_TARGET: &str = "local branch does not resolve to a commit";
const PUSH_REF_WITHOUT_TARGET: &str = "local push reference does not resolve to an object";
const LOCAL_TAG_REF_PREFIX: &str = "refs/tags/";
const TAG_OPT_SUFFIX: &str = ".tagOpt";
const PRUNE_CONFIG_SUFFIX: &str = ".prune";
const FETCH_PRUNE_CONFIG: &str = "fetch.prune";
const FETCH_CONFIG_SUFFIX: &str = ".fetch";
const TAG_OPT_ALL: &str = "--tags";
const TAG_OPT_NONE: &str = "--no-tags";
const INVALID_TAG_OPT: &str = "remote tagOpt must be --tags or --no-tags";
const AMBIGUOUS_PUSH_SOURCE: &str = "push source names both a local branch and a tag";
const AMBIGUOUS_PUSH_DESTINATION: &str = "push destination names both a remote branch and a tag";
const PUSH_TAG_ALREADY_EXISTS: &str = "already exists";
const PUSH_TAG_WITHOUT_ANNOTATION: &str = "already exists as the bare commit without the tag \
    message and signature; only a push that expects that commit replaces it";
const LOCAL_REMOTE_WITHOUT_CREDENTIALS: &str =
    "a filesystem remote must not be handed network credentials";
const LOCAL_REMOTE_UNRESOLVABLE: &str = "filesystem remote path cannot be resolved";
const CREDENTIAL_CALLBACK_FAILED: &str = "remote authentication required";
pub const REMOTE_SHOW_CREDENTIALS_REQUIRED: &str = copy::CREDENTIALS_REQUIRED;
const REMOTE_EXISTS_EXIT: u8 = 3;
const REMOTE_UNAVAILABLE_EXIT: u8 = 128;
const REMOTE_SHOW_OPERATION: &str = "remote_show";
const REMOTE_MUTATION_OPERATION: &str = "remote_mutation";
const REMOVE_COMMAND: &str = "remove";
const RENAME_COMMAND: &str = "rename";
const REMOTE_MISSING_EXIT: u8 = 2;
const CONFIG_VALUES_PATTERN: &str = ".*";

const MAX_REMOTE_SHOW_OUTPUT_BYTES: usize = 8 * 1024 * 1024;
const REMOTE_SHOW_TIMEOUT: Duration = Duration::from_secs(30);

pub use shared_types::{
    DeleteRemoteBranchOutcome, DeleteRemoteBranchRequest, FetchOutcome, FetchRequest, LfsAllowance,
    PushOutcome, PushRefspecRequest, PushRequest, RefUpdate, RemoteEntry,
};

struct PushTarget<'a> {
    remote_name: &'a str,
    source_branch: &'a str,
    destination_branch: &'a str,
    expected_oid: Option<Oid>,
    expected_local_oid: Option<Oid>,
    allow_non_branch_source: bool,
    skip_lfs_push: bool,
    no_verify: bool,
    lfs_allowed: &'a [LfsAllowance],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemotePushUrl {
    pub name: String,
    pub sanitized_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RemoteShowOutcome {
    pub stdout: String,
    pub stderr: String,
    pub exit_code: u8,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct RemoteMutationOutcome {
    pub stdout: String,
    pub stderr: String,
    pub exit_code: u8,
}

pub fn add_remote(repo_path: &str, name: &str, url: &str) -> Result<RemoteMutationOutcome, Error> {
    validated_remote_name(name)?;
    validated_remote_url(url)?;
    let repo = open_repository(repo_path)?;
    let fault = |error| git_err(REMOTE_MUTATION_OPERATION, error);
    let config = repo.config().map_err(fault)?;
    let mut entries = config.entries(None).map_err(fault)?;
    while let Some(entry) = entries.next() {
        let entry = entry.map_err(fault)?;
        if matches!(entry.level(), git2::ConfigLevel::Local | git2::ConfigLevel::Worktree)
            && is_remote_key(entry.name().map_err(fault)?, name)
        {
            return Ok(RemoteMutationOutcome {
                stdout: String::new(),
                stderr: copy::duplicate(&scrub_userinfo(name)),
                exit_code: REMOTE_EXISTS_EXIT,
            });
        }
    }
    let change = OpenChange::begin(REMOTE_MUTATION_OPERATION)?;
    repo.set_config(&config.open_level(git2::ConfigLevel::Local).map_err(fault)?).map_err(fault)?;
    repo.remote(name, url).map_err(fault)?;
    change.complete();
    Ok(RemoteMutationOutcome { stdout: String::new(), stderr: String::new(), exit_code: 0 })
}

pub fn remove_remote(
    repo_path: &str,
    name: &str,
    environment: GitEnvironmentPolicy,
) -> Result<RemoteMutationOutcome, Error> {
    validated_remote_name(name)?;
    mutate_remote(repo_path, &[REMOVE_COMMAND, name], environment)
}

pub fn rename_remote(
    repo_path: &str,
    old_name: &str,
    new_name: &str,
    environment: GitEnvironmentPolicy,
) -> Result<RemoteMutationOutcome, Error> {
    validated_remote_name(old_name)?;
    validated_remote_name(new_name)?;
    mutate_remote(repo_path, &[RENAME_COMMAND, old_name, new_name], environment)
}

pub fn set_remote_url(
    repo_path: &str,
    name: &str,
    url: &str,
) -> Result<RemoteMutationOutcome, Error> {
    validated_remote_name(name)?;
    validated_remote_url(url)?;
    let repo = open_repository(repo_path)?;
    let config = repo.config().map_err(remote_mutation_fault)?;
    if !remote_config_entries(&config)?.iter().any(|(key, _)| is_remote_key(key, name)) {
        return Ok(missing_remote(name));
    }
    let change = OpenChange::begin(REMOTE_MUTATION_OPERATION)?;
    repo.remote_set_url(name, url).map_err(remote_mutation_fault)?;
    change.complete();
    Ok(remote_mutation_outcome(0, String::new()))
}

fn missing_remote(name: &str) -> RemoteMutationOutcome {
    remote_mutation_outcome(REMOTE_MISSING_EXIT, format!("error: No such remote: '{name}'\n"))
}

fn mutate_remote(
    repo_path: &str,
    arguments: &[&str],
    environment: GitEnvironmentPolicy,
) -> Result<RemoteMutationOutcome, Error> {
    let repo = crate::caller_config::open(repo_path, environment)?;
    let (operation, rest) =
        arguments.split_first().ok_or_else(|| remote_mutation_error("missing remote operation"))?;
    let (old, rest) =
        rest.split_first().ok_or_else(|| remote_mutation_error("missing remote name"))?;
    let new = match (*operation, rest) {
        (REMOVE_COMMAND, []) => None,
        (RENAME_COMMAND, [new]) => Some(*new),
        _ => return Err(remote_mutation_error("invalid remote operation")),
    };
    let config = repo.config().map_err(remote_mutation_fault)?;
    let entries = remote_config_entries(&config)?;
    if !entries.iter().any(|(key, _)| is_remote_key(key, old)) {
        return Ok(missing_remote(old));
    }
    if let Some(new) = new {
        if entries.iter().any(|(key, _)| is_remote_key(key, new)) {
            return Ok(remote_mutation_outcome(
                REMOTE_EXISTS_EXIT,
                copy::duplicate(&scrub_userinfo(new)),
            ));
        }
        if *old == new {
            return Ok(remote_mutation_outcome(0, String::new()));
        }
    }
    let change = OpenChange::begin(REMOTE_MUTATION_OPERATION)?;
    let mut edit = RemoteConfigEdit::open(&repo)?;
    edit_remote_config(edit.staged.path(), old, new)?;
    let remote = repo.find_remote(old).map_err(remote_mutation_fault)?;
    let other_remotes = repo.remotes().map_err(remote_mutation_fault)?;
    let others = other_remotes
        .iter()
        .map(|name| {
            let name = name.map_err(remote_mutation_fault)?;
            if name == *old {
                Ok(None)
            } else {
                repo.find_remote(name).map(Some).map_err(remote_mutation_fault)
            }
        })
        .collect::<Result<Vec<_>, Error>>()?;
    let mut changes = Vec::new();
    let old_refs = format!("refs/remotes/{old}/");
    let new_refs = new.map(|new| format!("refs/remotes/{new}/"));
    for reference in repo.references().map_err(remote_mutation_fault)? {
        let reference = reference.map_err(remote_mutation_fault)?;
        let name = reference.name().map_err(remote_mutation_fault)?.to_owned();
        let selected = match new {
            Some(_) => name.starts_with(&old_refs),
            None => {
                !name.starts_with(LOCAL_BRANCH_REF_PREFIX)
                    && remote
                        .refspecs()
                        .any(|spec| spec.direction() == Direction::Fetch && spec.dst_matches(&name))
                    && !others.iter().flatten().any(|remote| {
                        remote.refspecs().any(|spec| {
                            spec.direction() == Direction::Fetch && spec.dst_matches(&name)
                        })
                    })
            }
        };
        if selected {
            let destination =
                new_refs.as_ref().map(|prefix| format!("{prefix}{}", &name[old_refs.len()..]));
            let symbolic =
                reference.symbolic_target().map_err(remote_mutation_fault)?.map(str::to_owned);
            let target = reference.target();
            changes.push((name, destination, target, symbolic));
        }
    }
    let signature = if new.is_some() && !changes.is_empty() {
        Some(crate::operation_state::reflog_identity(&repo, environment)?)
    } else {
        None
    };
    let mut transaction =
        crate::ref_transaction::transaction(&repo, environment, REMOTE_MUTATION_OPERATION)?;
    let mut names = BTreeSet::new();
    for (old, new, _, _) in &changes {
        names.insert(old.as_str());
        if let Some(new) = new {
            names.insert(new.as_str());
        }
    }
    for name in names {
        transaction.lock_ref(name)?;
    }
    for (old, new, target, symbolic) in &changes {
        let current = repo.find_reference(old).map_err(remote_mutation_fault)?;
        if current.target() != *target
            || current.symbolic_target().map_err(remote_mutation_fault)? != symbolic.as_deref()
        {
            return Err(remote_mutation_error(
                "remote reference changed while preparing transaction",
            ));
        }
        if let Some(new) = new {
            let message = format!("remote: renamed {old} to {new}");
            match repo.find_reference(new) {
                Ok(_) => {
                    return Err(remote_mutation_error(
                        "destination remote reference already exists",
                    ));
                }
                Err(error) if error.code() == ErrorCode::NotFound => {}
                Err(error) => return Err(remote_mutation_fault(error)),
            }
            if let Some(target) = target {
                transaction.set_target(new, *target, signature.as_ref(), &message)?;
            }
            if repo.reference_has_log(old).map_err(remote_mutation_fault)? {
                transaction.set_reflog(old, repo.reflog(old).map_err(remote_mutation_fault)?)?;
            }
        }
    }
    for (old, new, _, symbolic) in &changes {
        if let (Some(new), Some(symbolic)) = (new, symbolic) {
            let message = format!("remote: renamed {old} to {new}");
            let target = match symbolic.strip_prefix(&old_refs) {
                Some(suffix) => format!(
                    "{}{suffix}",
                    new_refs
                        .as_ref()
                        .ok_or_else(|| remote_mutation_error("missing renamed namespace"))?
                ),
                None => symbolic.clone(),
            };
            transaction.set_symbolic_target(new, &target, signature.as_ref(), &message)?;
        }
        transaction.remove(old)?;
    }
    let transaction = transaction.prepare()?;
    if let Err(error) = edit.publish() {
        return Err(transaction.abort(error));
    }
    if let Err(error) = transaction.finish() {
        return Err(crate::worktrees::with_rollback(error, edit.restore()));
    }
    for (old, new, _, symbolic) in &changes {
        let Some(new) = new else {
            continue;
        };
        let message = format!("remote: renamed {old} to {new}");
        let has_log = repo.reference_has_log(old).map_err(remote_mutation_fault)?;
        if has_log {
            repo.reflog_rename(old, new).map_err(remote_mutation_fault)?;
        }
        if has_log || symbolic.is_some() {
            let mut log = repo.reflog(new).map_err(remote_mutation_fault)?;
            let signature = signature
                .as_ref()
                .ok_or_else(|| remote_mutation_error("remote rename has no reflog identity"))?;
            let target = repo.refname_to_id(new).map_err(remote_mutation_fault)?;
            log.append(target, signature, Some(&message)).map_err(remote_mutation_fault)?;
            log.write().map_err(remote_mutation_fault)?;
        }
    }
    change.complete();
    Ok(remote_mutation_outcome(0, String::new()))
}

fn remote_mutation_outcome(exit_code: u8, stderr: String) -> RemoteMutationOutcome {
    RemoteMutationOutcome { stdout: String::new(), stderr: scrub_userinfo(&stderr), exit_code }
}

fn remote_mutation_fault(error: git2::Error) -> Error {
    git_err(REMOTE_MUTATION_OPERATION, error)
}

fn remote_mutation_error(detail: &str) -> Error {
    Error::Git { operation: REMOTE_MUTATION_OPERATION, detail: detail.to_owned() }
}

fn is_remote_key(key: &str, remote: &str) -> bool {
    key.strip_prefix(REMOTE_CONFIG_PREFIX)
        .and_then(|key| key.rsplit_once('.'))
        .is_some_and(|(name, _)| name == remote)
}

fn remote_config_entries(config: &git2::Config) -> Result<Vec<(String, Option<String>)>, Error> {
    let mut entries = config.entries(None).map_err(remote_mutation_fault)?;
    let mut values = Vec::new();
    while let Some(entry) = entries.next() {
        let entry = entry.map_err(remote_mutation_fault)?;
        values.push((
            entry.name().map_err(remote_mutation_fault)?.to_owned(),
            if entry.has_value() {
                Some(entry.value().map_err(remote_mutation_fault)?.to_owned())
            } else {
                None
            },
        ));
    }
    Ok(values)
}

fn edit_remote_config(path: &std::path::Path, old: &str, new: Option<&str>) -> Result<(), Error> {
    let mut config = git2::Config::open(path).map_err(remote_mutation_fault)?;
    let entries = remote_config_entries(&config)?;
    let mut detached = BTreeSet::new();
    for (key, value) in &entries {
        if key.starts_with(BRANCH_CONFIG_PREFIX)
            && key.ends_with(BRANCH_REMOTE_SUFFIX)
            && value.as_deref() == Some(old)
            && new.is_none()
        {
            detached.insert(key.trim_end_matches(BRANCH_REMOTE_SUFFIX).to_owned());
        }
    }
    for (key, value) in &entries {
        if (key == REMOTE_PUSH_DEFAULT_KEY
            || (key.starts_with(BRANCH_CONFIG_PREFIX)
                && (key.ends_with(BRANCH_REMOTE_SUFFIX)
                    || key.ends_with(BRANCH_PUSH_REMOTE_SUFFIX))))
            && value.as_deref() == Some(old)
        {
            let canonical_key = if key == REMOTE_PUSH_DEFAULT_KEY {
                REMOTE_PUSH_DEFAULT_CANONICAL_KEY.to_owned()
            } else if let Some(branch) = key.strip_suffix(BRANCH_PUSH_REMOTE_SUFFIX) {
                format!("{branch}{BRANCH_PUSH_REMOTE_CANONICAL_SUFFIX}")
            } else {
                key.clone()
            };
            match new {
                Some(new) => config.set_str(&canonical_key, new),
                None => config.remove_multivar(&canonical_key, CONFIG_VALUES_PATTERN),
            }
            .map_err(remote_mutation_fault)?;
        } else if detached.iter().any(|branch| key == &format!("{branch}.merge")) {
            config.remove_multivar(key, CONFIG_VALUES_PATTERN).map_err(remote_mutation_fault)?;
        }
    }
    let empty_branch_sections: BTreeSet<String> = if new.is_none() {
        let remaining = remote_config_entries(&config)?;
        detached
            .iter()
            .filter(|branch| {
                let prefix = format!("{branch}.");
                !remaining.iter().any(|(key, _)| key.starts_with(&prefix))
            })
            .cloned()
            .collect()
    } else {
        BTreeSet::new()
    };
    let fetch_destination_updates = match new {
        Some(new) => {
            let key = format!("remote.{old}.fetch");
            let old_destination = format!(":refs/remotes/{old}/");
            let new_destination = format!(":refs/remotes/{new}/");
            config_values(&config, &key)?
                .into_iter()
                .filter(|value| value.contains(&old_destination))
                .map(|value| {
                    let replacement = value.replace(&old_destination, &new_destination);
                    (value, replacement)
                })
                .collect::<Vec<_>>()
        }
        None => Vec::new(),
    };
    drop(config);
    let text =
        std::fs::read_to_string(path).map_err(|error| remote_mutation_error(&error.to_string()))?;
    let mut sections = Vec::new();
    let mut offset = 0;
    let mut continued = false;
    for line in text.split_inclusive('\n') {
        if !continued && line.trim_start().starts_with('[') {
            sections.push((offset, remote_section_name(line)?));
        }
        continued =
            line.trim_end_matches('\n').bytes().rev().take_while(|byte| *byte == b'\\').count() % 2
                != 0;
        offset += line.len();
    }
    sections.push((text.len(), String::new()));
    let wanted = format!("remote.{old}");
    let mut result = Vec::new();
    let mut copied = 0;
    let mut found = false;
    for pair in sections.windows(2) {
        let ((start, section), (end, _)) = (&pair[0], &pair[1]);
        if section == &wanted {
            found = true;
            result.extend_from_slice(&text.as_bytes()[copied..*start]);
            if let Some(new) = new {
                let block = &text[*start..*end];
                let header_end = remote_section_header_end(block)?;
                let escaped = new.replace('\\', "\\\\").replace('"', "\\\"");
                result.extend_from_slice(format!("[remote \"{escaped}\"]").as_bytes());
                let body = block[header_end..].to_owned();
                let body = relocate_fetch_updates(&body, &fetch_destination_updates);
                result.extend_from_slice(body.as_bytes());
            }
            copied = *end;
        } else if empty_branch_sections.contains(section) {
            result.extend_from_slice(&text.as_bytes()[copied..*start]);
            copied = *end;
        }
    }
    if !found {
        return Err(remote_mutation_error("remote is not defined in the repository configuration"));
    }
    result.extend_from_slice(&text.as_bytes()[copied..]);
    std::fs::write(path, result).map_err(|error| remote_mutation_error(&error.to_string()))?;
    Ok(())
}

fn remote_section_name(line: &str) -> Result<String, Error> {
    let end = remote_section_header_end(line)?;
    let text = format!("{}\n gitvanesectionmarker = true\n", &line[..end]);
    let config = git2::Config::create_from_str(&text).map_err(remote_mutation_fault)?;
    let entries = remote_config_entries(&config)?;
    let [(key, _)] = entries.as_slice() else {
        return Err(remote_mutation_error("invalid remote configuration section"));
    };
    key.strip_suffix(".gitvanesectionmarker")
        .map(str::to_owned)
        .ok_or_else(|| remote_mutation_error("invalid remote configuration section"))
}

const FETCH_CONFIG_KEY: &str = "fetch";

// git moves a rewritten `fetch` value to the end of the section, past keys like
// `pushurl`; match that on rename instead of replacing in place.
fn relocate_fetch_updates(body: &str, updates: &[(String, String)]) -> String {
    if updates.is_empty() {
        return body.to_owned();
    }
    let mut kept = String::with_capacity(body.len());
    let mut appended = Vec::new();
    for line in body.split_inclusive('\n') {
        let matched = fetch_value_in_line(line)
            .and_then(|parsed| updates.iter().find(|(old_value, _)| *old_value == parsed));
        match matched {
            Some((_, new_value)) => {
                let trimmed = line.trim_start();
                let indent = &line[..line.len() - trimmed.len()];
                appended.push(format!("{indent}{FETCH_CONFIG_KEY} = {new_value}\n"));
            }
            None => kept.push_str(line),
        }
    }
    // The matched lines were cut out above; without their own trailing newline,
    // appending would run the next value onto the same line.
    if !appended.is_empty() && !kept.is_empty() && !kept.ends_with('\n') {
        kept.push('\n');
    }
    for line in &appended {
        kept.push_str(line);
    }
    kept
}

// git reads the key case-insensitively and may see the value quoted or
// commented; reuse its parser so a rename still finds the refspec.
fn fetch_value_in_line(line: &str) -> Option<String> {
    let text = format!("[remote \"gitvanesectionmarker\"]\n{}\n", line.trim_end_matches('\n'));
    let config = git2::Config::create_from_str(&text).ok()?;
    config.get_string("remote.gitvanesectionmarker.fetch").ok()
}

fn remote_section_header_end(text: &str) -> Result<usize, Error> {
    let mut quoted = false;
    let mut escaped = false;
    for (index, byte) in text.bytes().enumerate() {
        if escaped {
            escaped = false;
        } else if byte == b'\\' {
            escaped = true;
        } else if byte == b'"' {
            quoted = !quoted;
        } else if byte == b']' && !quoted {
            return Ok(index + 1);
        } else if byte == b'\n' {
            break;
        }
    }
    Err(remote_mutation_error("invalid remote configuration section"))
}

struct RemoteConfigEdit {
    path: PathBuf,
    lock: PathBuf,
    file: std::fs::File,
    staged: tempfile::NamedTempFile,
    original: Vec<u8>,
    published: Option<Vec<u8>>,
}

impl RemoteConfigEdit {
    fn open(repo: &Repository) -> Result<Self, Error> {
        Self::open_in(repo.commondir())
    }

    fn open_in(directory: &std::path::Path) -> Result<Self, Error> {
        let path = directory.join("config");
        let lock = directory.join("config.lock");
        let metadata = std::fs::symlink_metadata(&path)
            .map_err(|error| remote_mutation_error(&error.to_string()))?;
        if !metadata.is_file() || metadata.file_type().is_symlink() {
            return Err(remote_mutation_error("repository configuration is not a regular file"));
        }
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&lock)
            .map_err(|error| remote_mutation_error(&error.to_string()))?;
        let result = (|| {
            let original =
                std::fs::read(&path).map_err(|error| remote_mutation_error(&error.to_string()))?;
            let mut staged = tempfile::Builder::new()
                .prefix("gitvane-remote-")
                .tempfile_in(directory)
                .map_err(|error| remote_mutation_error(&error.to_string()))?;
            std::io::Write::write_all(&mut staged, &original)
                .map_err(|error| remote_mutation_error(&error.to_string()))?;
            file.set_permissions(metadata.permissions())
                .map_err(|error| remote_mutation_error(&error.to_string()))?;
            Ok((original, staged))
        })();
        match result {
            Ok((original, staged)) => {
                Ok(Self { path, lock, file, staged, original, published: None })
            }
            Err(error) => {
                let cleanup = std::fs::remove_file(lock)
                    .map_err(|error| remote_mutation_error(&error.to_string()));
                Err(crate::worktrees::with_rollback(error, cleanup))
            }
        }
    }

    fn publish(&mut self) -> Result<(), Error> {
        if std::fs::read(&self.path).map_err(|error| remote_mutation_error(&error.to_string()))?
            != self.original
        {
            return Err(remote_mutation_error(
                "repository configuration changed while preparing transaction",
            ));
        }
        let bytes = std::fs::read(self.staged.path())
            .map_err(|error| remote_mutation_error(&error.to_string()))?;
        std::io::Write::write_all(&mut self.file, &bytes)
            .map_err(|error| remote_mutation_error(&error.to_string()))?;
        crate::atomic_write::sync_file(&self.file)
            .map_err(|error| remote_mutation_error(&error.to_string()))?;
        std::fs::rename(&self.lock, &self.path)
            .map_err(|error| remote_mutation_error(&error.to_string()))?;
        self.published = Some(bytes);
        Ok(())
    }

    fn restore(&self) -> Result<(), Error> {
        let expected = self
            .published
            .as_ref()
            .ok_or_else(|| remote_mutation_error("configuration was not published"))?;
        let directory = self
            .path
            .parent()
            .ok_or_else(|| remote_mutation_error("configuration has no directory"))?;
        let mut rollback = Self::open_in(directory)?;
        if &rollback.original != expected {
            return Err(remote_mutation_error("repository configuration changed before rollback"));
        }
        std::fs::write(rollback.staged.path(), &self.original)
            .map_err(|error| remote_mutation_error(&error.to_string()))?;
        rollback.publish()?;
        Ok(())
    }
}

impl Drop for RemoteConfigEdit {
    fn drop(&mut self) {
        if self.published.is_none()
            && let Err(error) = std::fs::remove_file(&self.lock)
        {
            tracing::warn!(%error, "remote configuration lock cleanup failed");
        }
    }
}

pub fn show_remote(
    repo_path: &str,
    name: &str,
    source: &dyn CredentialSource,
    environment: GitEnvironmentPolicy,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<RemoteShowOutcome, Error> {
    let started = Instant::now();
    let failure = Cell::new(None);
    let bounded = || {
        checkpoint()?;
        if started.elapsed() >= REMOTE_SHOW_TIMEOUT {
            return Err(Error::GitSubprocessTimeout {
                operation: REMOTE_SHOW_OPERATION,
                timeout_milliseconds: REMOTE_SHOW_TIMEOUT.as_millis() as u64,
            });
        }
        Ok(())
    };
    bounded()?;
    let check = || continue_transport(&bounded, &failure);
    let repo = crate::caller_config::open(repo_path, environment)?;
    let config = repo.config().map_err(|error| git_err(REMOTE_SHOW_OPERATION, error))?;
    let mut entries = config
        .entries(Some(BRANCH_REBASE_PATTERN))
        .map_err(|error| git_err(REMOTE_SHOW_OPERATION, error))?;
    let mut stderr = String::new();
    while let Some(entry) = entries.next() {
        bounded()?;
        let entry = entry.map_err(|error| git_err(REMOTE_SHOW_OPERATION, error))?;
        let value = entry.value().map_err(|error| git_err(REMOTE_SHOW_OPERATION, error))?;
        if !matches!(
            value,
            REBASE_INTERACTIVE | REBASE_INTERACTIVE_SHORT | REBASE_MERGES | REBASE_MERGES_SHORT
        ) && git2::Config::parse_bool(value).is_err()
        {
            let key = entry.name().map_err(|error| git_err(REMOTE_SHOW_OPERATION, error))?;
            let branch = key
                .strip_prefix(BRANCH_CONFIG_PREFIX)
                .and_then(|key| key.strip_suffix(BRANCH_REBASE_SUFFIX))
                .ok_or_else(|| Error::Validation { reason: INVALID_BRANCH_NAME.to_owned() })?;
            stderr.push_str(&copy::unhandled_rebase(branch, value));
        }
    }
    let unavailable = |detail| RemoteShowOutcome {
        stdout: String::new(),
        stderr: scrub_userinfo(&format!("{stderr}{detail}")),
        exit_code: REMOTE_UNAVAILABLE_EXIT,
    };
    let mut remote = match repo.find_remote(name) {
        Ok(remote) => remote,
        Err(error) if error.code() == ErrorCode::NotFound => {
            return Ok(unavailable(copy::missing(&scrub_userinfo(name))));
        }
        Err(error) => return Err(git_err(REMOTE_SHOW_OPERATION, error)),
    };
    remote
        .set_advertisement_limits(MAX_ADVERTISEMENT_BYTES, MAX_ADVERTISED_REFS)
        .map_err(|error| git_err(REMOTE_SHOW_OPERATION, error))?;
    let phase_checkpoint = |_| bounded();
    let context = SshContext {
        remote_name: Some(name),
        checkpoint: Some(&phase_checkpoint),
        ..SshContext::new(&repo, environment)
    };
    let url = fetch_url(&remote)?;
    if let Err(error) = filesystem_remote_path(url, Some(remote_base(&repo))) {
        return Ok(unavailable(format!("{error}\n")));
    }
    let session = RemoteSession::open(url, source, RemoteIntent::Fetch, context)?;
    let mut connection = match session.connect(&mut remote, RemoteIntent::Fetch, check) {
        Ok(connection) => connection,
        Err(error) => {
            if let Some(abort) = failure.take() {
                return Err(abort);
            }
            return Ok(unavailable(format!("{error}\n")));
        }
    };
    let stdout = format_remote_show(&repo, connection.remote(), name, &bounded);
    drop(connection);
    session.authenticated()?;
    bounded()?;
    let stdout = stdout?;
    if stdout.len().saturating_add(stderr.len()) > MAX_REMOTE_SHOW_OUTPUT_BYTES {
        return Err(Error::OutputLimitExceeded {
            operation: REMOTE_SHOW_OPERATION,
            limit: MAX_REMOTE_SHOW_OUTPUT_BYTES,
        });
    }
    Ok(RemoteShowOutcome {
        stdout: scrub_userinfo(&stdout),
        stderr: scrub_userinfo(&stderr),
        exit_code: 0,
    })
}

pub(crate) fn continue_transport(
    checkpoint: &dyn Fn() -> Result<(), Error>,
    failure: &Cell<Option<Error>>,
) -> bool {
    checkpoint().map_err(|error| failure.set(Some(error))).is_ok()
}

#[path = "remote_git.rs"]
mod copy;
use copy::*;

fn short(name: &str) -> &str {
    if let Some(branch) = name.strip_prefix(LOCAL_BRANCH_REF_PREFIX) { branch } else { name }
}
fn rows(output: &mut String, title: &str, values: &BTreeMap<String, String>) {
    if !values.is_empty() {
        output.push_str(title);
    }
    let width = values.keys().fold(0, |width, name| width.max(name.len()));
    for (name, state) in values {
        let width = width - name.len() + name.chars().count();
        output.push_str(&format!("    {name:width$} {state}\n"));
    }
}

fn format_remote_show(
    repo: &Repository,
    remote: &Remote<'_>,
    name: &str,
    checkpoint: &dyn Fn() -> Result<(), Error>,
) -> Result<String, Error> {
    let fault = |error| git_err(REMOTE_SHOW_OPERATION, error);
    let config = repo.config().map_err(fault)?;
    let mut output =
        format!("{REMOTE} {name}\n{FETCH}: {}\n", url_without_userinfo(fetch_url(remote)?));
    let mut push_urls = config
        .multivar(&format!("{REMOTE_CONFIG_PREFIX}{name}{REMOTE_CONFIG_PUSH_URL_SUFFIX}"), None)
        .map_err(fault)?;
    let mut push_count = 0;
    while let Some(entry) = push_urls.next() {
        let rewritten =
            repo.remote_anonymous(entry.map_err(fault)?.value().map_err(fault)?).map_err(fault)?;
        output.push_str(&format!("{PUSH}: {}\n", url_without_userinfo(fetch_url(&rewritten)?)));
        push_count += 1;
    }
    if push_count == 0 {
        output.push_str(&format!("{PUSH}: {}\n", url_without_userinfo(push_url(remote)?)));
    }
    let advertised = remote.list().map_err(fault)?;
    let mut heads = BTreeMap::new();
    for head in advertised {
        let name = advertised_head_name(head)?;
        if git2::Reference::is_valid_name(name) {
            heads.insert(name, head.oid());
        }
    }
    let mut local = BTreeMap::new();
    for reference in repo.references().map_err(fault)? {
        checkpoint()?;
        let reference = reference.map_err(fault)?;
        if reference.symbolic_target().map_err(fault)?.is_none() {
            local.insert(reference.name().map_err(fault)?.to_owned(), reference);
        }
    }
    let mut candidates = Vec::new();
    if let Some(head) = advertised.iter().find(|head| head.name_bytes() == Some(HEAD_REF_BYTES)) {
        let target =
            head.symref_target_bytes().map(std::str::from_utf8).transpose().map_err(|_| {
                Error::Validation { reason: ADVERTISED_REF_NAME_INVALID.to_owned() }
            })?;
        for (name, oid) in &heads {
            if name.starts_with(LOCAL_BRANCH_REF_PREFIX)
                && (target == Some(*name) || target.is_none() && *oid == head.oid())
            {
                candidates.push(short(name));
            }
        }
    }
    output.push_str(&match candidates.as_slice() {
        [] => UNKNOWN_HEAD.to_owned(),
        [name] => format!("{HEAD}: {name}\n"),
        names => format!("{AMBIGUOUS_HEAD}    {}\n", names.join("\n    ")),
    });
    let mut branches = BTreeMap::new();
    let specs: Vec<_> =
        remote.refspecs().filter(|spec| spec.direction() == Direction::Fetch).collect();
    for branch in heads.keys() {
        checkpoint()?;
        for spec in &specs {
            if spec.src_matches(branch) {
                let destination = spec.transform(branch).map_err(fault)?;
                let destination = destination.as_str().map_err(fault)?;
                let state = if local.contains_key(destination) {
                    TRACKED.to_owned()
                } else {
                    format!("{NEW}{name})")
                };
                branches.insert(short(branch).to_owned(), state);
            }
        }
    }
    for reference_name in local.keys() {
        checkpoint()?;
        for spec in &specs {
            if spec.dst_matches(reference_name) {
                let source = spec.rtransform(reference_name).map_err(fault)?;
                let source = source.as_str().map_err(fault)?;
                if !heads.contains_key(source) {
                    branches.insert(short(reference_name).to_owned(), STALE.to_owned());
                }
            }
        }
    }
    rows(&mut output, if branches.len() == 1 { REMOTE_BRANCH } else { REMOTE_BRANCHES }, &branches);
    let mut pull = BTreeMap::new();
    let mut entries = config.entries(Some(BRANCH_REMOTE_PATTERN)).map_err(fault)?;
    while let Some(entry) = entries.next() {
        let entry = entry.map_err(fault)?;
        if entry.value().map_err(fault)? != name {
            continue;
        }
        let key = entry.name().map_err(fault)?;
        let branch = key
            .strip_prefix(BRANCH_CONFIG_PREFIX)
            .and_then(|key| key.strip_suffix(BRANCH_REMOTE_SUFFIX))
            .ok_or_else(|| Error::Validation { reason: INVALID_BRANCH_NAME.to_owned() })?;
        match config.get_string(&format!("{BRANCH_CONFIG_PREFIX}{branch}{BRANCH_MERGE_SUFFIX}")) {
            Ok(merge) => {
                let rebase = format!("{BRANCH_CONFIG_PREFIX}{branch}{BRANCH_REBASE_SUFFIX}");
                let verb = match config.get_string(&rebase) {
                    Ok(value) => match value.as_str() {
                        REBASE_INTERACTIVE | REBASE_INTERACTIVE_SHORT => REBASE_INTERACTIVELY,
                        REBASE_MERGES | REBASE_MERGES_SHORT => REBASE_WITH_MERGES,
                        _ if git2::Config::parse_bool(&value).is_ok_and(|value| value) => REBASE,
                        _ => MERGE,
                    },
                    Err(error) if error.code() == ErrorCode::NotFound => MERGE,
                    Err(error) => return Err(fault(error)),
                };
                pull.insert(branch.to_owned(), format!("{verb} {}", short(&merge)));
            }
            Err(error) if error.code() == ErrorCode::NotFound => {}
            Err(error) => return Err(fault(error)),
        }
    }
    rows(&mut output, if pull.len() == 1 { PULL_BRANCH } else { PULL_BRANCHES }, &pull);
    let mirror = config.get_bool(&format!("{REMOTE_CONFIG_PREFIX}{name}{MIRROR_SUFFIX}"));
    if optional_config(mirror, REMOTE_SHOW_OPERATION)? == Some(true) {
        output.push_str(MIRROR);
        return Ok(output);
    }
    let odb = repo.odb().map_err(fault)?;
    let mut pushes = Vec::new();
    let push_specs: Vec<_> =
        remote.refspecs().filter(|spec| spec.direction() == Direction::Push).collect();
    for (branch_ref, branch) in
        local.iter().filter(|(name, _)| name.starts_with(LOCAL_BRANCH_REF_PREFIX))
    {
        checkpoint()?;
        let oid = branch.peel_to_commit().map_err(fault)?.id();
        let mut destinations = Vec::new();
        if push_specs.is_empty() {
            if heads.contains_key(branch_ref.as_str()) {
                destinations.push((branch_ref.to_owned(), false));
            }
        } else {
            for spec in &push_specs {
                if spec.src_matches(branch_ref) {
                    let target = spec.transform(branch_ref).map_err(fault)?;
                    destinations
                        .push((target.as_str().map_err(fault)?.to_owned(), spec.is_force()));
                }
            }
        }
        for (destination, force) in destinations {
            let state = match heads.get(destination.as_str()) {
                None => CREATE,
                Some(remote_oid) if *remote_oid == oid => UP_TO_DATE,
                Some(remote_oid)
                    if odb.exists(*remote_oid)
                        && repo.graph_descendant_of(oid, *remote_oid).map_err(fault)? =>
                {
                    FAST_FORWARD
                }
                Some(_) => OUT_OF_DATE,
            };
            let source = short(branch_ref).to_owned();
            pushes.push((source, short(&destination).to_owned(), force, state));
        }
    }
    pushes.sort();
    if !pushes.is_empty() {
        output.push_str(if pushes.len() == 1 { PUSH_REF } else { PUSH_REFS });
        let width = pushes.iter().fold(0, |width, (name, _, _, _)| width.max(name.len()));
        let width2 = pushes.iter().fold(0, |width, (_, name, _, _)| width.max(name.len()));
        for (name, destination, force, state) in pushes {
            let width = width - name.len() + name.chars().count();
            let width2 = width2 - destination.len() + destination.chars().count();
            let verb = if force { FORCE } else { PUSHES };
            output.push_str(&format!(
                "    {name:width$} {verb} {TO} {destination:width2$} ({state})\n"
            ));
        }
    }
    Ok(output)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteTrackingSnapshot {
    pub remote_ref_name: String,
    pub sanitized_remote_url: String,
    pub source_branch: String,
    pub observed_oid: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RemoteTrackingSnapshotOutcome {
    Snapshot(RemoteTrackingSnapshot),
    InvalidReference,
    MissingRemote,
}

pub(crate) enum RemoteEndpoint {
    Network(RemoteIdentity),
    Local,
    Anonymous,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportCheckpointPhase {
    BeforeDispatch,
    FetchBeforeTipUpdate,
    FetchBeforeLocalBranchUpdate,
    PushBeforeUpload,
}

pub(crate) struct RemoteSession<'a> {
    endpoint: RemoteEndpoint,
    url: String,
    source: &'a dyn CredentialSource,
    failure: FirstSeen<Error>,
    observed_username: FirstSeen<String>,
    attempts: CredentialAttempts,
    ssh: Option<SshSession<'a>>,
}

fn access_refusal(allowed: git2::CredentialType) -> Option<AccessRefusal> {
    if allowed.contains(git2::CredentialType::ACCESS_DENIED) {
        Some(AccessRefusal::Denied)
    } else if allowed.contains(git2::CredentialType::ACCESS_NOT_FOUND) {
        Some(AccessRefusal::NotFound)
    } else {
        None
    }
}

impl<'a> RemoteSession<'a> {
    pub(crate) fn credential_attempted(&self) -> bool {
        self.ssh.is_some() || !self.attempts.is_empty()
    }

    pub(crate) fn open(
        url: &str,
        source: &'a dyn CredentialSource,
        intent: RemoteIntent,
        context: SshContext<'_, 'a>,
    ) -> Result<Self, Error> {
        let mut session = Self::classifier(url, source, context.repo.map(remote_base))?;
        session.ssh = match &session.endpoint {
            RemoteEndpoint::Anonymous if intent == RemoteIntent::Push => {
                return Err(Error::Validation { reason: INVALID_EFFECTIVE_REMOTE_URL.to_owned() });
            }
            RemoteEndpoint::Network(identity) if identity.scheme() == RemoteScheme::Ssh => {
                Some(SshSession::open(url, source, intent, context)?)
            }
            _ => None,
        };
        Ok(session)
    }

    pub(crate) fn classifier(
        url: &str,
        source: &'a dyn CredentialSource,
        base: Option<&Path>,
    ) -> Result<Self, Error> {
        let endpoint = if url.starts_with(HTTP_PREFIX) || url.starts_with(GIT_PREFIX) {
            let parsed = url::Url::parse(url).map_err(|_| Error::Validation {
                reason: INVALID_EFFECTIVE_REMOTE_URL.to_owned(),
            })?;
            if !parsed.username().is_empty()
                || parsed.password().is_some()
                || url.chars().any(char::is_control)
            {
                return Err(Error::Validation { reason: INVALID_EFFECTIVE_REMOTE_URL.to_owned() });
            }
            RemoteEndpoint::Anonymous
        } else {
            classify_remote_url(url, base)?
        };
        Ok(Self {
            endpoint,
            url: url.to_owned(),
            source,
            failure: FirstSeen::default(),
            observed_username: FirstSeen::default(),
            attempts: CredentialAttempts::default(),
            ssh: None,
        })
    }

    pub(crate) fn release(&self) -> Result<(), Error> {
        match &self.ssh {
            Some(ssh) => ssh.release(),
            None => Ok(()),
        }
    }

    pub(crate) fn authenticated(&self) -> Result<(), Error> {
        self.release()?;
        self.source.authenticated();
        Ok(())
    }

    fn identity(&self) -> Option<&RemoteIdentity> {
        match &self.endpoint {
            RemoteEndpoint::Network(identity) => Some(identity),
            RemoteEndpoint::Local | RemoteEndpoint::Anonymous => None,
        }
    }

    pub(crate) fn connect<'repo, 'connection, F: FnMut() -> bool>(
        &self,
        remote: &'connection mut Remote<'repo>,
        intent: RemoteIntent,
        check: F,
    ) -> Result<git2::RemoteConnection<'repo, 'connection, '_>, Error> {
        let direction =
            if intent == RemoteIntent::Fetch { Direction::Fetch } else { Direction::Push };
        let (callbacks, proxy) = self.connection_options(remote, intent)?;
        remote
            .connect_auth_with_checkpoint(
                direction,
                Box::new(callbacks),
                proxy,
                RemoteRedirect::None,
                check,
            )
            .map_err(|error| self.error(OP_CONNECT_REMOTE, error))
    }

    pub(crate) fn connection_options(
        &self,
        remote: &Remote<'_>,
        intent: RemoteIntent,
    ) -> Result<(RemoteCallbacks<'_>, ProxyOptions<'_>), Error> {
        let mut proxy = ProxyOptions::new();
        if self.url.starts_with(HTTP_PREFIX) || self.url.starts_with(HTTPS_PREFIX) {
            let url =
                remote.http_proxy_config().map_err(|error| self.error(OP_CONNECT_REMOTE, error))?;
            if !url.is_empty() {
                proxy.url(&url).map_err(|error| self.error(OP_CONNECT_REMOTE, error))?;
            }
        }
        Ok((self.callbacks(intent), proxy))
    }

    fn callbacks(&self, intent: RemoteIntent) -> RemoteCallbacks<'_> {
        let mut callbacks = RemoteCallbacks::new();
        if let Some(ssh) = &self.ssh {
            callbacks.ssh_exec(ssh.exec());
        }
        callbacks.certificate_check(move |_cert, hostname| {
            certificate_pin(self.identity(), &self.failure, hostname)
        });
        callbacks.credentials(move |url, username_from_url, allowed_types| {
            if let Some(username) = username_from_url {
                self.observed_username.record(username.to_string());
            }
            let requested = (|| {
                let identity = self.identity().ok_or_else(|| Error::Validation {
                    reason: LOCAL_REMOTE_WITHOUT_CREDENTIALS.to_owned(),
                })?;
                self.attempts.record(identity.host(), username_from_url.map(str::to_owned))?;
                let request =
                    credential_request(identity, url, username_from_url, allowed_types, intent)?;
                let credential = match access_refusal(allowed_types) {
                    Some(refusal) => self.source.credential_after_refusal(&request, refusal)?,
                    None => Some(self.source.credential(&request)?),
                };
                credential.map(|credential| into_cred(request.allowed(), credential)).transpose()
            })();
            match requested {
                Ok(Some(credential)) => return Ok(credential),
                Ok(None) => {}
                Err(error) => self.failure.record(error),
            }
            Err(git2::Error::from_str(CREDENTIAL_CALLBACK_FAILED))
        });
        callbacks
    }

    pub(crate) fn error(&self, operation: &'static str, err: git2::Error) -> Error {
        if let Err(release) = self.release() {
            return release;
        }
        if let Some(failure) = self.failure.take() {
            return failure;
        }
        if let Some(failure) = self.ssh.as_ref().and_then(|ssh| ssh.failure(operation, &self.url)) {
            return failure;
        }
        classify_remote_error(
            self.identity(),
            self.observed_username.peek(),
            operation,
            &err,
            &self.url,
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteUrlViews {
    pub effective: Vec<RemoteEntry>,
    pub configured: Vec<RemoteEntry>,
}

pub fn list_remotes(repo_path: &str) -> Result<Vec<RemoteEntry>, Error> {
    Ok(list_remote_url_views(repo_path)?.effective)
}

pub fn list_remote_url_views(repo_path: &str) -> Result<RemoteUrlViews, Error> {
    let repo = open_repository(repo_path)?;
    let config = repo
        .config()
        .and_then(|mut config| config.snapshot())
        .map_err(|error| git_err(OP_REMOTES, error))?;
    remotes_in_config(&config)
}

pub fn list_remote_url_views_pinned(directory: &std::fs::File) -> Result<RemoteUrlViews, Error> {
    #[cfg(target_os = "macos")]
    return crate::repository::with_pinned_repository_config(directory, remotes_in_config);
    #[cfg(not(target_os = "macos"))]
    {
        let repo = crate::repository::open_pinned_repository(directory)?;
        let config = repo
            .config()
            .and_then(|mut config| config.snapshot())
            .map_err(|error| git_err(OP_REMOTES, error))?;
        remotes_in_config(&config)
    }
}

pub(crate) fn effective_remotes(repo: &Repository) -> Result<Vec<RemoteEntry>, Error> {
    let config = repo
        .config()
        .and_then(|mut config| config.snapshot())
        .map_err(|error| git_err(OP_REMOTES, error))?;
    Ok(remotes_in_config(&config)?.effective)
}

fn remotes_in_config(config: &git2::Config) -> Result<RemoteUrlViews, Error> {
    let mut names = BTreeSet::new();
    let mut rewrites = Vec::new();
    let mut entries = config.entries(None).map_err(|error| git_err(OP_REMOTES, error))?;
    while let Some(entry) = entries.next() {
        let entry = entry.map_err(|error| git_err(OP_REMOTES, error))?;
        let name = entry
            .name()
            .map_err(|_| Error::Validation { reason: NON_UTF8_REMOTE_NAME.to_owned() })?;
        if let Some(remote_name) = name.strip_prefix(REMOTE_CONFIG_PREFIX).and_then(|name| {
            name.strip_suffix(REMOTE_CONFIG_URL_SUFFIX)
                .or_else(|| name.strip_suffix(REMOTE_CONFIG_PUSH_URL_SUFFIX))
        }) {
            if !Remote::is_valid_name(remote_name) {
                return Err(Error::Validation { reason: INVALID_REMOTE_NAME.to_owned() });
            }
            names.insert(remote_name.to_owned());
        }
        if let Some(base) = name
            .strip_prefix(URL_CONFIG_PREFIX)
            .and_then(|name| name.strip_suffix(URL_CONFIG_INSTEAD_OF_SUFFIX))
        {
            if !entry.has_value() {
                return Err(Error::Validation { reason: INVALID_EFFECTIVE_REMOTE_URL.to_owned() });
            }
            let prefix = entry.value().map_err(|error| git_err(OP_REMOTES, error))?;
            rewrites.push((base.to_owned(), prefix.to_owned()));
        }
    }
    let mut effective = Vec::with_capacity(names.len());
    let mut configured = Vec::with_capacity(names.len());
    for name in names {
        let key = format!("{REMOTE_CONFIG_PREFIX}{name}{REMOTE_CONFIG_URL_SUFFIX}");
        let url = match config.get_string(&key) {
            Ok(url) => url,
            Err(error) if error.code() == ErrorCode::NotFound => String::new(),
            Err(error) => return Err(git_err(OP_FIND_REMOTE, error)),
        };
        let rewritten =
            if url.is_empty() { String::new() } else { rewrite_remote_url(&rewrites, &url) };
        let marker = format!("{REMOTE_CONFIG_PREFIX}{name}.{PULL_REQUEST_REMOTE_KEY}");
        let for_pull_request = optional_config(config.get_bool(&marker), OP_REMOTES)? == Some(true);
        effective.push(RemoteEntry {
            name: name.clone(),
            sanitized_url: displayed_url(&rewritten),
            for_pull_request,
        });
        configured.push(RemoteEntry { name, sanitized_url: displayed_url(&url), for_pull_request });
    }
    Ok(RemoteUrlViews { effective, configured })
}

fn rewrite_remote_url(rewrites: &[(String, String)], url: &str) -> String {
    let best = rewrites.iter().fold(None, |best: Option<&(String, String)>, rewrite| {
        if url.starts_with(&rewrite.1)
            && best.is_none_or(|(_, prefix)| rewrite.1.len() > prefix.len())
        {
            Some(rewrite)
        } else {
            best
        }
    });
    match best {
        Some((base, prefix)) => format!("{base}{}", &url[prefix.len()..]),
        None => url.to_owned(),
    }
}

pub fn list_remote_push_urls(repo_path: &str) -> Result<Vec<RemotePushUrl>, Error> {
    let repo = open_repository(repo_path)?;
    let names = repo.remotes().map_err(|err| git_err(OP_REMOTES, err))?;
    let mut entries = Vec::with_capacity(names.len());
    for name in names.iter() {
        let name =
            name.map_err(|_| Error::Validation { reason: NON_UTF8_REMOTE_NAME.to_string() })?;
        let remote = repo.find_remote(name).map_err(|err| git_err(OP_FIND_REMOTE, err))?;
        entries.push(RemotePushUrl {
            name: name.to_string(),
            sanitized_url: url_without_userinfo(push_url(&remote)?),
        });
    }
    Ok(entries)
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ReviewCommitFetch {
    pub remote_name: String,
    pub source_ref: String,
    pub commit_oids: Vec<String>,
}

pub fn missing_review_commits(
    repo_path: &str,
    commit_oids: &[String],
) -> Result<Vec<String>, Error> {
    let repo = open_repository(repo_path)?;
    absent_review_commits(&repo, &validated_review_commit_oids(&repo, commit_oids)?)
}

pub fn fetch_missing_review_commits(
    repo_path: &str,
    request: &ReviewCommitFetch,
    source: &dyn CredentialSource,
) -> Result<Vec<String>, Error> {
    let remote_name = validated_remote_name(&request.remote_name)?;
    let source_ref = validated_review_source_ref(&request.source_ref)?;
    let oids = {
        let repo = open_repository(repo_path)?;
        let oids = validated_review_commit_oids(&repo, &request.commit_oids)?;
        if absent_review_commits(&repo, &oids)?.is_empty() {
            return Ok(Vec::new());
        }
        let mut remote =
            repo.find_remote(&remote_name).map_err(|err| git_err(OP_FIND_REMOTE, err))?;
        let context = SshContext {
            remote_name: Some(&remote_name),
            ..SshContext::new(&repo, GitEnvironmentPolicy::ScrubInherited)
        };
        let session =
            RemoteSession::open(fetch_url(&remote)?, source, RemoteIntent::Fetch, context)?;
        let (callbacks, proxy) = session.connection_options(&remote, RemoteIntent::Fetch)?;
        let mut options = FetchOptions::new();
        options.remote_callbacks(callbacks).proxy_options(proxy);
        options.follow_redirects(RemoteRedirect::None);
        options.prune(FetchPrune::Off);
        options.download_tags(AutotagOption::None);
        let (transferred, closed) =
            download_and_disconnect(&mut remote, &[source_ref.as_str()], options);
        transferred.map_err(|err| session.error(OP_FETCH, err))?;
        closed.map_err(|err| session.error(OP_FETCH, err))?;
        session.authenticated()?;
        oids
    };
    absent_review_commits(&open_repository(repo_path)?, &oids)
}

pub(crate) struct PromisedObjects<'a> {
    pub(crate) repo: &'a Repository,
    pub(crate) quarantine: &'a Repository,
    pub(crate) packs: &'a Path,
    pub(crate) remote_name: &'a str,
    pub(crate) environment: GitEnvironmentPolicy,
    pub(crate) wanted: &'a [Oid],
}

pub(crate) fn promised_fetch_url(
    repo: &Repository,
    remote_name: &str,
    environment: GitEnvironmentPolicy,
) -> Result<String, Error> {
    let directory = remote_base(repo)
        .to_str()
        .ok_or_else(|| Error::Validation { reason: NON_UTF8_REPOSITORY_PATH.to_owned() })?;
    let remote_name = validated_remote_name(remote_name)?;
    effective_remote_url(repo, directory, &remote_name, environment, RemoteIntent::Fetch)
}

pub(crate) fn fetch_promised_objects(
    request: &PromisedObjects<'_>,
    source: &dyn CredentialSource,
    intent: RemoteIntent,
    cancelled: &dyn Fn() -> bool,
) -> Result<(), Error> {
    let PromisedObjects { repo, quarantine, environment, wanted, .. } = *request;
    let remote_name = validated_remote_name(request.remote_name)?;
    let url = promised_fetch_url(repo, &remote_name, environment)?;
    if let Some(path) = filesystem_remote_path(&url, Some(remote_base(repo)))? {
        return pack_local_objects(&path, request, cancelled);
    }
    let named = match environment {
        GitEnvironmentPolicy::ScrubInherited => Some(find_remote(quarantine, &remote_name)?),
        GitEnvironmentPolicy::HonourCaller => None,
    };
    let mut remote = match named {
        Some(remote) if fetch_url(&remote)? == url => remote,
        _ => quarantine
            .remote_anonymous_effective(&url)
            .map_err(|_| Error::RemoteTransport { reason: INVALID_EFFECTIVE_REMOTE_URL })?,
    };
    remote.set_omit_blobs(true).map_err(|error| git_err(OP_FETCH, error))?;
    let context = SshContext {
        remote_name: Some(&remote_name),
        cancelled: Some(cancelled),
        ..SshContext::new(repo, environment)
    };
    let session = RemoteSession::open(fetch_url(&remote)?, source, intent, context)?;
    let (mut callbacks, proxy) = session.connection_options(&remote, intent)?;
    callbacks.transfer_progress(|_| !cancelled());
    callbacks.sideband_progress(|_| !cancelled());
    let mut options = FetchOptions::new();
    options.remote_callbacks(callbacks).proxy_options(proxy);
    options.follow_redirects(RemoteRedirect::None);
    options.prune(FetchPrune::Off);
    options.download_tags(AutotagOption::None);
    let refspecs: Vec<String> = wanted.iter().map(Oid::to_string).collect();
    let (transferred, closed) = download_and_disconnect(&mut remote, &refspecs, options);
    transferred.map_err(|error| session.error(OP_FETCH, error))?;
    closed.map_err(|error| session.error(OP_FETCH, error))?;
    session.authenticated()
}

fn pack_local_objects(
    path: &Path,
    request: &PromisedObjects<'_>,
    cancelled: &dyn Fn() -> bool,
) -> Result<(), Error> {
    let fault = |error| git_err(OP_FETCH, error);
    let source = open_repository_path(path)?;
    let mut selected = Vec::new();
    for oid in request.wanted {
        let object = source.find_object(*oid, None).map_err(fault)?;
        selected.push(*oid);
        if matches!(object.kind(), Some(ObjectType::Commit | ObjectType::Tree)) {
            let tree = object.peel_to_tree().map_err(fault)?;
            selected.push(tree.id());
            tree.walk(TreeWalkMode::PreOrder, |_, entry| {
                if entry.kind() == Some(ObjectType::Tree) {
                    selected.push(entry.id());
                }
                0
            })
            .map_err(fault)?;
        }
    }
    let mut pack = source.packbuilder().map_err(fault)?;
    pack.set_progress_callback(|_, _, _| !cancelled()).map_err(fault)?;
    for oid in selected {
        pack.insert_object(oid, None).map_err(fault)?;
    }
    pack.write(request.packs, 0).map_err(fault)
}

pub(crate) fn download_and_disconnect<S: AsRef<str> + IntoCString + Clone>(
    remote: &mut Remote<'_>,
    refspecs: &[S],
    mut options: FetchOptions<'_>,
) -> (std::result::Result<(), git2::Error>, std::result::Result<(), git2::Error>) {
    let downloaded = remote.download(refspecs, Some(&mut options));
    (downloaded, remote.disconnect())
}

fn validated_review_commit_oids(
    repo: &Repository,
    commit_oids: &[String],
) -> Result<Vec<Oid>, Error> {
    if commit_oids.is_empty() {
        return Err(Error::Validation { reason: EMPTY_REVIEW_COMMIT_SET.to_string() });
    }
    let mut parsed = Vec::with_capacity(commit_oids.len());
    for candidate in commit_oids {
        if !crate::validation::is_full_oid_hex(candidate) {
            return Err(Error::Validation { reason: MALFORMED_REVIEW_COMMIT_OID.to_string() });
        }
        let oid = crate::validation::parse_repository_oid(repo, candidate)
            .map_err(|_| Error::Validation { reason: MALFORMED_REVIEW_COMMIT_OID.to_string() })?;
        parsed.push(oid);
    }
    Ok(parsed)
}

fn validated_review_source_ref(source_ref: &str) -> Result<String, Error> {
    if !source_ref.starts_with(FULL_REF_PREFIX)
        || source_ref.contains(REVIEW_REFSPEC_WILDCARD)
        || source_ref.contains(REVIEW_REFSPEC_SEPARATOR)
        || !git2::Reference::is_valid_name(source_ref)
    {
        return Err(Error::Validation { reason: MALFORMED_REVIEW_SOURCE_REF.to_string() });
    }
    Ok(source_ref.to_string())
}

fn absent_review_commits(repo: &Repository, oids: &[Oid]) -> Result<Vec<String>, Error> {
    let mut absent = Vec::new();
    for oid in oids {
        match repo.find_commit(*oid) {
            Ok(_) => {}
            Err(err) if err.code() == ErrorCode::NotFound => absent.push(oid.to_string()),
            Err(err) => return Err(git_err(OP_FIND_REVIEW_COMMIT, err)),
        }
    }
    Ok(absent)
}

pub fn capture_remote_tracking_snapshot(
    repo_path: &str,
    remote_ref_name: &str,
) -> Result<RemoteTrackingSnapshotOutcome, Error> {
    if !git2::Reference::is_valid_name(remote_ref_name)
        || !remote_ref_name.starts_with(REMOTE_BRANCH_REF_PREFIX)
    {
        return Ok(RemoteTrackingSnapshotOutcome::InvalidReference);
    }
    let repository = open_repository_identity(repo_path)?;
    let reference = match repository.find_reference(remote_ref_name) {
        Ok(reference) => reference,
        Err(error) if error.code() == ErrorCode::NotFound => {
            return Ok(RemoteTrackingSnapshotOutcome::InvalidReference);
        }
        Err(error) => return Err(git_err(OP_REMOTE_TRACKING_SNAPSHOT, error)),
    };
    let Some(oid) = reference.target() else {
        return Ok(RemoteTrackingSnapshotOutcome::InvalidReference);
    };
    let remote_name = match repository.branch_remote_name(remote_ref_name) {
        Err(error) if error.code() == ErrorCode::NotFound => {
            return Ok(RemoteTrackingSnapshotOutcome::MissingRemote);
        }
        result => result.map_err(|error| git_err(OP_REMOTE_TRACKING_SNAPSHOT, error))?,
    };
    let remote_name =
        remote_name.as_str().map_err(|error| git_err(OP_REMOTE_TRACKING_SNAPSHOT, error))?;
    let remote = match repository.find_remote(remote_name) {
        Ok(remote) => remote,
        Err(error) if error.code() == ErrorCode::NotFound => {
            return Ok(RemoteTrackingSnapshotOutcome::MissingRemote);
        }
        Err(error) => return Err(git_err(OP_REMOTE_TRACKING_SNAPSHOT, error)),
    };
    let Some(fetch_spec) = remote
        .refspecs()
        .find(|spec| spec.direction() == Direction::Fetch && spec.dst_matches(remote_ref_name))
    else {
        return Ok(RemoteTrackingSnapshotOutcome::MissingRemote);
    };
    let source_ref = fetch_spec
        .rtransform(remote_ref_name)
        .map_err(|error| git_err(OP_REMOTE_TRACKING_SNAPSHOT, error))?;
    let source_ref = match source_ref.as_str() {
        Ok(source_ref) => source_ref,
        Err(_) => return Ok(RemoteTrackingSnapshotOutcome::InvalidReference),
    };
    let Some(source_branch) = source_ref.strip_prefix(LOCAL_BRANCH_REF_PREFIX) else {
        return Ok(RemoteTrackingSnapshotOutcome::InvalidReference);
    };
    if source_branch.is_empty() {
        return Ok(RemoteTrackingSnapshotOutcome::InvalidReference);
    }
    Ok(RemoteTrackingSnapshotOutcome::Snapshot(RemoteTrackingSnapshot {
        remote_ref_name: remote_ref_name.to_owned(),
        sanitized_remote_url: url_without_userinfo(fetch_url(&remote)?),
        source_branch: source_branch.to_owned(),
        observed_oid: oid.to_string(),
    }))
}

pub fn checkout_of_git_directory(git_dir: &str) -> Result<PathBuf, Error> {
    let repository = open_repository_identity(git_dir)?;
    Ok(match repository.workdir() {
        Some(workdir) => workdir.to_path_buf(),
        None => repository.path().to_path_buf(),
    })
}

fn open_repository_identity(repo_path: &str) -> Result<Repository, Error> {
    let path = canonical_input_path(repo_path)?;
    let repository =
        crate::repository::open_repository_directory(&path, OP_REMOTE_TRACKING_SNAPSHOT)?;
    let identity = repository.path().canonicalize().map_err(|error| Error::Repo {
        operation: OP_REMOTE_TRACKING_SNAPSHOT,
        path: Some(repository.path().to_path_buf()),
        detail: error.to_string(),
    })?;
    if identity != path {
        return Err(Error::Validation {
            reason: "remote tracking snapshot requires the canonical git directory".to_string(),
        });
    }
    Ok(repository)
}

pub fn automatic_fetch_status(
    repo_path: &str,
    environment: GitEnvironmentPolicy,
) -> Result<AutomaticFetchStatus, Error> {
    use std::os::unix::fs::MetadataExt;
    let repo = crate::caller_config::open(repo_path, environment)?;
    let names = repo.worktrees().map_err(|error| git_err(OP_AUTOMATIC_FETCH_STATUS, error))?;
    let mut directories = vec![repo.commondir().to_path_buf()];
    for name in names.iter() {
        let name = name.map_err(|error| git_err(OP_AUTOMATIC_FETCH_STATUS, error))?;
        directories.push(repo.commondir().join(WORKTREE_METADATA_DIRECTORY).join(name));
    }
    let fetched_at = directories.into_iter().try_fold(None, |newest, directory| {
        let fetch_head = directory.join(FETCH_HEAD_FILE);
        match std::fs::metadata(&fetch_head) {
            Ok(metadata) => Ok(newest.into_iter().chain(Some(metadata.mtime())).max()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(newest),
            Err(error) => Err(Error::Repo {
                operation: OP_AUTOMATIC_FETCH_STATUS,
                path: Some(fetch_head),
                detail: error.to_string(),
            }),
        }
    })?;
    let config = repo
        .config()
        .and_then(|mut config| config.snapshot())
        .map_err(|error| git_err(OP_AUTOMATIC_FETCH_STATUS, error))?;
    let mut remotes = Vec::new();
    for entry in remotes_in_config(&config)?.effective {
        if is_filesystem_url(&entry.sanitized_url) {
            continue;
        }
        let mut skipped = false;
        for suffix in SKIP_FETCH_SUFFIXES {
            let key = format!("{REMOTE_CONFIG_PREFIX}{}{suffix}", entry.name);
            skipped |=
                optional_config(config.get_bool(&key), OP_AUTOMATIC_FETCH_STATUS)? == Some(true);
        }
        if !skipped {
            remotes.push(entry.name);
        }
    }
    Ok(AutomaticFetchStatus { fetched_at, remotes })
}

pub(crate) fn unattended_fetch_refusal(
    config: &git2::Config,
    remote_name: &str,
    url: &str,
) -> Result<Option<AutomaticFetchRefusal>, Error> {
    if RemoteIdentity::parse(url).is_err() {
        return Ok(Some(AutomaticFetchRefusal::UnsupportedAddress));
    }
    let mut entries = config.entries(None).map_err(|error| git_err(OP_FETCH, error))?;
    while let Some(entry) = entries.next() {
        let entry = entry.map_err(|error| git_err(OP_FETCH, error))?;
        if !matches!(entry.level(), git2::ConfigLevel::Local | git2::ConfigLevel::Worktree) {
            continue;
        }
        let key = entry.name().map_err(|error| git_err(OP_FETCH, error))?;
        let name = key.to_ascii_lowercase();
        let refusal = match name.as_str() {
            CORE_SSH_COMMAND_KEY => Some(AutomaticFetchRefusal::RepositorySshCommand),
            CORE_ASKPASS_KEY => Some(AutomaticFetchRefusal::RepositoryAskpass),
            CORE_GIT_PROXY_KEY => Some(AutomaticFetchRefusal::RepositoryProxy),
            _ if name.starts_with(CREDENTIAL_HELPER_PREFIX)
                && name.ends_with(CREDENTIAL_HELPER_SUFFIX) =>
            {
                Some(AutomaticFetchRefusal::RepositoryCredentialHelper)
            }
            _ if name.starts_with(PROTOCOL_EXT_PREFIX) => {
                Some(AutomaticFetchRefusal::RepositoryExtProtocol)
            }
            _ if is_remote_key(key, remote_name) && name.ends_with(REMOTE_PROXY_SUFFIX) => {
                Some(AutomaticFetchRefusal::RepositoryProxy)
            }
            _ => None,
        };
        if refusal.is_some() {
            return Ok(refusal);
        }
    }
    Ok(None)
}

pub fn automatic_fetch_question(
    repo_path: &str,
    remote_name: &str,
    environment: GitEnvironmentPolicy,
) -> Result<Option<Box<AutomaticFetchQuestion>>, Error> {
    let repo = crate::caller_config::open(repo_path, environment)?;
    let remote_name = validated_remote_name(remote_name)?;
    let config = repo
        .config()
        .and_then(|mut config| config.snapshot())
        .map_err(|error| git_err(OP_FETCH, error))?;
    let url =
        effective_remote_url(&repo, repo_path, &remote_name, environment, RemoteIntent::Fetch)?;
    if let Some(reason) = unattended_fetch_refusal(&config, &remote_name, &url)? {
        return Err(Error::AutomaticFetchRefused { remote_name, reason });
    }
    if !is_ssh(&url)? {
        return Ok(None);
    }
    let context =
        SshContext { remote_name: Some(&remote_name), ..SshContext::new(&repo, environment) };
    ssh_session::unattended_question(&url, &config, context)
}

pub fn fetch_remote(
    repo_path: &str,
    request: &FetchRequest,
    source: &dyn CredentialSource,
    environment: GitEnvironmentPolicy,
) -> Result<FetchOutcome, Error> {
    fetch_remote_inner(repo_path, request, source, &|| false, None, environment, History::AsCloned)
        .map(|(outcome, _)| outcome)
}

pub fn fetch_remote_with_checkpoint(
    repo_path: &str,
    request: &FetchRequest,
    source: &dyn CredentialSource,
    checkpoint: &dyn Fn(TransportCheckpointPhase) -> Result<(), Error>,
    environment: GitEnvironmentPolicy,
) -> Result<FetchOutcome, Error> {
    let history = History::AsCloned;
    let checkpoint = Some(checkpoint);
    fetch_remote_inner(repo_path, request, source, &|| false, checkpoint, environment, history)
        .map(|(outcome, _)| outcome)
}

pub fn unshallow_remote(
    repo_path: &str,
    request: &FetchRequest,
    source: &dyn CredentialSource,
    cancelled: &dyn Fn() -> bool,
    checkpoint: &dyn Fn(TransportCheckpointPhase) -> Result<(), Error>,
    environment: GitEnvironmentPolicy,
) -> Result<FetchOutcome, Error> {
    let history = History::Full;
    let checkpoint = Some(checkpoint);
    fetch_remote_inner(repo_path, request, source, cancelled, checkpoint, environment, history)
        .map(|(outcome, _)| outcome)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum History {
    AsCloned,
    Full,
}

pub(crate) fn fetch_remote_cancellable(
    repo_path: &str,
    request: &FetchRequest,
    source: &dyn CredentialSource,
    cancelled: &dyn Fn() -> bool,
    checkpoint: &dyn Fn(TransportCheckpointPhase) -> Result<(), Error>,
    environment: GitEnvironmentPolicy,
) -> Result<bool, Error> {
    let history = History::AsCloned;
    let checkpoint = Some(checkpoint);
    fetch_remote_inner(repo_path, request, source, cancelled, checkpoint, environment, history)
        .map(|(_, completed)| completed)
}

fn fetch_remote_inner(
    repo_path: &str,
    request: &FetchRequest,
    source: &dyn CredentialSource,
    cancelled: &dyn Fn() -> bool,
    checkpoint: Option<&dyn Fn(TransportCheckpointPhase) -> Result<(), Error>>,
    environment: GitEnvironmentPolicy,
    history: History,
) -> Result<(FetchOutcome, bool), Error> {
    let repo = crate::caller_config::open(repo_path, environment)?;
    let direct = request.remote_name.contains(SCHEME_SEPARATOR);
    let remote_name = if direct {
        String::from(CloneUrl::try_from(request.remote_name.clone())?)
    } else {
        validated_remote_name(&request.remote_name)?
    };
    let refspecs = validated_fetch_refspecs(&request.refspecs)?;
    if source.unattended()
        && source.automatic_fetch_choice(&remote_name) == Some(AutomaticFetchChoice::ByHand)
    {
        return Err(Error::AutomaticFetchRefused {
            remote_name,
            reason: AutomaticFetchRefusal::OnlyByHand,
        });
    }
    if source.unattended() && !fetch_preserves_local_branches(&refspecs)? {
        return Err(Error::AutomaticFetchRefused {
            remote_name,
            reason: AutomaticFetchRefusal::UnsafeRefspec,
        });
    }
    refuse_checked_out_fetch_destination(&repo, &refspecs)?;
    if cancelled() {
        return Ok((
            FetchOutcome { remote_name, updates: Vec::new(), not_in_git: Vec::new() },
            false,
        ));
    }
    let configured_remote = match repo.find_remote(&remote_name) {
        _ if direct => None,
        Ok(remote) => Some(remote),
        Err(error)
            if error.code() == ErrorCode::NotFound
                && environment == GitEnvironmentPolicy::HonourCaller =>
        {
            None
        }
        Err(error) => return Err(git_err(OP_FIND_REMOTE, error)),
    };
    let config = repo.config().map_err(|error| git_err(OP_FETCH, error))?;
    let tag_policy = fetch_tag_policy(&config, &remote_name, request.download_tags)?;
    let prune = request.prune || configured_fetch_prune(&config, &remote_name)?;
    let effective_url = if direct {
        remote_name.clone()
    } else {
        effective_remote_url(&repo, repo_path, &remote_name, environment, RemoteIntent::Fetch)?
    };
    if source.unattended()
        && let Some(reason) = unattended_fetch_refusal(&config, &remote_name, &effective_url)?
    {
        return Err(Error::AutomaticFetchRefused { remote_name, reason });
    }
    let local = filesystem_remote_path(&effective_url, Some(remote_base(&repo)))?;
    let private = fetches_private_refs(&refspecs);
    let proxied = match &configured_remote {
        Some(_) if private => {
            Some(repo.find_remote(&remote_name).map_err(|error| git_err(OP_FIND_REMOTE, error))?)
        }
        _ => None,
    };
    let mut remote = match configured_remote {
        Some(remote)
            if !private
                && environment == GitEnvironmentPolicy::ScrubInherited
                && fetch_url(&remote)? == effective_url =>
        {
            remote
        }
        _ => repo
            .remote_anonymous_effective(&effective_url)
            .map_err(|_| Error::RemoteTransport { reason: INVALID_EFFECTIVE_REMOTE_URL })?,
    };
    let context = SshContext {
        repo: Some(&repo),
        remote_name: Some(&remote_name),
        environment,
        cancelled: Some(cancelled),
        checkpoint,
    };
    let session = RemoteSession::open(fetch_url(&remote)?, source, RemoteIntent::Fetch, context)?;
    let updates: Cell<Vec<RefUpdate>> = Cell::new(Vec::new());
    let interrupted = Cell::new(false);
    let continue_transfer = || {
        let requested = cancelled();
        if requested {
            interrupted.set(true);
        }
        if requested {
            return false;
        }
        true
    };
    {
        let named = match &proxied {
            Some(configured) => configured,
            None => &remote,
        };
        let (mut callbacks, proxy) = session.connection_options(named, RemoteIntent::Fetch)?;
        callbacks.transfer_progress(|_| continue_transfer());
        callbacks.sideband_progress(|_| continue_transfer());
        let mut options = FetchOptions::new();
        options.remote_callbacks(callbacks).proxy_options(proxy);
        options.follow_redirects(RemoteRedirect::None);
        options.prune(if prune { FetchPrune::On } else { FetchPrune::Off });
        options.download_tags(tag_policy);
        if history == History::Full && local.is_none() && repo.is_shallow() {
            options.depth(UNSHALLOW_DEPTH);
        }
        let (transferred, closed) = download_and_disconnect(&mut remote, &refspecs, options);
        if let Err(err) = transferred {
            if interrupted.get() || cancelled() {
                session.release()?;
                return Ok((
                    FetchOutcome { remote_name, updates: updates.take(), not_in_git: Vec::new() },
                    false,
                ));
            }
            return Err(session.error(OP_FETCH, err));
        }
        closed.map_err(|err| session.error(OP_FETCH, err))?;
        session.authenticated()?;
    }
    if cancelled() {
        return Ok((
            FetchOutcome { remote_name, updates: updates.take(), not_in_git: Vec::new() },
            false,
        ));
    }
    if let Some(checkpoint) = checkpoint {
        let loaded: Vec<String> = remote
            .refspecs()
            .filter(|spec| spec.direction() == Direction::Fetch)
            .map(|spec| spec.str().map(str::to_owned).map_err(|error| git_err(OP_FETCH, error)))
            .collect::<Result<_, _>>()?;
        let phase = if fetch_preserves_local_branches(&refspecs)?
            && (loaded.is_empty() || fetch_preserves_local_branches(&loaded)?)
        {
            TransportCheckpointPhase::FetchBeforeTipUpdate
        } else {
            TransportCheckpointPhase::FetchBeforeLocalBranchUpdate
        };
        checkpoint(phase)?;
        checkpoint(phase)?;
    }
    if history == History::Full
        && let Some(local) = &local
        && repo.is_shallow()
    {
        complete_from_local(&repo, local, &|| match cancelled() {
            true => Err(Error::RemoteTransport { reason: UNSHALLOW_CANCELLED }),
            false => Ok(()),
        })?;
    }
    let followed_tags = match tag_policy {
        AutotagOption::Auto => followed_tags(&repo, &remote, &refspecs)?,
        AutotagOption::None | AutotagOption::All | AutotagOption::Unspecified => Vec::new(),
    };
    let mut observer = RemoteCallbacks::new();
    observer.update_tips(|ref_name, old_oid, new_oid| {
        let mut recorded = updates.take();
        recorded.push(RefUpdate {
            ref_name: ref_name.to_string(),
            old_oid: old_oid.to_string(),
            new_oid: new_oid.to_string(),
        });
        updates.set(recorded);
        true
    });
    let tip_tag_policy = match tag_policy {
        AutotagOption::Auto => AutotagOption::None,
        policy => policy,
    };
    let change = OpenChange::begin(OP_FETCH)?;
    let flags =
        if private { RemoteUpdateFlags::empty() } else { RemoteUpdateFlags::UPDATE_FETCHHEAD };
    remote
        .update_tips(Some(&mut observer), flags, tip_tag_policy, None)
        .map_err(|err| session.error(OP_FETCH, err))?;
    if prune {
        remote.prune(Some(observer)).map_err(|err| session.error(OP_FETCH, err))?;
    }
    let mut recorded = updates.take();
    let zero = crate::validation::repository_zero_oid(&repo)
        .map_err(|error| git_err(OP_FETCH, error))?
        .to_string();
    for (name, oid) in followed_tags {
        repo.reference(&name, oid, false, OP_FETCH).map_err(|error| git_err(OP_FETCH, error))?;
        recorded.push(RefUpdate {
            ref_name: name,
            old_oid: zero.clone(),
            new_oid: oid.to_string(),
        });
    }
    change.complete();
    if history == History::Full && repo.is_shallow() {
        return Err(Error::HistoryStillCut);
    }
    Ok((FetchOutcome { remote_name, updates: recorded, not_in_git: Vec::new() }, true))
}

fn fetches_private_refs(refspecs: &[String]) -> bool {
    refspecs.iter().all(|spec| {
        spec.split_once(REFSPEC_DESTINATION_SEPARATOR)
            .is_some_and(|(_, destination)| destination.starts_with(PRIVATE_REF_PREFIX))
    })
}

fn followed_tags(
    repo: &Repository,
    remote: &Remote<'_>,
    refspecs: &[String],
) -> Result<Vec<(String, Oid)>, Error> {
    let heads = remote.list().map_err(|error| git_err(OP_LIST_REMOTE_HEADS, error))?;
    let mut advertised = Vec::with_capacity(heads.len());
    for head in heads {
        advertised.push((advertised_head_name(head)?, head.oid()));
    }
    let mut fetched = Vec::new();
    for (_, oid) in advertised.iter().filter(|(name, _)| {
        git2::Reference::is_valid_name(name) && fetched_by_refspecs(refspecs, name)
    }) {
        if let Some(commit) = peeled_commit(repo, *oid)? {
            fetched.push(commit);
        }
    }
    let mut followed = Vec::new();
    for (name, oid) in advertised {
        if !name.starts_with(LOCAL_TAG_REF_PREFIX)
            || !git2::Reference::is_valid_name(name)
            || excluded_by_refspecs(refspecs, name)
        {
            continue;
        }
        match repo.find_reference(name) {
            Ok(_) => continue,
            Err(error) if error.code() == ErrorCode::NotFound => {}
            Err(error) => return Err(git_err(OP_FIND_LOCAL_TAG, error)),
        }
        let Some(commit) = peeled_commit(repo, oid)? else { continue };
        if reaches_fetched_commit(repo, &fetched, commit)? {
            followed.push((name.to_owned(), oid));
        }
    }
    Ok(followed)
}

fn advertised_head_name<'head>(head: &'head RemoteHead<'_>) -> Result<&'head str, Error> {
    let bytes = head
        .name_bytes()
        .ok_or_else(|| Error::Validation { reason: ADVERTISED_REF_NAME_INVALID.to_owned() })?;
    std::str::from_utf8(bytes)
        .map_err(|_| Error::Validation { reason: ADVERTISED_REF_NAME_INVALID.to_owned() })
}

fn fetched_by_refspecs(refspecs: &[String], name: &str) -> bool {
    if excluded_by_refspecs(refspecs, name) {
        return false;
    }
    let mut matched = false;
    for refspec in refspecs {
        match refspec.strip_prefix(REFSPEC_NEGATIVE_PREFIX) {
            Some(_) => {}
            None => {
                let body = refspec.trim_start_matches(REFSPEC_FORCE_PREFIX);
                let source = match body.split_once(REFSPEC_DESTINATION_SEPARATOR) {
                    Some((source, _)) => source,
                    None => body,
                };
                matched |= refspec_source_matches(source, name);
            }
        }
    }
    matched
}

pub(crate) fn excluded_by_refspecs(refspecs: &[String], name: &str) -> bool {
    refspecs
        .iter()
        .filter_map(|spec| spec.strip_prefix(REFSPEC_NEGATIVE_PREFIX))
        .any(|source| refspec_source_matches(source, name))
}

fn refspec_source_matches(source: &str, name: &str) -> bool {
    match source.split_once(REFSPEC_WILDCARD) {
        Some((prefix, suffix)) => {
            name.len() >= prefix.len() + suffix.len()
                && name.starts_with(prefix)
                && name.ends_with(suffix)
        }
        None => source == name,
    }
}

fn peeled_commit(repo: &Repository, oid: Oid) -> Result<Option<Oid>, Error> {
    let object = match repo.find_object(oid, None) {
        Ok(object) => object,
        Err(error) if error.code() == ErrorCode::NotFound => return Ok(None),
        Err(error) => return Err(git_err(OP_FETCH, error)),
    };
    match object.peel(git2::ObjectType::Commit) {
        Ok(commit) => Ok(Some(commit.id())),
        Err(error) if matches!(error.code(), ErrorCode::Peel | ErrorCode::InvalidSpec) => Ok(None),
        Err(error) => Err(git_err(OP_FETCH, error)),
    }
}

fn reaches_fetched_commit(repo: &Repository, fetched: &[Oid], commit: Oid) -> Result<bool, Error> {
    for head in fetched {
        if *head == commit
            || repo
                .graph_descendant_of(*head, commit)
                .map_err(|error| git_err(OP_GRAPH_DESCENDANT, error))?
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn configured_fetch_prune(config: &git2::Config, remote_name: &str) -> Result<bool, Error> {
    let remote_key = format!("remote.{remote_name}{PRUNE_CONFIG_SUFFIX}");
    match optional_config(config.get_bool(&remote_key), OP_FETCH)? {
        Some(value) => Ok(value),
        None => Ok(optional_config(config.get_bool(FETCH_PRUNE_CONFIG), OP_FETCH)? == Some(true)),
    }
}

fn fetch_tag_policy(
    config: &git2::Config,
    remote_name: &str,
    follow_tags: bool,
) -> Result<AutotagOption, Error> {
    if !follow_tags {
        return Ok(AutotagOption::None);
    }
    let key = format!("remote.{remote_name}{TAG_OPT_SUFFIX}");
    let value = config_values(config, &key)?.into_iter().last();
    match value {
        Some(value) if value == TAG_OPT_ALL => Ok(AutotagOption::All),
        Some(value) if value == TAG_OPT_NONE => Ok(AutotagOption::None),
        Some(_) => Err(Error::Validation { reason: INVALID_TAG_OPT.to_owned() }),
        None => Ok(AutotagOption::Auto),
    }
}

pub fn configured_fetch_refspecs(
    repo_path: &str,
    remote_name: &str,
    environment: GitEnvironmentPolicy,
) -> Result<Vec<String>, Error> {
    let repo = crate::caller_config::open(repo_path, environment)?;
    let name = validated_remote_name(remote_name)?;
    remote_urls::effective_fetch_url(repo_path, &name, environment)?;
    let key = format!("remote.{name}{FETCH_CONFIG_SUFFIX}");
    let refspecs = config_values(&repo.config().map_err(|error| git_err(OP_FETCH, error))?, &key)?;
    if refspecs.is_empty() {
        match repo.find_remote(&name) {
            Ok(_) => {}
            Err(error) if error.code() == ErrorCode::NotFound => {
                return Err(Error::GitRefNotFound { operation: OP_FETCH, git_ref: name });
            }
            Err(error) => return Err(git_err(OP_FIND_REMOTE, error)),
        }
    }
    Ok(refspecs)
}

pub fn push_branch(
    repo_path: &str,
    request: &PushRequest,
    source: &dyn CredentialSource,
    environment: GitEnvironmentPolicy,
) -> Result<PushOutcome, Error> {
    push_branch_with_checkpoint(repo_path, request, source, &|_| Ok(()), environment)
}

pub fn push_branch_with_checkpoint(
    repo_path: &str,
    request: &PushRequest,
    source: &dyn CredentialSource,
    checkpoint: &dyn Fn(TransportCheckpointPhase) -> Result<(), Error>,
    environment: GitEnvironmentPolicy,
) -> Result<PushOutcome, Error> {
    push_branch_with_progress(repo_path, request, source, checkpoint, &|_, _| Ok(()), environment)
}

pub fn push_branch_with_progress(
    repo_path: &str,
    request: &PushRequest,
    source: &dyn CredentialSource,
    checkpoint: &dyn Fn(TransportCheckpointPhase) -> Result<(), Error>,
    progress: &dyn Fn(u32, Option<u32>) -> Result<(), Error>,
    environment: GitEnvironmentPolicy,
) -> Result<PushOutcome, Error> {
    push_named_branch_with_checkpoint(
        repo_path,
        PushTarget {
            remote_name: &request.remote_name,
            source_branch: &request.branch_name,
            destination_branch: &branch_push_ref(&request.branch_name),
            expected_oid: None,
            expected_local_oid: None,
            allow_non_branch_source: false,
            skip_lfs_push: false,
            no_verify: false,
            lfs_allowed: &request.lfs_allowed,
        },
        source,
        checkpoint,
        progress,
        environment,
    )
}

fn expected_remote_oid(value: Option<&str>) -> Result<Option<Oid>, Error> {
    let Some(value) = value else {
        return Ok(None);
    };
    if !crate::validation::is_full_oid_hex(value) {
        return Err(Error::Validation { reason: INVALID_REMOTE_BRANCH_OID.to_owned() });
    }
    crate::validation::parse_oid(value)
        .map(Some)
        .map_err(|_| Error::Validation { reason: INVALID_REMOTE_BRANCH_OID.to_owned() })
}

pub fn push_refspec_with_checkpoint(
    repo_path: &str,
    request: &PushRefspecRequest,
    source: &dyn CredentialSource,
    checkpoint: &dyn Fn(TransportCheckpointPhase) -> Result<(), Error>,
    environment: GitEnvironmentPolicy,
) -> Result<PushOutcome, Error> {
    push_refspec_with_progress(repo_path, request, source, checkpoint, &|_, _| Ok(()), environment)
}

pub fn push_refspec_with_progress(
    repo_path: &str,
    request: &PushRefspecRequest,
    source: &dyn CredentialSource,
    checkpoint: &dyn Fn(TransportCheckpointPhase) -> Result<(), Error>,
    progress: &dyn Fn(u32, Option<u32>) -> Result<(), Error>,
    environment: GitEnvironmentPolicy,
) -> Result<PushOutcome, Error> {
    require_push_address(repo_path, request, environment)?;
    let expected = expected_remote_oid(request.expected_remote_oid.as_deref())?;
    push_named_branch_with_checkpoint(
        repo_path,
        PushTarget {
            remote_name: &request.remote_name,
            source_branch: &request.source_branch,
            destination_branch: &request.destination_branch,
            expected_oid: expected,
            expected_local_oid: expected_remote_oid(request.expected_local_oid.as_deref())?,
            allow_non_branch_source: true,
            skip_lfs_push: request.skip_lfs_push,
            no_verify: request.no_verify,
            lfs_allowed: &request.lfs_allowed,
        },
        source,
        checkpoint,
        progress,
        environment,
    )
}

fn require_push_address(
    repo_path: &str,
    request: &PushRefspecRequest,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    if let Some(expected) = &request.expected_address_digest
        && *expected
            != crate::push_target::push_address_digest(
                repo_path,
                &request.remote_name,
                environment,
            )?
    {
        let remote = request.remote_name.clone();
        return Err(Error::Release {
            reason: shared_errors::ReleaseRejection::AddressChanged { remote },
        });
    }
    Ok(())
}

fn push_named_branch_with_checkpoint(
    repo_path: &str,
    target: PushTarget<'_>,
    source: &dyn CredentialSource,
    checkpoint: &dyn Fn(TransportCheckpointPhase) -> Result<(), Error>,
    progress: &dyn Fn(u32, Option<u32>) -> Result<(), Error>,
    environment: GitEnvironmentPolicy,
) -> Result<PushOutcome, Error> {
    let repo = crate::caller_config::open(repo_path, environment)?;
    let remote_name = validated_remote_name(target.remote_name)?;
    let source_branch = target.source_branch;
    let destination_branch = target.destination_branch;
    let (source_ref, mut local_oid, source_is_tag) =
        resolve_push_source(&repo, source_branch, target.allow_non_branch_source)?;
    if let Some(expected) = target.expected_local_oid
        && expected != local_oid
    {
        return Err(Error::Stack {
            reason: StackRejection::ExpectedTipMismatch {
                branch_name: source_branch.to_owned(),
                expected_oid: expected.to_string(),
                observed_oid: local_oid.to_string(),
            },
        });
    }
    let hook_ref = source_ref.clone();
    let (mut destination_ref, branch_name, mut is_tag) =
        if let Some(short_name) = destination_branch.strip_prefix(LOCAL_BRANCH_REF_PREFIX) {
            push_short_name_destination(short_name, false)?
        } else if let Some(tag) = destination_branch.strip_prefix(LOCAL_TAG_REF_PREFIX) {
            let tag_name = validated_tag_name(tag)?;
            (format!("{LOCAL_TAG_REF_PREFIX}{tag_name}"), tag_name, true)
        } else if destination_branch.starts_with(FULL_REF_PREFIX) {
            refuse_guarded_case_variant(destination_branch)?;
            let full_ref = validated_push_destination_ref(destination_branch)?;
            (full_ref.clone(), full_ref, false)
        } else {
            push_short_name_destination(destination_branch, source_is_tag)?
        };
    let effective_url =
        effective_remote_url(&repo, repo_path, &remote_name, environment, RemoteIntent::Push)?;
    let context = SshContext {
        remote_name: Some(&remote_name),
        checkpoint: Some(checkpoint),
        ..SshContext::new(&repo, environment)
    };
    let (mut remote, session, mut advertised_oid) =
        advertise(&repo, &effective_url, &destination_ref, RemoteIntent::Push, source, context)?;
    if source_is_tag
        && destination_branch != source_branch
        && !destination_branch.starts_with(FULL_REF_PREFIX)
    {
        let branch_ref = format!("{LOCAL_BRANCH_REF_PREFIX}{branch_name}");
        let held = advertised_branch_oid(&mut remote, &branch_ref, &session, RemoteIntent::Push)?;
        if held.is_some() {
            if advertised_oid.is_some() {
                return Err(Error::Validation { reason: AMBIGUOUS_PUSH_DESTINATION.to_owned() });
            }
            (destination_ref, is_tag, advertised_oid) = (branch_ref, false, held);
        }
    }
    if destination_ref.starts_with(LOCAL_BRANCH_REF_PREFIX) {
        let commit = repo
            .find_object(local_oid, None)
            .and_then(|object| object.peel_to_commit())
            .map_err(|_| Error::Validation { reason: INVALID_PUSH_SOURCE.to_owned() })?
            .id();
        local_oid = commit;
    }
    let local_oid_text = local_oid.to_string();
    let overwrite_refusal = |observed: Option<Oid>| Error::PushOverwriteRefused {
        remote_name: remote_name.clone(),
        branch_name: branch_name.clone(),
        observed_remote_oid: observed.map(|oid| oid.to_string()),
    };
    if target.expected_oid.is_some() && advertised_oid != target.expected_oid {
        return Err(overwrite_refusal(advertised_oid));
    }
    if is_tag {
        if let Some(remote_oid) = advertised_oid {
            if remote_oid == local_oid {
                return Ok(PushOutcome {
                    remote_name,
                    branch_name,
                    local_oid: local_oid.to_string(),
                    advertised_remote_oid: Some(remote_oid.to_string()),
                    remote_oid: remote_oid.to_string(),
                    warnings: Vec::new(),
                });
            }
            let bare_commit = peeled_commit(&repo, local_oid)? == Some(remote_oid);
            if !bare_commit || target.expected_oid.is_none() {
                let reason =
                    if bare_commit { PUSH_TAG_WITHOUT_ANNOTATION } else { PUSH_TAG_ALREADY_EXISTS };
                return Err(Error::PushRejected {
                    remote_name,
                    rejections: vec![PushRejection {
                        ref_name: destination_ref.clone(),
                        reason: reason.to_owned(),
                    }],
                });
            }
        }
    } else if let Some(remote_oid) = advertised_oid
        && target.expected_oid.is_none()
        && !is_fast_forward(&repo, local_oid, remote_oid)?
    {
        return Err(Error::PushNonFastForward {
            remote_name,
            branch_name,
            remote_oid: Some(remote_oid.to_string()),
            local_oid: local_oid.to_string(),
        });
    }
    let refspec_prefix =
        if target.expected_oid.is_some() { FORCE_REFSPEC_PREFIX } else { PLAIN_REFSPEC_PREFIX };
    let refspec =
        validated_push_refspec(&format!("{refspec_prefix}{local_oid_text}:{destination_ref}"))?;
    let advertised = advertised_tips(&remote)?;
    let contents = PushContents {
        url: &effective_url,
        source,
        advertised: advertised.clone(),
        pushed: local_oid,
    };
    fetch_for_push(&repo, environment, contents)?;
    checkpoint(TransportCheckpointPhase::PushBeforeUpload)?;
    let asked = || checkpoint(TransportCheckpointPhase::PushBeforeUpload);
    let content = lfs_push::LfsPush {
        remote_name: Some(&remote_name),
        url: &session.url,
        destination_ref: &destination_ref,
        tip: local_oid,
        advertised: &advertised,
        allowed: target.lfs_allowed,
        environment,
    };
    let (unsent, unchecked) = match target.skip_lfs_push {
        true => (None, None),
        false => lfs_push::upload_before_push(&repo, &content, &asked)?,
    };
    let unsent = match unsent {
        Some(unsent) if target.no_verify || !pre_push_hook::calls_git_lfs(&repo, environment)? => {
            return Err(unsent.refusal(&content));
        }
        unsent => unsent,
    };
    let warning = if target.no_verify {
        None
    } else {
        pre_push_hook::run(
            &repo,
            environment,
            &remote_name,
            &session.url,
            pre_push_hook::PushRefs {
                skip_lfs_push: target.skip_lfs_push,
                local_ref: Some(&hook_ref),
                local_oid: Some(local_oid),
                remote_ref: &destination_ref,
                remote_oid: advertised_oid,
            },
        )?
    };
    if let Some(unsent) = unsent {
        unsent.checked_after_hook(&content, &asked)?;
    }
    let rejections: Cell<Vec<PushRejection>> = Cell::new(Vec::new());
    let non_fast_forward = Cell::new(false);
    let checkpoint_failure: RefCell<Option<Error>> = RefCell::new(None);
    let reporting = Cell::new(true);
    let push_result = {
        let (mut callbacks, proxy) = session.connection_options(&remote, RemoteIntent::Push)?;
        callbacks.push_transfer_progress(|current, total, bytes| {
            tracing::debug!(current, total, bytes, "push transfer progress");
            if reporting.get()
                && let Err(error) = progress(
                    current.min(u32::MAX as usize) as u32,
                    Some(total.min(u32::MAX as usize) as u32),
                )
            {
                reporting.set(false);
                tracing::warn!(%error, "push progress is no longer reported");
            }
        });
        callbacks.push_negotiation(|updates| {
            let observed = updates
                .iter()
                .find(|update| update.dst_refname_bytes() == destination_ref.as_bytes())
                .map(|update| update.src())
                .filter(|oid| !oid.is_zero());
            let result = if target.expected_oid.is_some() && observed != target.expected_oid {
                Err(overwrite_refusal(observed))
            } else {
                checkpoint(TransportCheckpointPhase::PushBeforeUpload)
                    .and_then(|()| checkpoint(TransportCheckpointPhase::PushBeforeUpload))
            };
            match result {
                Ok(()) => Ok(()),
                Err(error) => {
                    *checkpoint_failure.borrow_mut() = Some(error);
                    Err(git2::Error::from_str("transport checkpoint refused"))
                }
            }
        });
        callbacks.push_update_reference(|ref_name, status| {
            if let Some(status) = status {
                if ref_name == destination_ref
                    && matches!(status.trim(), NON_FAST_FORWARD_STATUS | FETCH_FIRST_STATUS)
                {
                    non_fast_forward.set(true);
                }
                record_push_status(&rejections, &session.url, ref_name, status);
            }
            Ok(())
        });
        let mut options = PushOptions::new();
        options.remote_callbacks(callbacks).proxy_options(proxy);
        options.follow_redirects(RemoteRedirect::None);
        remote.push(&[refspec], Some(&mut options))
    };
    let checkpoint_failure = checkpoint_failure.into_inner();
    if let Some(error) = checkpoint_failure {
        session.release()?;
        return Err(error);
    }
    let rejected = bounded_push_rejections(rejections.take());
    if target.expected_oid.is_some() && (push_result.is_err() || !rejected.is_empty()) {
        match advertised_branch_oid(&mut remote, &destination_ref, &session, RemoteIntent::Push) {
            Ok(observed) if observed != target.expected_oid && observed != Some(local_oid) => {
                return Err(overwrite_refusal(observed));
            }
            Err(error) => {
                return Err(match push_result {
                    Err(push_error) => session.error(OP_PUSH, push_error),
                    Ok(()) => error,
                });
            }
            Ok(_) => {}
        }
    }
    if let Err(err) = push_result {
        if err.code() == ErrorCode::NotFastForward {
            let heads = remote.list().map_err(|err| session.error(OP_LIST_REMOTE_HEADS, err))?;
            let remote_oid = advertised_ref_oid(heads, &destination_ref)?;
            if let Some(remote_oid) = remote_oid {
                return Err(Error::PushNonFastForward {
                    remote_name,
                    branch_name,
                    remote_oid: Some(remote_oid.to_string()),
                    local_oid: local_oid.to_string(),
                });
            }
        }
        return Err(session.error(OP_PUSH, err));
    }
    session.authenticated()?;
    if non_fast_forward.get() {
        return Err(Error::PushNonFastForward {
            remote_name,
            branch_name,
            remote_oid: advertised_oid.map(|oid| oid.to_string()),
            local_oid: local_oid.to_string(),
        });
    }
    if !rejected.is_empty() {
        return Err(Error::PushRejected { remote_name, rejections: rejected });
    }
    let mut warnings: Vec<_> = warning.into_iter().collect();
    warnings.extend(unchecked);
    if !is_tag
        && update_pushed_tracking_refs(&repo, &remote_name, &destination_ref, local_oid).is_err()
    {
        warnings.push(shared_types::PushWarning::TrackingRefStale);
    }
    Ok(PushOutcome {
        remote_name,
        branch_name,
        local_oid: local_oid_text.clone(),
        advertised_remote_oid: advertised_oid.map(|oid| oid.to_string()),
        remote_oid: local_oid_text,
        warnings,
    })
}

fn advertised_tips(remote: &Remote<'_>) -> Result<Vec<Oid>, Error> {
    let heads = remote.list().map_err(|error| git_err(OP_LIST_REMOTE_HEADS, error))?;
    Ok(heads.iter().map(RemoteHead::oid).collect())
}

fn push_short_name_destination(
    name: &str,
    source_is_tag: bool,
) -> Result<(String, String, bool), Error> {
    let branch_name = validated_branch_name(name)?;
    let destination_ref = if source_is_tag {
        format!("{LOCAL_TAG_REF_PREFIX}{branch_name}")
    } else {
        format!("{LOCAL_BRANCH_REF_PREFIX}{branch_name}")
    };
    Ok((destination_ref, branch_name, source_is_tag))
}

pub(crate) struct DetachedPush<'a> {
    pub(crate) url: &'a str,
    pub(crate) lfs_allowed: &'a [LfsAllowance],
    pub(crate) oid: Oid,
    pub(crate) destination_ref: &'a str,
    pub(crate) environment: GitEnvironmentPolicy,
}

pub(crate) fn push_commit_to_url(
    repo: &Repository,
    push: DetachedPush<'_>,
    source: &dyn CredentialSource,
    checkpoint: &dyn Fn(TransportCheckpointPhase) -> Result<(), Error>,
) -> Result<Option<shared_types::PushWarning>, Error> {
    let DetachedPush { url, lfs_allowed, oid, destination_ref, environment } = push;
    let branch_name = destination_ref
        .strip_prefix(LOCAL_BRANCH_REF_PREFIX)
        .or_else(|| destination_ref.strip_prefix(crate::team_document_refs::LOCAL_REF_PREFIX))
        .ok_or_else(|| Error::Validation { reason: INVALID_BRANCH_NAME.to_owned() })?;
    let oid_text = oid.to_string();
    let context = SshContext { checkpoint: Some(checkpoint), ..SshContext::new(repo, environment) };
    let (mut remote, session, advertised_oid) =
        advertise(repo, url, destination_ref, RemoteIntent::Push, source, context)?;
    if let Some(remote_oid) = advertised_oid
        && !is_fast_forward(repo, oid, remote_oid)?
    {
        return Err(Error::PushNonFastForward {
            remote_name: url.to_owned(),
            branch_name: branch_name.to_owned(),
            remote_oid: Some(remote_oid.to_string()),
            local_oid: oid_text,
        });
    }
    let advertised = advertised_tips(&remote)?;
    let contents = PushContents { url, source, advertised: advertised.clone(), pushed: oid };
    fetch_for_push(repo, environment, contents)?;
    checkpoint(TransportCheckpointPhase::PushBeforeUpload)?;
    let content = lfs_push::LfsPush {
        remote_name: None,
        url: &session.url,
        destination_ref,
        tip: oid,
        advertised: &advertised,
        allowed: lfs_allowed,
        environment,
    };
    let asked = || checkpoint(TransportCheckpointPhase::PushBeforeUpload);
    let unchecked = lfs_push::upload_or_refuse(repo, &content, &asked)?;
    let rejections: Cell<Vec<PushRejection>> = Cell::new(Vec::new());
    let push_result = {
        let (mut callbacks, proxy) = session.connection_options(&remote, RemoteIntent::Push)?;
        callbacks.push_update_reference(|ref_name, status| {
            if let Some(status) = status {
                record_push_status(&rejections, &session.url, ref_name, status);
            }
            Ok(())
        });
        let mut options = PushOptions::new();
        options.remote_callbacks(callbacks).proxy_options(proxy);
        options.follow_redirects(RemoteRedirect::None);
        remote.push(&[format!("{oid_text}:{destination_ref}")], Some(&mut options))
    };
    push_result.map_err(|err| session.error(OP_PUSH, err))?;
    session.authenticated()?;
    let rejected = bounded_push_rejections(rejections.take());
    if rejected.is_empty() {
        Ok(unchecked)
    } else {
        Err(Error::PushRejected { remote_name: url.to_owned(), rejections: rejected })
    }
}

pub fn fetch_preserves_local_branches(refspecs: &[String]) -> Result<bool, Error> {
    if refspecs.is_empty() {
        return Ok(false);
    }
    for spec in refspecs {
        let spec = validated_fetch_refspec(spec)?;
        if spec.starts_with(REFSPEC_NEGATIVE_PREFIX) {
            continue;
        }
        let Some((_, destination)) = spec.split_once(REFSPEC_DESTINATION_SEPARATOR) else {
            return Ok(false);
        };
        if !destination.starts_with(REMOTE_BRANCH_REF_PREFIX)
            && !destination.starts_with(LOCAL_TAG_REF_PREFIX)
        {
            return Ok(false);
        }
    }
    Ok(true)
}

fn update_pushed_tracking_refs(
    repo: &Repository,
    remote_name: &str,
    destination_ref: &str,
    oid: Oid,
) -> Result<(), Error> {
    for_each_pushed_tracking_ref(repo, remote_name, destination_ref, |tracking_ref| {
        repo.reference(tracking_ref, oid, true, OP_PUSH)
            .map(drop)
            .map_err(|error| git_err(OP_PUSH, error))
    })
}

fn remove_deleted_tracking_refs(
    repo: &Repository,
    remote_name: &str,
    destination_ref: &str,
    environment: GitEnvironmentPolicy,
) -> Result<(), Error> {
    for_each_pushed_tracking_ref(repo, remote_name, destination_ref, |tracking_ref| {
        match repo.find_reference(tracking_ref) {
            Ok(reference) => {
                crate::ref_transaction::delete_reference(repo, &reference, environment)
            }
            Err(error) if error.code() == ErrorCode::NotFound => Ok(()),
            Err(error) => Err(git_err(OP_PUSH, error)),
        }
    })
}

fn for_each_pushed_tracking_ref(
    repo: &Repository,
    remote_name: &str,
    destination_ref: &str,
    mut apply: impl FnMut(&str) -> Result<(), Error>,
) -> Result<(), Error> {
    let refspecs = config_values(
        &repo.config().map_err(|error| git_err(OP_PUSH, error))?,
        &format!("remote.{remote_name}{FETCH_CONFIG_SUFFIX}"),
    )?;
    if excluded_by_refspecs(&refspecs, destination_ref) {
        return Ok(());
    }
    let change = OpenChange::begin(OP_PUSH)?;
    for refspec in refspecs {
        let Some(tracking_ref) = pushed_tracking_ref(&refspec, destination_ref) else {
            continue;
        };
        apply(&tracking_ref)?;
    }
    change.complete();
    Ok(())
}

fn pushed_tracking_ref(refspec: &str, destination_ref: &str) -> Option<String> {
    let body = match refspec.strip_prefix(REFSPEC_FORCE_PREFIX) {
        Some(body) => body,
        None => refspec,
    };
    let (source, destination) = body.split_once(REFSPEC_DESTINATION_SEPARATOR)?;
    if !destination.starts_with(REMOTE_BRANCH_REF_PREFIX) {
        return None;
    }
    let tracking_ref = match source.split_once(REFSPEC_WILDCARD) {
        Some((prefix, suffix)) => {
            let captured = destination_ref.strip_prefix(prefix)?.strip_suffix(suffix)?;
            let (destination_prefix, destination_suffix) =
                destination.split_once(REFSPEC_WILDCARD)?;
            format!("{destination_prefix}{captured}{destination_suffix}")
        }
        None if source == destination_ref && !destination.contains(REFSPEC_WILDCARD) => {
            destination.to_owned()
        }
        None => return None,
    };
    git2::Reference::is_valid_name(&tracking_ref).then_some(tracking_ref)
}

fn resolve_push_source(
    repo: &Repository,
    source: &str,
    allow_non_branch_source: bool,
) -> Result<(String, Oid, bool), Error> {
    if source.is_empty()
        || source.len() > MAX_BRANCH_NAME_LENGTH
        || source.as_bytes().contains(&0)
        || source.chars().any(char::is_control)
    {
        return Err(Error::Validation { reason: INVALID_PUSH_SOURCE.to_owned() });
    }
    if allow_non_branch_source
        && let Some(tag_name) = source.strip_prefix(LOCAL_TAG_REF_PREFIX)
        && let Some(tag) = local_tag_source(repo, tag_name)?
    {
        return Ok(tag);
    }
    if allow_non_branch_source
        && source.starts_with(LOCAL_BRANCH_REF_PREFIX)
        && git2::Reference::is_valid_name(source)
    {
        match repo.find_reference(source) {
            Ok(reference) => {
                let oid = reference.target().ok_or_else(|| Error::Validation {
                    reason: BRANCH_WITHOUT_TARGET.to_owned(),
                })?;
                return Ok((source.to_owned(), oid, false));
            }
            Err(error) if error.code() == ErrorCode::NotFound => {}
            Err(error) => return Err(git_err(OP_FIND_LOCAL_BRANCH, error)),
        }
    }
    if allow_non_branch_source && crate::validation::is_full_oid_hex(source) {
        let oid = crate::validation::parse_repository_oid(repo, source)
            .map_err(|_| Error::Validation { reason: INVALID_PUSH_SOURCE.to_owned() })?;
        repo.find_object(oid, None)
            .map_err(|_| Error::Validation { reason: INVALID_PUSH_SOURCE.to_owned() })?;
        return Ok((oid.to_string(), oid, false));
    }
    let is_branch_name =
        Branch::name_is_valid(source).map_err(|error| git_err(OP_BRANCH_NAME_IS_VALID, error))?;
    let branch_ref = format!("{LOCAL_BRANCH_REF_PREFIX}{source}");
    if is_branch_name {
        match repo.find_reference(&branch_ref) {
            Ok(reference) => {
                if allow_non_branch_source && local_tag_source(repo, source)?.is_some() {
                    return Err(Error::Validation { reason: AMBIGUOUS_PUSH_SOURCE.to_owned() });
                }
                let oid = reference.target().ok_or_else(|| Error::Validation {
                    reason: BRANCH_WITHOUT_TARGET.to_owned(),
                })?;
                return Ok((branch_ref, oid, false));
            }
            Err(error) if error.code() == ErrorCode::NotFound && allow_non_branch_source => {}
            Err(error) if error.code() == ErrorCode::NotFound => {
                return Err(git_err(OP_FIND_LOCAL_BRANCH, error));
            }
            Err(error) => return Err(git_err(OP_FIND_LOCAL_BRANCH, error)),
        }
    }
    if !allow_non_branch_source {
        return Err(Error::Validation { reason: INVALID_BRANCH_NAME.to_owned() });
    }
    if let Some(tag) = local_tag_source(repo, source)? {
        return Ok(tag);
    }
    let object =
        repo.revparse_single(source).map_err(|error| git_err(OP_FIND_LOCAL_BRANCH, error))?;
    Ok((object.id().to_string(), object.id(), false))
}

fn local_tag_source(
    repo: &Repository,
    tag_name: &str,
) -> Result<Option<(String, Oid, bool)>, Error> {
    if !git2::Tag::is_valid_name(tag_name) {
        return Ok(None);
    }
    let tag_ref = format!("{LOCAL_TAG_REF_PREFIX}{tag_name}");
    let reference = match repo.find_reference(&tag_ref) {
        Ok(reference) => reference,
        Err(error) if error.code() == ErrorCode::NotFound => return Ok(None),
        Err(error) => return Err(git_err(OP_FIND_LOCAL_TAG, error)),
    };
    let oid = reference
        .target()
        .ok_or_else(|| Error::Validation { reason: PUSH_REF_WITHOUT_TARGET.to_owned() })?;
    Ok(Some((tag_ref, oid, true)))
}

pub(crate) fn rewritten_configured_url(
    repo_path: &str,
    environment: GitEnvironmentPolicy,
    url: &str,
) -> Result<String, Error> {
    remote_urls::rewritten_url(repo_path, environment, url)
}

pub(crate) fn effective_remote_url(
    repo: &Repository,
    repo_path: &str,
    remote_name: &str,
    environment: GitEnvironmentPolicy,
    url_intent: RemoteIntent,
) -> Result<String, Error> {
    let ssh_url = || match url_intent {
        RemoteIntent::Fetch => {
            remote_urls::effective_fetch_url(repo_path, remote_name, environment)
        }
        RemoteIntent::Push => remote_urls::effective_push_url(repo_path, remote_name, environment),
    };
    if environment == GitEnvironmentPolicy::HonourCaller {
        return ssh_url();
    }
    let remote = find_remote(repo, remote_name)?;
    let configured_url = match url_intent {
        RemoteIntent::Fetch => fetch_url(&remote)?,
        RemoteIntent::Push => push_url(&remote)?,
    };
    if is_ssh(configured_url)? { ssh_url() } else { Ok(configured_url.to_owned()) }
}

pub fn remote_tip(
    repo_path: &str,
    remote_name: &str,
    branch_name: &str,
    source: &dyn CredentialSource,
    environment: GitEnvironmentPolicy,
) -> Result<String, Error> {
    let repo = crate::caller_config::open(repo_path, environment)?;
    let remote_name = validated_remote_name(remote_name)?;
    let (branch_ref, _) = deletion_target(branch_name)?;
    let effective_url =
        effective_remote_url(&repo, repo_path, &remote_name, environment, RemoteIntent::Push)?;
    let context =
        SshContext { remote_name: Some(&remote_name), ..SshContext::new(&repo, environment) };
    let advertised_oid =
        advertise(&repo, &effective_url, &branch_ref, RemoteIntent::Push, source, context)?.2;
    advertised_oid
        .map(|oid| oid.to_string())
        .ok_or(Error::GitRefNotFound { operation: OP_LIST_REMOTE_HEADS, git_ref: branch_ref })
}

pub fn pushes_to_default_branch(
    repo_path: &str,
    request: &PushRefspecRequest,
    source: &dyn CredentialSource,
    checkpoint: &dyn Fn(TransportCheckpointPhase) -> Result<(), Error>,
    environment: GitEnvironmentPolicy,
) -> Result<Option<bool>, Error> {
    require_push_address(repo_path, request, environment)?;
    let repo = crate::caller_config::open(repo_path, environment)?;
    let remote_name = validated_remote_name(&request.remote_name)?;
    let (branch_ref, _) = deletion_target(&request.destination_branch)?;
    let url =
        effective_remote_url(&repo, repo_path, &remote_name, environment, RemoteIntent::Push)?;
    let context = SshContext {
        remote_name: Some(&remote_name),
        checkpoint: Some(checkpoint),
        ..SshContext::new(&repo, environment)
    };
    let (mut remote, session, _) =
        advertise(&repo, &url, &branch_ref, RemoteIntent::Push, source, context)?;
    checkpoint(TransportCheckpointPhase::BeforeDispatch)?;
    remote_default_branch(&mut remote, &session, &branch_ref)
}

pub fn remote_refs(
    repo_path: &str,
    remote_name: &str,
    pattern: Option<&str>,
    source: &dyn CredentialSource,
    environment: GitEnvironmentPolicy,
) -> Result<Vec<shared_types::AdvertisedRef>, Error> {
    let repo = crate::caller_config::open(repo_path, environment)?;
    let remote_name = validated_remote_name(remote_name)?;
    let effective_url =
        effective_remote_url(&repo, repo_path, &remote_name, environment, RemoteIntent::Fetch)?;
    let context =
        SshContext { remote_name: Some(&remote_name), ..SshContext::new(&repo, environment) };
    let (mut remote, session) =
        anonymous_session(&repo, &effective_url, RemoteIntent::Fetch, source, context)?;
    let tail = pattern.map(|pattern| format!("{REF_SEPARATOR}{pattern}"));
    let advertised = read_advertised_heads(&mut remote, &session, RemoteIntent::Fetch, |heads| {
        let mut advertised = Vec::new();
        for head in heads {
            let name = advertised_head_name(head)?;
            if tail.as_deref().is_none_or(|tail| matches_ref_tail(tail, name)) {
                advertised.push(shared_types::AdvertisedRef {
                    name: name.to_owned(),
                    oid: head.oid().to_string(),
                });
            }
        }
        Ok(advertised)
    })?;
    session.authenticated()?;
    Ok(advertised)
}

fn matches_ref_tail(tail: &str, name: &str) -> bool {
    let options = WildOptions { path_name: false, fold_case: false };
    let candidate = format!("{REF_SEPARATOR}{name}");
    wildmatch(format!("*{tail}").as_bytes(), candidate.as_bytes(), options)
}

pub fn delete_remote_branch(
    repo_path: &str,
    request: &DeleteRemoteBranchRequest,
    source: &dyn CredentialSource,
    environment: GitEnvironmentPolicy,
) -> Result<DeleteRemoteBranchOutcome, Error> {
    delete_remote_branch_with_checkpoint(repo_path, request, source, &|_| Ok(()), environment)
}

pub fn delete_remote_branch_with_checkpoint(
    repo_path: &str,
    request: &DeleteRemoteBranchRequest,
    source: &dyn CredentialSource,
    checkpoint: &dyn Fn(TransportCheckpointPhase) -> Result<(), Error>,
    environment: GitEnvironmentPolicy,
) -> Result<DeleteRemoteBranchOutcome, Error> {
    let repo = crate::caller_config::open(repo_path, environment)?;
    let remote_name = validated_remote_name(&request.remote_name)?;
    let (branch_ref, branch_name) = deletion_target(&request.branch_name)?;
    let expected_oid = expected_remote_oid(request.expected_remote_oid.as_deref())?;
    let refspec = format!(":{branch_ref}");
    let effective_url =
        effective_remote_url(&repo, repo_path, &remote_name, environment, RemoteIntent::Push)?;
    let context = SshContext {
        remote_name: Some(&remote_name),
        checkpoint: Some(checkpoint),
        ..SshContext::new(&repo, environment)
    };
    let (mut remote, session, advertised_oid) =
        advertise(&repo, &effective_url, &branch_ref, RemoteIntent::Push, source, context)?;
    let refused = |observed_oid: Option<Oid>| match expected_oid.or(advertised_oid) {
        Some(expected_oid) => Error::RemoteBranchDeleteRefused {
            remote_name: remote_name.clone(),
            branch_name: branch_name.clone(),
            expected_remote_oid: expected_oid.to_string(),
            advertised_remote_oid: observed_oid.map(|oid| oid.to_string()),
        },
        None => Error::GitRefNotFound { operation: OP_PUSH, git_ref: branch_ref.clone() },
    };
    if advertised_oid.is_none()
        || expected_oid.is_some_and(|expected| advertised_oid != Some(expected))
    {
        return Err(refused(advertised_oid));
    }
    let expected_delete_oid = advertised_oid.ok_or_else(|| refused(None))?;
    checkpoint(TransportCheckpointPhase::PushBeforeUpload)?;
    let warning = pre_push_hook::run(
        &repo,
        environment,
        &remote_name,
        &session.url,
        pre_push_hook::PushRefs {
            skip_lfs_push: false,
            local_ref: None,
            local_oid: None,
            remote_ref: &branch_ref,
            remote_oid: advertised_oid,
        },
    )?;
    let rejections = Cell::new(Vec::new());
    let negotiation_failure = RefCell::new(None);
    let deleted_oid = Cell::new(None);
    let push_result = {
        let (mut callbacks, proxy) = session.connection_options(&remote, RemoteIntent::Push)?;
        callbacks.push_negotiation(|updates| {
            let observed = updates
                .iter()
                .find(|update| update.dst_refname_bytes() == branch_ref.as_bytes())
                .map(|update| update.src())
                .filter(|oid| !oid.is_zero());
            let result = if observed != Some(expected_delete_oid) {
                Err(refused(observed))
            } else {
                deleted_oid.set(observed);
                checkpoint(TransportCheckpointPhase::PushBeforeUpload)
                    .and_then(|()| checkpoint(TransportCheckpointPhase::PushBeforeUpload))
            };
            match result {
                Ok(()) => Ok(()),
                Err(error) => {
                    *negotiation_failure.borrow_mut() = Some(error);
                    Err(git2::Error::from_str(DELETE_NEGOTIATION_REFUSED))
                }
            }
        });
        callbacks.push_update_reference(|ref_name, status| {
            if let Some(status) = status {
                record_push_status(&rejections, &session.url, ref_name, status);
            }
            Ok(())
        });
        let mut options = PushOptions::new();
        options.remote_callbacks(callbacks).proxy_options(proxy);
        options.follow_redirects(RemoteRedirect::None);
        remote.push(&[refspec], Some(&mut options))
    };
    if let Some(error) = negotiation_failure.into_inner() {
        session.release()?;
        return Err(error);
    }
    push_result.map_err(|err| session.error(OP_PUSH, err))?;
    session.authenticated()?;
    let rejected = bounded_push_rejections(rejections.take());
    if !rejected.is_empty() {
        return Err(Error::PushRejected { remote_name, rejections: rejected });
    }
    let mut warnings: Vec<_> = warning.into_iter().collect();
    if remove_deleted_tracking_refs(&repo, &remote_name, &branch_ref, environment).is_err() {
        warnings.push(shared_types::PushWarning::TrackingRefStale);
    }
    Ok(DeleteRemoteBranchOutcome {
        remote_name,
        branch_name,
        deleted_remote_oid: deleted_oid
            .get()
            .ok_or(Error::GitRefNotFound { operation: OP_PUSH, git_ref: branch_ref })?
            .to_string(),
        warnings,
    })
}

fn deletion_target(name: &str) -> Result<(String, String), Error> {
    if let Some(tag) = name.strip_prefix(LOCAL_TAG_REF_PREFIX) {
        validated_tag_name(tag)?;
        return Ok((name.to_owned(), name.to_owned()));
    }
    let short_name = match name.strip_prefix(LOCAL_BRANCH_REF_PREFIX) {
        Some(short_name) => short_name,
        None => name,
    };
    let branch_name = validated_branch_name(short_name)?;
    Ok((format!("{LOCAL_BRANCH_REF_PREFIX}{branch_name}"), branch_name))
}

fn advertise<'repo, 'source>(
    repo: &'repo Repository,
    effective_url: &str,
    ref_name: &str,
    intent: RemoteIntent,
    source: &'source dyn CredentialSource,
    context: SshContext<'_, 'source>,
) -> Result<(Remote<'repo>, RemoteSession<'source>, Option<Oid>), Error> {
    let (mut remote, session) = anonymous_session(repo, effective_url, intent, source, context)?;
    let advertised_oid = advertised_branch_oid(&mut remote, ref_name, &session, intent)?;
    session.authenticated()?;
    Ok((remote, session, advertised_oid))
}

fn advertised_branch_oid(
    remote: &mut Remote<'_>,
    branch_ref: &str,
    session: &RemoteSession<'_>,
    intent: RemoteIntent,
) -> Result<Option<Oid>, Error> {
    read_advertised_heads(remote, session, intent, |heads| advertised_ref_oid(heads, branch_ref))
}

fn anonymous_session<'repo, 'source>(
    repo: &'repo Repository,
    effective_url: &str,
    intent: RemoteIntent,
    source: &'source dyn CredentialSource,
    context: SshContext<'_, 'source>,
) -> Result<(Remote<'repo>, RemoteSession<'source>), Error> {
    let remote = repo
        .remote_anonymous_effective(effective_url)
        .map_err(|_| Error::RemoteTransport { reason: INVALID_EFFECTIVE_REMOTE_URL })?;
    let session = RemoteSession::open(push_url(&remote)?, source, intent, context)?;
    Ok((remote, session))
}

fn read_advertised_heads<T>(
    remote: &mut Remote<'_>,
    session: &RemoteSession<'_>,
    intent: RemoteIntent,
    read: impl FnOnce(&[RemoteHead<'_>]) -> Result<T, Error>,
) -> Result<T, Error> {
    let connection = session.connect(remote, intent, || true)?;
    let heads = connection.list().map_err(|err| session.error(OP_LIST_REMOTE_HEADS, err))?;
    read(heads)
}

pub(crate) fn advertised_ref_oid(
    heads: &[RemoteHead<'_>],
    ref_name: &str,
) -> Result<Option<Oid>, Error> {
    for head in heads {
        if advertised_head_name(head)? == ref_name {
            return Ok(Some(head.oid()));
        }
    }
    Ok(None)
}

fn record_push_status(
    rejections: &Cell<Vec<PushRejection>>,
    url: &str,
    ref_name: &str,
    status: &str,
) {
    let mut recorded = rejections.take();
    recorded.push(PushRejection {
        ref_name: sanitized_rejected_ref_name(&scrubbed_detail(ref_name, url)),
        reason: scrubbed_detail(status, url),
    });
    rejections.set(bounded_push_rejections(recorded));
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PushDecision {
    Push,
    AlreadyApplied,
    LeaseMismatch,
}

pub(crate) enum AdvertisedPush {
    Applied,
    AlreadyApplied,
    LeaseMismatch { observed_oid: Option<Oid> },
    Refused { rejections: Vec<PushRejection>, observed_oid: Option<Oid> },
}

pub(crate) struct LeasedRef<'a> {
    pub(crate) branch_ref: &'a str,
    pub(crate) source_oid: Oid,
    pub(crate) lfs_allowed: &'a [LfsAllowance],
}

fn fetch_before_lease(
    repo: &Repository,
    remote: &mut Remote<'_>,
    session: &RemoteSession<'_>,
    source: &dyn CredentialSource,
    leased: &LeasedRef<'_>,
    decide: &impl Fn(Option<Oid>) -> Result<PushDecision, Error>,
) -> Result<Vec<Oid>, Error> {
    let environment = GitEnvironmentPolicy::ScrubInherited;
    if !is_partial(repo, environment)? {
        return Ok(Vec::new());
    }
    let observed = advertised_branch_oid(remote, leased.branch_ref, session, RemoteIntent::Push)?;
    session.authenticated()?;
    let advertised = advertised_tips(remote)?;
    if !matches!(decide(observed)?, PushDecision::Push) {
        return Ok(advertised);
    }
    let contents = PushContents {
        url: &session.url,
        source,
        advertised: advertised.clone(),
        pushed: leased.source_oid,
    };
    fetch_for_push(repo, environment, contents)?;
    Ok(advertised)
}

pub(crate) fn force_push_ref_under_lease(
    repo: &Repository,
    remote: &mut Remote<'_>,
    source: &dyn CredentialSource,
    leased: &LeasedRef<'_>,
    decide: impl Fn(Option<Oid>) -> Result<PushDecision, Error>,
) -> Result<AdvertisedPush, Error> {
    let &LeasedRef { branch_ref, source_oid, lfs_allowed } = leased;
    validated_push_refspec(&format!("{FORCE_REFSPEC_PREFIX}{branch_ref}:{branch_ref}"))
        .map_err(|error| error.with_dispatch_phase(DispatchPhase::PreSend))?;
    let refspec = format!("{FORCE_REFSPEC_PREFIX}{source_oid}:{branch_ref}");
    let url = push_url(remote)
        .map_err(|error| error.with_dispatch_phase(DispatchPhase::PreSend))?
        .to_string();
    let context = SshContext::new(repo, GitEnvironmentPolicy::ScrubInherited);
    let session = RemoteSession::open(&url, source, RemoteIntent::Push, context)
        .map_err(|error| error.with_dispatch_phase(DispatchPhase::PreSend))?;
    let advertised = fetch_before_lease(repo, remote, &session, source, leased, &decide)
        .map_err(|error| error.with_dispatch_phase(DispatchPhase::PreSend))?;
    let content = lfs_push::LfsPush {
        remote_name: remote
            .name()
            .map_err(|error| git_err(OP_PUSH, error).with_dispatch_phase(DispatchPhase::PreSend))?,
        url: &url,
        destination_ref: branch_ref,
        tip: source_oid,
        advertised: &advertised,
        allowed: lfs_allowed,
        environment: GitEnvironmentPolicy::ScrubInherited,
    };
    lfs_push::upload_or_refuse(repo, &content, &|| Ok(()))
        .map_err(|error| error.with_dispatch_phase(DispatchPhase::PreSend))?;
    let rejections: Cell<Vec<PushRejection>> = Cell::new(Vec::new());
    {
        let (mut callbacks, proxy) = session.connection_options(remote, RemoteIntent::Push)?;
        callbacks.push_update_reference(|ref_name, status| {
            if let Some(status) = status {
                record_push_status(&rejections, &session.url, ref_name, status);
            }
            Ok(())
        });
        let mut options = PushOptions::new();
        options.remote_callbacks(callbacks).proxy_options(proxy);
        options.follow_redirects(RemoteRedirect::None);
        let mut connection = session
            .connect(remote, RemoteIntent::Push, || true)
            .map_err(|err| err.with_dispatch_phase(DispatchPhase::PreSend))?;
        let heads = connection.list().map_err(|err| {
            session.error(OP_LIST_REMOTE_HEADS, err).with_dispatch_phase(DispatchPhase::PreSend)
        })?;
        let observed_oid = advertised_ref_oid(heads, branch_ref)?;
        match decide(observed_oid)
            .map_err(|error| error.with_dispatch_phase(DispatchPhase::PreSend))?
        {
            PushDecision::AlreadyApplied => {
                session.release()?;
                return Ok(AdvertisedPush::AlreadyApplied);
            }
            PushDecision::LeaseMismatch => {
                session.release()?;
                return Ok(AdvertisedPush::LeaseMismatch { observed_oid });
            }
            PushDecision::Push => {}
        }
        connection.remote().push(&[refspec], Some(&mut options)).map_err(|err| {
            session.error(OP_PUSH, err).with_dispatch_phase(DispatchPhase::PostSend)
        })?;
    }
    session.authenticated().map_err(|error| error.with_dispatch_phase(DispatchPhase::PostSend))?;
    let rejected = bounded_push_rejections(rejections.take());
    if rejected.is_empty() {
        return Ok(AdvertisedPush::Applied);
    }
    let observed_oid = advertised_branch_oid(remote, branch_ref, &session, RemoteIntent::Push)
        .map_err(|error| error.with_dispatch_phase(DispatchPhase::PostSend))?;
    session.release().map_err(|error| error.with_dispatch_phase(DispatchPhase::PostSend))?;
    Ok(AdvertisedPush::Refused { rejections: rejected, observed_oid })
}

pub(crate) fn find_remote<'repo>(
    repo: &'repo Repository,
    remote_name: &str,
) -> Result<Remote<'repo>, Error> {
    repo.find_remote(remote_name).map_err(|err| git_err(OP_FIND_REMOTE, err))
}

pub(crate) fn local_branch_oid(repo: &Repository, branch_ref: &str) -> Result<Oid, Error> {
    repo.find_reference(branch_ref)
        .map_err(|err| git_err(OP_FIND_LOCAL_BRANCH, err))?
        .target()
        .ok_or_else(|| Error::Validation { reason: BRANCH_WITHOUT_TARGET.to_string() })
}

pub(crate) fn filesystem_push_path(
    repo: &Repository,
    remote: &Remote<'_>,
) -> Result<Option<PathBuf>, Error> {
    filesystem_remote_path(push_url(remote)?, Some(remote_base(repo)))
}

pub(crate) fn remote_base(repo: &Repository) -> &Path {
    match repo.workdir() {
        Some(workdir) => workdir,
        None => repo.path(),
    }
}

fn is_fast_forward(repo: &Repository, local_oid: Oid, remote_oid: Oid) -> Result<bool, Error> {
    if local_oid == remote_oid {
        return Ok(true);
    }
    match repo.find_commit(local_oid).and_then(|_| repo.find_commit(remote_oid)) {
        Ok(_) => repo
            .graph_descendant_of(local_oid, remote_oid)
            .map_err(|err| git_err(OP_GRAPH_DESCENDANT, err)),
        Err(err) if err.code() == ErrorCode::NotFound => Ok(false),
        Err(err) => Err(git_err(OP_FIND_REMOTE_COMMIT, err)),
    }
}

pub(crate) fn classify_remote_url(url: &str, base: Option<&Path>) -> Result<RemoteEndpoint, Error> {
    match filesystem_remote_path(url, base)? {
        Some(_) => Ok(RemoteEndpoint::Local),
        None => Ok(RemoteEndpoint::Network(RemoteIdentity::parse(url)?)),
    }
}

pub fn remote_credential_identity(url: &str) -> Result<Option<RemoteIdentity>, Error> {
    if is_filesystem_url(url) {
        return Ok(None);
    }
    Ok(Some(RemoteIdentity::parse(url)?))
}

pub fn configured_remote_credential_identity(
    repo_path: &str,
    remote_name: &str,
    intent: RemoteIntent,
    environment: GitEnvironmentPolicy,
) -> Result<Option<RemoteIdentity>, Error> {
    if remote_name.contains(SCHEME_SEPARATOR) {
        return remote_credential_identity(remote_name);
    }
    let name = validated_remote_name(remote_name)?;
    let url = if environment == GitEnvironmentPolicy::HonourCaller {
        match intent {
            RemoteIntent::Fetch => remote_urls::effective_fetch_url(repo_path, &name, environment)?,
            RemoteIntent::Push => remote_urls::effective_push_url(repo_path, &name, environment)?,
        }
    } else {
        let repo = crate::caller_config::open(repo_path, environment)?;
        let remote = find_remote(&repo, &name)?;
        match intent {
            RemoteIntent::Fetch => fetch_url(&remote)?.to_owned(),
            RemoteIntent::Push => push_url(&remote)?.to_owned(),
        }
    };
    remote_credential_identity(&url)
}

pub(crate) fn filesystem_location<'a>(url: &'a str, base: Option<&Path>) -> Option<Cow<'a, Path>> {
    if !is_filesystem_url(url) {
        return None;
    }
    Some(match (url.strip_prefix(FILE_SCHEME_PREFIX), base) {
        (Some(path), _) => Cow::Borrowed(Path::new(path)),
        (None, Some(base)) if !url.is_empty() => Cow::Owned(base.join(url)),
        (None, _) => Cow::Borrowed(Path::new(url)),
    })
}

pub(crate) fn filesystem_remote_path(
    url: &str,
    base: Option<&Path>,
) -> Result<Option<PathBuf>, Error> {
    let Some(location) = filesystem_location(url, base) else {
        return Ok(None);
    };
    let location = location
        .to_str()
        .ok_or_else(|| Error::Validation { reason: NON_UTF8_REMOTE_URL.to_string() })?;
    canonical_input_path(location).map(Some).map_err(|_| Error::Validation {
        reason: format!("{LOCAL_REMOTE_UNRESOLVABLE}: '{}'", url_without_userinfo(url)),
    })
}

pub(crate) fn is_filesystem_url(url: &str) -> bool {
    url.starts_with(FILE_SCHEME_PREFIX)
        || !(url.contains(SCHEME_SEPARATOR) || is_scp_like_remote_url(url))
}

pub(crate) fn fetch_url<'a>(remote: &'a Remote<'_>) -> Result<&'a str, Error> {
    remote.url().map_err(|_| Error::Validation { reason: NON_UTF8_REMOTE_URL.to_string() })
}

pub(crate) fn push_url<'a>(remote: &'a Remote<'_>) -> Result<&'a str, Error> {
    match remote
        .pushurl()
        .map_err(|_| Error::Validation { reason: NON_UTF8_REMOTE_URL.to_string() })?
    {
        Some(url) if !url.is_empty() => Ok(url),
        _ => fetch_url(remote),
    }
}

pub(crate) fn validated_remote_name(name: &str) -> Result<String, Error> {
    if name.is_empty()
        || name.len() > MAX_REMOTE_NAME_LENGTH
        || name.as_bytes().contains(&0)
        || name.chars().any(char::is_control)
        || !Remote::is_valid_name(name)
    {
        return Err(Error::Validation { reason: INVALID_REMOTE_NAME.to_string() });
    }
    Ok(name.to_string())
}

pub(crate) fn validated_branch_name(name: &str) -> Result<String, Error> {
    if name.is_empty()
        || name.len() > MAX_BRANCH_NAME_LENGTH
        || name.as_bytes().contains(&0)
        || name.chars().any(char::is_control)
    {
        return Err(Error::Validation { reason: INVALID_BRANCH_NAME.to_string() });
    }
    if !Branch::name_is_valid(name).map_err(|err| git_err(OP_BRANCH_NAME_IS_VALID, err))? {
        return Err(Error::Validation { reason: INVALID_BRANCH_NAME.to_string() });
    }
    Ok(name.to_string())
}

fn validated_tag_name(name: &str) -> Result<String, Error> {
    if name.is_empty()
        || name.len() > MAX_BRANCH_NAME_LENGTH
        || name.as_bytes().contains(&0)
        || name.chars().any(char::is_control)
        || !git2::Tag::is_valid_name(name)
    {
        return Err(Error::Validation { reason: INVALID_PUSH_TAG_NAME.to_string() });
    }
    Ok(name.to_string())
}

fn refuse_guarded_case_variant(name: &str) -> Result<(), Error> {
    if [LOCAL_BRANCH_REF_PREFIX, LOCAL_TAG_REF_PREFIX]
        .iter()
        .any(|prefix| strip_prefix_ignore_case(name, prefix).is_some())
    {
        return Err(Error::Validation { reason: INVALID_PUSH_DESTINATION_REF.to_string() });
    }
    Ok(())
}

fn validated_push_destination_ref(name: &str) -> Result<String, Error> {
    if name.is_empty()
        || name.len() > MAX_PUSH_DESTINATION_REF_LENGTH
        || name.as_bytes().contains(&0)
        || name.chars().any(char::is_control)
        || !git2::Reference::is_valid_name(name)
    {
        return Err(Error::Validation { reason: INVALID_PUSH_DESTINATION_REF.to_string() });
    }
    Ok(name.to_string())
}

fn validated_fetch_refspecs(refspecs: &[String]) -> Result<Vec<String>, Error> {
    if refspecs.is_empty() {
        return Err(Error::Validation { reason: REFSPEC_REQUIRED.to_string() });
    }
    let mut validated = Vec::with_capacity(refspecs.len());
    for refspec in refspecs {
        validated.push(validated_fetch_refspec(refspec)?);
    }
    Ok(validated)
}

fn refuse_checked_out_fetch_destination(
    repo: &Repository,
    refspecs: &[String],
) -> Result<(), Error> {
    let head = match repo.head() {
        Ok(head) => head,
        Err(error) if matches!(error.code(), ErrorCode::UnbornBranch | ErrorCode::NotFound) => {
            return Ok(());
        }
        Err(error) => return Err(git_err(OP_FETCH, error)),
    };
    if !head.is_branch() {
        return Ok(());
    }
    let name = head.name().map_err(|error| git_err(OP_FETCH, error))?;
    for refspec in refspecs {
        if refspec.starts_with(REFSPEC_NEGATIVE_PREFIX) {
            continue;
        }
        let body = refspec.trim_start_matches(REFSPEC_FORCE_PREFIX);
        let Some((_, destination)) = body.split_once(REFSPEC_DESTINATION_SEPARATOR) else {
            continue;
        };
        let hits_head = match destination.split_once(REFSPEC_WILDCARD) {
            Some((prefix, suffix)) => name.starts_with(prefix) && name.ends_with(suffix),
            None => destination == name,
        };
        if hits_head {
            return Err(Error::Validation {
                reason: format!("{FETCH_CHECKED_OUT_BRANCH_REFUSED}: {refspec}"),
            });
        }
    }
    Ok(())
}

fn remote_default_branch(
    remote: &mut Remote<'_>,
    session: &RemoteSession<'_>,
    branch_ref: &str,
) -> Result<Option<bool>, Error> {
    let (callbacks, proxy) = session.connection_options(remote, RemoteIntent::Push)?;
    let connection = remote
        .connect_auth_with_checkpoint(
            Direction::Fetch,
            Box::new(callbacks),
            proxy,
            RemoteRedirect::None,
            || true,
        )
        .map_err(|error| session.error(OP_CONNECT_REMOTE, error))?;
    let heads = connection.list().map_err(|error| session.error(OP_LIST_REMOTE_HEADS, error))?;
    let target = heads
        .iter()
        .find(|head| head.name_bytes() == Some(HEAD_REF_BYTES))
        .and_then(|head| head.symref_target_bytes());
    Ok(target.map(|target| target == branch_ref.as_bytes()))
}

pub fn rejected_push(
    repo_path: &str,
    request: &PushRefspecRequest,
    list_limit: usize,
    source: &dyn CredentialSource,
    environment: GitEnvironmentPolicy,
) -> Result<shared_types::RejectedPush, Error> {
    let repo = crate::caller_config::open(repo_path, environment)?;
    let remote_name = validated_remote_name(&request.remote_name)?;
    let branch = match request.destination_branch.strip_prefix(LOCAL_BRANCH_REF_PREFIX) {
        Some(branch) => validated_branch_name(branch)?,
        None if request.destination_branch.starts_with(FULL_REF_PREFIX) => {
            return Err(Error::Validation { reason: REJECTED_PUSH_BRANCH_REQUIRED.to_owned() });
        }
        None => validated_branch_name(&request.destination_branch)?,
    };
    let branch_ref = format!("{LOCAL_BRANCH_REF_PREFIX}{branch}");
    let (source_ref, local, _) = resolve_push_source(&repo, &request.source_branch, true)?;
    let known = match source_ref.strip_prefix(LOCAL_BRANCH_REF_PREFIX) {
        Some(branch) => crate::stack_repository::branch_positions(&repo, branch, local)?,
        None => vec![local],
    };
    let url =
        effective_remote_url(&repo, repo_path, &remote_name, environment, RemoteIntent::Push)?;
    let context =
        SshContext { remote_name: Some(&remote_name), ..SshContext::new(&repo, environment) };
    let (mut remote, session, tip) =
        advertise(&repo, &url, &branch_ref, RemoteIntent::Push, source, context)?;
    let is_default_branch = remote_default_branch(&mut remote, &session, &branch_ref)?;
    let comparison = if let Some(tip) = tip {
        if !repo.odb().map_err(|error| git_err(OP_FETCH, error))?.exists(tip) {
            let (callbacks, proxy) = session.connection_options(&remote, RemoteIntent::Push)?;
            let mut options = FetchOptions::new();
            options.remote_callbacks(callbacks).proxy_options(proxy);
            options
                .follow_redirects(RemoteRedirect::None)
                .prune(FetchPrune::Off)
                .download_tags(AutotagOption::None);
            let (downloaded, closed) = download_and_disconnect(&mut remote, &[branch_ref], options);
            downloaded.map_err(|error| session.error(OP_FETCH, error))?;
            closed.map_err(|error| session.error(OP_FETCH, error))?;
            session.authenticated()?;
        }
        crate::push_loss::remote_commit_loss(&repo, known, local, tip, list_limit)?
    } else {
        shared_types::RemoteCommitLoss::Unknown
    };
    Ok(shared_types::RejectedPush {
        branch_name: branch,
        local_oid: local.to_string(),
        remote_url: url_without_userinfo(&url),
        remote_oid: tip.map(|oid| oid.to_string()),
        is_default_branch,
        comparison,
    })
}
