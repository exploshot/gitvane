use std::collections::BTreeSet;
use std::os::unix::process::CommandExt;
use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

use git2::{
    AutotagOption, Branch, Cred, CredentialType, Direction, ErrorCode, FetchOptions, FetchPrune,
    Oid, PushOptions, Remote, RemoteCallbacks, RemoteHead, RemoteRedirect, RemoteUpdateFlags,
    Repository,
};
use rustix::process::{Pid, Signal, kill_process_group};
use shared_errors::{DispatchPhase, Error, PushRejection};

use crate::{
    credentials::{CredentialSource, RemoteIdentity, RemoteIntent},
    git_environment::{caller_fetch_values, spawn_error},
    pre_push_hook,
    ref_prefixes::{LOCAL_BRANCH_REF_PREFIX, REMOTE_BRANCH_REF_PREFIX},
    remote_guard::{
        CredentialAttempts, FirstSeen, bounded_push_rejections, certificate_pin,
        classify_remote_error, credential_request, into_cred, is_scp_like_remote_url,
        sanitized_rejected_ref_name, scrub_userinfo, scrubbed_detail, url_without_userinfo,
        validated_fetch_refspec, validated_push_refspec,
    },
    repository::{git_err, open_repository},
    validation::canonical_input_path,
};

#[path = "ssh_transport.rs"]
mod ssh_transport;

pub use ssh_transport::ssh_login_user;

const SCHEME_SEPARATOR: &str = "://";
const FILE_SCHEME_PREFIX: &str = "file://";
const FORCE_REFSPEC_PREFIX: &str = "+";
const PLAIN_REFSPEC_PREFIX: &str = "";
const NON_FAST_FORWARD_STATUS: &str = "non-fast-forward";
const FETCH_FIRST_STATUS: &str = "fetch first";
const MAX_REMOTE_NAME_LENGTH: usize = 255;
const MAX_BRANCH_NAME_LENGTH: usize = 255;
const INVALID_REMOTE_BRANCH_OID: &str = "expected remote oid is not a full hexadecimal object id";
const INVALID_PUSH_SOURCE: &str = "push source must resolve to a local commit";
const INVALID_EFFECTIVE_REMOTE_URL: &str = "effective remote URL is invalid";
const PUSH_EXPECTED_OID_MISMATCH: &str = "expected remote oid changed";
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
const REFSPEC_REQUIRED: &str = "fetch requires at least one explicit refspec";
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
const INVALID_FETCH_PRUNE: &str = "fetch prune configuration is not a boolean";
const TAG_OPT_ALL: &str = "--tags";
const TAG_OPT_NONE: &str = "--no-tags";
const INVALID_TAG_OPT: &str = "remote tagOpt must be --tags or --no-tags";
const AMBIGUOUS_PUSH_SOURCE: &str = "push source names both a local branch and a tag";
const PUSH_TAG_ALREADY_EXISTS: &str = "already exists";
const LOCAL_REMOTE_WITHOUT_CREDENTIALS: &str =
    "a filesystem remote must not be handed network credentials";
const LOCAL_REMOTE_UNRESOLVABLE: &str = "filesystem remote path cannot be resolved";
const CREDENTIAL_CALLBACK_FAILED: &str = "credential callback failed";
const REMOTE_SHOW_OPERATION: &str = "remote_show";
const REMOTE_MUTATION_OPERATION: &str = "remote_mutation";
const GIT_PROGRAM: &str = "git";
const GIT_DIRECTORY_FLAG: &str = "-C";
const REMOTE_COMMAND: &str = "remote";
const SHOW_COMMAND: &str = "show";
const ADD_COMMAND: &str = "add";
const REMOVE_COMMAND: &str = "remove";
const RENAME_COMMAND: &str = "rename";
const END_OF_OPTIONS: &str = "--";
const PROCESS_EXIT_UNAVAILABLE: &str = "git remote show terminated without an exit code";
const REMOTE_SHOW_STDOUT_PIPE_UNAVAILABLE: &str = "git remote show stdout pipe is unavailable";
const REMOTE_SHOW_STDERR_PIPE_UNAVAILABLE: &str = "git remote show stderr pipe is unavailable";
const REMOTE_SHOW_STDOUT_READER_FAILED: &str = "git remote show stdout reader failed";
const REMOTE_SHOW_STDERR_READER_FAILED: &str = "git remote show stderr reader failed";
const REMOTE_SHOW_PROCESS_ID_INVALID: &str = "remote show process ID is invalid";
const MUTATION_EXIT_UNAVAILABLE: &str = "git remote mutation terminated without an exit code";
const FETCH_URL_LABEL: &str = "Fetch URL";
const PUSH_URL_LABEL: &str = "Push  URL";
const REMOTE_SHOW_FIELD_SEPARATOR: &str = ": ";
const MAX_REMOTE_SHOW_OUTPUT_BYTES: usize = 256 * 1024;
const REMOTE_SHOW_TIMEOUT: Duration = Duration::from_secs(30);
const REMOTE_SHOW_POLL_INTERVAL: Duration = Duration::from_millis(10);

pub use shared_types::{
    DeleteRemoteBranchOutcome, DeleteRemoteBranchRequest, FetchOutcome, FetchRequest, PushOutcome,
    PushRefspecRequest, PushRequest, RefUpdate, RemoteEntry,
};

struct PushTarget<'a> {
    remote_name: &'a str,
    source_branch: &'a str,
    destination_branch: &'a str,
    force: bool,
    expected_oid: Option<Oid>,
    allow_non_branch_source: bool,
    no_verify: bool,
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

pub fn add_remote(
    repo_path: &str,
    name: &str,
    url: &str,
    environment: crate::git_environment::GitEnvironmentPolicy,
) -> Result<RemoteMutationOutcome, Error> {
    validated_remote_name(name)?;
    mutate_remote(repo_path, &[ADD_COMMAND, END_OF_OPTIONS, name, url], environment)
}

pub fn remove_remote(
    repo_path: &str,
    name: &str,
    environment: crate::git_environment::GitEnvironmentPolicy,
) -> Result<RemoteMutationOutcome, Error> {
    validated_remote_name(name)?;
    mutate_remote(repo_path, &[REMOVE_COMMAND, END_OF_OPTIONS, name], environment)
}

pub fn rename_remote(
    repo_path: &str,
    old_name: &str,
    new_name: &str,
    environment: crate::git_environment::GitEnvironmentPolicy,
) -> Result<RemoteMutationOutcome, Error> {
    validated_remote_name(old_name)?;
    validated_remote_name(new_name)?;
    mutate_remote(repo_path, &[RENAME_COMMAND, END_OF_OPTIONS, old_name, new_name], environment)
}

fn mutate_remote(
    repo_path: &str,
    arguments: &[&str],
    environment: crate::git_environment::GitEnvironmentPolicy,
) -> Result<RemoteMutationOutcome, Error> {
    let repo = open_repository(repo_path)?;
    let mut command = Command::new(GIT_PROGRAM);
    command.arg(GIT_DIRECTORY_FLAG).arg(repo_path);
    crate::git_environment::select_repository_location(&mut command, &repo, environment)?;
    let output = command
        .arg(REMOTE_COMMAND)
        .args(arguments)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| spawn_error(REMOTE_MUTATION_OPERATION, &error))?;
    let status = output.status.code().ok_or_else(|| Error::Git {
        operation: REMOTE_MUTATION_OPERATION,
        detail: MUTATION_EXIT_UNAVAILABLE.to_owned(),
    })?;
    let exit_code = u8::try_from(status).map_err(|error| Error::Git {
        operation: REMOTE_MUTATION_OPERATION,
        detail: error.to_string(),
    })?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    Ok(RemoteMutationOutcome {
        stdout: scrub_userinfo(&stdout),
        stderr: scrub_userinfo(&stderr),
        exit_code,
    })
}

pub fn show_remote(
    repo_path: &str,
    name: &str,
    environment: crate::git_environment::GitEnvironmentPolicy,
) -> Result<RemoteShowOutcome, Error> {
    let repo = open_repository(repo_path)?;
    let mut command = Command::new(GIT_PROGRAM);
    command.arg(GIT_DIRECTORY_FLAG).arg(repo_path);
    crate::git_environment::select_repository_location(&mut command, &repo, environment)?;
    let mut child = command
        .args([REMOTE_COMMAND, SHOW_COMMAND, END_OF_OPTIONS, name])
        .process_group(0)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| spawn_error(REMOTE_SHOW_OPERATION, &error))?;
    let stdout = child.stdout.take().ok_or_else(|| Error::Git {
        operation: REMOTE_SHOW_OPERATION,
        detail: REMOTE_SHOW_STDOUT_PIPE_UNAVAILABLE.to_owned(),
    })?;
    let stderr = child.stderr.take().ok_or_else(|| Error::Git {
        operation: REMOTE_SHOW_OPERATION,
        detail: REMOTE_SHOW_STDERR_PIPE_UNAVAILABLE.to_owned(),
    })?;
    let stdout_reader = thread::spawn(move || {
        crate::capped_output::read_capped_output(stdout, MAX_REMOTE_SHOW_OUTPUT_BYTES)
    });
    let stderr_reader = thread::spawn(move || {
        crate::capped_output::read_capped_output(stderr, MAX_REMOTE_SHOW_OUTPUT_BYTES)
    });
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|error| Error::Git {
            operation: REMOTE_SHOW_OPERATION,
            detail: error.to_string(),
        })? {
            break status;
        }
        if started.elapsed() >= REMOTE_SHOW_TIMEOUT {
            terminate_remote_show(&mut child)?;
            let _ = stdout_reader.join().map_err(|_| Error::Git {
                operation: REMOTE_SHOW_OPERATION,
                detail: REMOTE_SHOW_STDOUT_READER_FAILED.to_owned(),
            })?;
            let _ = stderr_reader.join().map_err(|_| Error::Git {
                operation: REMOTE_SHOW_OPERATION,
                detail: REMOTE_SHOW_STDERR_READER_FAILED.to_owned(),
            })?;
            return Err(Error::GitSubprocessTimeout {
                operation: REMOTE_SHOW_OPERATION,
                timeout_milliseconds: REMOTE_SHOW_TIMEOUT.as_millis() as u64,
            });
        }
        thread::sleep(REMOTE_SHOW_POLL_INTERVAL);
    };
    let (stdout, stdout_exceeded) = stdout_reader
        .join()
        .map_err(|_| Error::Git {
            operation: REMOTE_SHOW_OPERATION,
            detail: REMOTE_SHOW_STDOUT_READER_FAILED.to_owned(),
        })?
        .map_err(|error| Error::Git {
            operation: REMOTE_SHOW_OPERATION,
            detail: error.to_string(),
        })?;
    let (stderr, _stderr_exceeded) = stderr_reader
        .join()
        .map_err(|_| Error::Git {
            operation: REMOTE_SHOW_OPERATION,
            detail: REMOTE_SHOW_STDERR_READER_FAILED.to_owned(),
        })?
        .map_err(|error| Error::Git {
            operation: REMOTE_SHOW_OPERATION,
            detail: error.to_string(),
        })?;
    if stdout_exceeded {
        return Err(Error::OutputLimitExceeded {
            operation: REMOTE_SHOW_OPERATION,
            limit: MAX_REMOTE_SHOW_OUTPUT_BYTES,
        });
    }
    let status = status.code().ok_or_else(|| Error::Git {
        operation: REMOTE_SHOW_OPERATION,
        detail: PROCESS_EXIT_UNAVAILABLE.to_owned(),
    })?;
    let exit_code = u8::try_from(status).map_err(|error| Error::Git {
        operation: REMOTE_SHOW_OPERATION,
        detail: error.to_string(),
    })?;
    let stdout = String::from_utf8(stdout).map_err(|error| Error::Git {
        operation: REMOTE_SHOW_OPERATION,
        detail: error.to_string(),
    })?;
    let stderr = String::from_utf8(stderr).map_err(|error| Error::Git {
        operation: REMOTE_SHOW_OPERATION,
        detail: error.to_string(),
    })?;
    Ok(RemoteShowOutcome {
        stdout: render_remote_show_output(&stdout),
        stderr: scrub_userinfo(&stderr),
        exit_code,
    })
}

fn terminate_remote_show(child: &mut std::process::Child) -> Result<(), Error> {
    let pid = i32::try_from(child.id()).ok().and_then(Pid::from_raw).ok_or_else(|| Error::Git {
        operation: REMOTE_SHOW_OPERATION,
        detail: REMOTE_SHOW_PROCESS_ID_INVALID.to_owned(),
    })?;
    let signal = match kill_process_group(pid, Signal::KILL) {
        Ok(()) | Err(rustix::io::Errno::SRCH) => Ok(()),
        Err(error) => {
            Err(Error::Git { operation: REMOTE_SHOW_OPERATION, detail: error.to_string() })
        }
    };
    if signal.is_err() {
        child.kill().map_err(|error| Error::Git {
            operation: REMOTE_SHOW_OPERATION,
            detail: error.to_string(),
        })?;
    }
    child.wait().map_err(|error| Error::Git {
        operation: REMOTE_SHOW_OPERATION,
        detail: error.to_string(),
    })?;
    signal
}

fn render_remote_show_output(output: &str) -> String {
    let mut rendered = String::with_capacity(output.len());
    for line in output.split_inclusive('\n') {
        let (content, newline) = match line.strip_suffix('\n') {
            Some(content) => (content, "\n"),
            None => (line, ""),
        };
        match content.split_once(REMOTE_SHOW_FIELD_SEPARATOR) {
            Some((label, url))
                if matches!(label.trim_start(), FETCH_URL_LABEL | PUSH_URL_LABEL) =>
            {
                rendered.push_str(label);
                rendered.push_str(REMOTE_SHOW_FIELD_SEPARATOR);
                rendered.push_str(&url_without_userinfo(url));
            }
            _ => rendered.push_str(&scrub_userinfo(content)),
        }
        rendered.push_str(newline);
    }
    rendered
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
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportCheckpointPhase {
    BeforeDispatch,
    FetchBeforeTipUpdate,
    PushBeforeUpload,
}

pub(crate) struct RemoteSession<'a> {
    endpoint: RemoteEndpoint,
    url: String,
    source: &'a dyn CredentialSource,
    failure: FirstSeen<Error>,
    observed_username: FirstSeen<String>,
    attempts: CredentialAttempts,
}

impl<'a> RemoteSession<'a> {
    pub(crate) fn credential_attempted(&self) -> bool {
        !self.attempts.is_empty()
    }

    pub(crate) fn open(url: &str, source: &'a dyn CredentialSource) -> Result<Self, Error> {
        Ok(Self {
            endpoint: classify_remote_url(url)?,
            url: url.to_string(),
            source,
            failure: FirstSeen::default(),
            observed_username: FirstSeen::default(),
            attempts: CredentialAttempts::default(),
        })
    }

    fn identity(&self) -> Option<&RemoteIdentity> {
        match &self.endpoint {
            RemoteEndpoint::Network(identity) => Some(identity),
            RemoteEndpoint::Local => None,
        }
    }

    pub(crate) fn callbacks(&self, intent: RemoteIntent) -> RemoteCallbacks<'_> {
        let endpoint = &self.endpoint;
        let identity = self.identity();
        let source = self.source;
        let failure = &self.failure;
        let observed = &self.observed_username;
        let attempts = &self.attempts;
        let mut callbacks = RemoteCallbacks::new();
        callbacks
            .certificate_check(move |_cert, hostname| certificate_pin(identity, failure, hostname));
        callbacks.credentials(move |url, username_from_url, allowed_types| {
            if let Some(username) = username_from_url {
                observed.record(username.to_string());
            }
            let requested = requested_credential(
                endpoint,
                source,
                attempts,
                url,
                username_from_url,
                allowed_types,
                intent,
            );
            match requested {
                Ok(cred) => Ok(cred),
                Err(err) => {
                    failure.record(err);
                    Err(git2::Error::from_str(CREDENTIAL_CALLBACK_FAILED))
                }
            }
        });
        callbacks
    }

    pub(crate) fn error(&self, operation: &'static str, err: git2::Error) -> Error {
        if let Some(failure) = self.failure.take() {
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

fn requested_credential(
    endpoint: &RemoteEndpoint,
    source: &dyn CredentialSource,
    attempts: &CredentialAttempts,
    url: &str,
    username_from_url: Option<&str>,
    allowed_types: CredentialType,
    intent: RemoteIntent,
) -> Result<Cred, Error> {
    let RemoteEndpoint::Network(identity) = endpoint else {
        return Err(Error::Validation { reason: LOCAL_REMOTE_WITHOUT_CREDENTIALS.to_string() });
    };
    attempts.record(identity.host(), username_from_url.map(str::to_string))?;
    let request = credential_request(identity, url, username_from_url, allowed_types, intent)?;
    let credential = source.credential(&request)?;
    into_cred(request.allowed(), credential)
}

pub fn list_remotes(repo_path: &str) -> Result<Vec<RemoteEntry>, Error> {
    list_remotes_viewed(repo_path, RemoteUrlView::Effective)
}

pub fn list_configured_remotes(repo_path: &str) -> Result<Vec<RemoteEntry>, Error> {
    list_remotes_viewed(repo_path, RemoteUrlView::Configured)
}

fn list_remotes_viewed(repo_path: &str, view: RemoteUrlView) -> Result<Vec<RemoteEntry>, Error> {
    let repo = open_repository(repo_path)?;
    let config = repo.config().map_err(|error| git_err(OP_REMOTES, error))?;
    remotes_in_config(&config, view)
}

pub fn list_remotes_pinned(directory: &std::fs::File) -> Result<Vec<RemoteEntry>, Error> {
    list_remotes_pinned_viewed(directory, RemoteUrlView::Effective)
}

pub fn list_configured_remotes_pinned(
    directory: &std::fs::File,
) -> Result<Vec<RemoteEntry>, Error> {
    list_remotes_pinned_viewed(directory, RemoteUrlView::Configured)
}

fn list_remotes_pinned_viewed(
    directory: &std::fs::File,
    view: RemoteUrlView,
) -> Result<Vec<RemoteEntry>, Error> {
    #[cfg(target_os = "macos")]
    return crate::repository::with_pinned_repository_config(directory, |config| {
        remotes_in_config(config, view)
    });
    #[cfg(not(target_os = "macos"))]
    {
        let repo = crate::repository::open_pinned_repository(directory)?;
        let config = repo.config().map_err(|error| git_err(OP_REMOTES, error))?;
        remotes_in_config(&config, view)
    }
}

#[derive(Clone, Copy)]
enum RemoteUrlView {
    Effective,
    Configured,
}

fn remotes_in_config(
    config: &git2::Config,
    view: RemoteUrlView,
) -> Result<Vec<RemoteEntry>, Error> {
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
    let mut remotes = Vec::with_capacity(names.len());
    for name in names {
        let key = format!("{REMOTE_CONFIG_PREFIX}{name}{REMOTE_CONFIG_URL_SUFFIX}");
        let url = match config.get_string(&key) {
            Ok(url) => url,
            Err(error) if error.code() == ErrorCode::NotFound => String::new(),
            Err(error) => return Err(git_err(OP_FIND_REMOTE, error)),
        };
        let url = match view {
            RemoteUrlView::Effective if !url.is_empty() => rewrite_remote_url(&rewrites, &url),
            _ => url,
        };
        remotes.push(RemoteEntry { name, sanitized_url: url_without_userinfo(&url) });
    }
    Ok(remotes)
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
        let session = RemoteSession::open(fetch_url(&remote)?, source)?;
        let callbacks = session.callbacks(RemoteIntent::Fetch);
        let mut options = FetchOptions::new();
        options.remote_callbacks(callbacks);
        options.follow_redirects(RemoteRedirect::None);
        options.prune(FetchPrune::Off);
        options.download_tags(AutotagOption::None);
        remote
            .download(&[source_ref.as_str()], Some(&mut options))
            .map_err(|err| session.error(OP_FETCH, err))?;
        source.authenticated();
        oids
    };
    absent_review_commits(&open_repository(repo_path)?, &oids)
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

pub fn fetch_remote(
    repo_path: &str,
    request: &FetchRequest,
    source: &dyn CredentialSource,
    environment: crate::GitEnvironmentPolicy,
) -> Result<FetchOutcome, Error> {
    fetch_remote_inner(repo_path, request, source, &|| false, None, environment)
        .map(|(outcome, _)| outcome)
}

pub fn fetch_remote_with_checkpoint(
    repo_path: &str,
    request: &FetchRequest,
    source: &dyn CredentialSource,
    checkpoint: &dyn Fn(TransportCheckpointPhase) -> Result<(), Error>,
    environment: crate::GitEnvironmentPolicy,
) -> Result<FetchOutcome, Error> {
    fetch_remote_inner(repo_path, request, source, &|| false, Some(checkpoint), environment)
        .map(|(outcome, _)| outcome)
}

pub(crate) fn fetch_remote_cancellable(
    repo_path: &str,
    request: &FetchRequest,
    source: &dyn CredentialSource,
    cancelled: &dyn Fn() -> bool,
    checkpoint: &dyn Fn(TransportCheckpointPhase) -> Result<(), Error>,
    environment: crate::GitEnvironmentPolicy,
) -> Result<bool, Error> {
    fetch_remote_inner(repo_path, request, source, cancelled, Some(checkpoint), environment)
        .map(|(_, completed)| completed)
}

fn fetch_remote_inner(
    repo_path: &str,
    request: &FetchRequest,
    source: &dyn CredentialSource,
    cancelled: &dyn Fn() -> bool,
    checkpoint: Option<&dyn Fn(TransportCheckpointPhase) -> Result<(), Error>>,
    environment: crate::GitEnvironmentPolicy,
) -> Result<(FetchOutcome, bool), Error> {
    let repo = open_repository(repo_path)?;
    let remote_name = validated_remote_name(&request.remote_name)?;
    let refspecs = validated_fetch_refspecs(&request.refspecs)?;
    refuse_checked_out_fetch_destination(&repo, &refspecs)?;
    if cancelled() {
        return Ok((FetchOutcome { remote_name, updates: Vec::new() }, false));
    }
    let configured_remote = match repo.find_remote(&remote_name) {
        Ok(remote) => Some(remote),
        Err(error)
            if error.code() == ErrorCode::NotFound
                && environment == crate::GitEnvironmentPolicy::HonourCaller =>
        {
            None
        }
        Err(error) => return Err(git_err(OP_FIND_REMOTE, error)),
    };
    let tag_policy = fetch_tag_policy(&repo, &remote_name, request.download_tags, environment)?;
    let prune = request.prune || configured_fetch_prune(&repo, &remote_name, environment)?;
    let effective_url =
        effective_remote_url(&repo, repo_path, &remote_name, environment, RemoteIntent::Fetch)?;
    if ssh_transport::is_ssh(&effective_url)? {
        let mut effective_request = request.clone();
        effective_request.prune = prune;
        return ssh_transport::fetch(
            &repo,
            ssh_transport::TransportTarget { repo_path, url: &effective_url, environment },
            &refspecs,
            &effective_request,
            ssh_transport::FetchControl { tag_policy, cancelled, checkpoint, source },
        );
    }
    let mut remote = if environment == crate::GitEnvironmentPolicy::HonourCaller {
        repo.remote_anonymous(&effective_url)
            .map_err(|_| Error::RemoteTransport { reason: INVALID_EFFECTIVE_REMOTE_URL })?
    } else {
        configured_remote
            .ok_or_else(|| Error::Validation { reason: INVALID_EFFECTIVE_REMOTE_URL.to_owned() })?
    };
    let session = RemoteSession::open(fetch_url(&remote)?, source)?;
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
        let mut callbacks = session.callbacks(RemoteIntent::Fetch);
        callbacks.transfer_progress(|_| continue_transfer());
        callbacks.sideband_progress(|_| continue_transfer());
        let mut options = FetchOptions::new();
        options.remote_callbacks(callbacks);
        options.follow_redirects(RemoteRedirect::None);
        options.prune(if prune { FetchPrune::On } else { FetchPrune::Off });
        options.download_tags(tag_policy);
        if let Err(err) = remote.download(&refspecs, Some(&mut options)) {
            if interrupted.get() {
                return Ok((FetchOutcome { remote_name, updates: updates.take() }, false));
            }
            return Err(session.error(OP_FETCH, err));
        }
        source.authenticated();
    }
    if cancelled() {
        return Ok((FetchOutcome { remote_name, updates: updates.take() }, false));
    }
    if let Some(checkpoint) = checkpoint {
        checkpoint(TransportCheckpointPhase::FetchBeforeTipUpdate)?;
        checkpoint(TransportCheckpointPhase::FetchBeforeTipUpdate)?;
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
    remote
        .update_tips(Some(&mut observer), RemoteUpdateFlags::UPDATE_FETCHHEAD, tip_tag_policy, None)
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
    Ok((FetchOutcome { remote_name, updates: recorded }, true))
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

fn excluded_by_refspecs(refspecs: &[String], name: &str) -> bool {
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

fn configured_fetch_prune(
    repo: &Repository,
    remote_name: &str,
    environment: crate::GitEnvironmentPolicy,
) -> Result<bool, Error> {
    let remote_key = format!("remote.{remote_name}{PRUNE_CONFIG_SUFFIX}");
    if environment == crate::GitEnvironmentPolicy::ScrubInherited {
        let config = repo.config().map_err(|error| git_err(OP_FETCH, error))?;
        return match config.get_bool(&remote_key) {
            Ok(prune) => Ok(prune),
            Err(error) if error.code() == ErrorCode::NotFound => {
                match config.get_bool(FETCH_PRUNE_CONFIG) {
                    Ok(prune) => Ok(prune),
                    Err(error) if error.code() == ErrorCode::NotFound => Ok(false),
                    Err(error) => Err(git_err(OP_FETCH, error)),
                }
            }
            Err(error) => Err(git_err(OP_FETCH, error)),
        };
    }
    let remote_values = caller_fetch_values(repo, &remote_key, environment)?;
    let values = if remote_values.is_empty() {
        caller_fetch_values(repo, FETCH_PRUNE_CONFIG, environment)?
    } else {
        remote_values
    };
    match values.last() {
        Some(value) => git2::Config::parse_bool(value)
            .map_err(|_| Error::Validation { reason: INVALID_FETCH_PRUNE.to_owned() }),
        None => Ok(false),
    }
}

fn fetch_tag_policy(
    repo: &Repository,
    remote_name: &str,
    follow_tags: bool,
    environment: crate::GitEnvironmentPolicy,
) -> Result<AutotagOption, Error> {
    if !follow_tags {
        return Ok(AutotagOption::None);
    }
    let key = format!("remote.{remote_name}{TAG_OPT_SUFFIX}");
    let value = if environment == crate::GitEnvironmentPolicy::HonourCaller {
        caller_fetch_values(repo, &key, environment)?.into_iter().last()
    } else {
        let config = repo.config().map_err(|error| git_err(OP_FETCH, error))?;
        match config.get_string(&key) {
            Ok(value) => Some(value),
            Err(error) if error.code() == ErrorCode::NotFound => None,
            Err(error) => return Err(git_err(OP_FETCH, error)),
        }
    };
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
    environment: crate::GitEnvironmentPolicy,
) -> Result<Vec<String>, Error> {
    let repo = open_repository(repo_path)?;
    let name = validated_remote_name(remote_name)?;
    if environment == crate::GitEnvironmentPolicy::ScrubInherited {
        let remote = repo.find_remote(&name).map_err(|error| git_err(OP_FIND_REMOTE, error))?;
        return remote
            .refspecs()
            .filter(|spec| spec.direction() == Direction::Fetch)
            .map(|spec| spec.str().map(str::to_owned).map_err(|error| git_err(OP_FETCH, error)))
            .collect();
    }
    ssh_transport::effective_fetch_url(repo_path, &name, environment)?;
    let key = format!("remote.{name}{FETCH_CONFIG_SUFFIX}");
    let refspecs = caller_fetch_values(&repo, &key, environment)?;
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
    environment: crate::GitEnvironmentPolicy,
) -> Result<PushOutcome, Error> {
    push_branch_with_checkpoint(repo_path, request, source, &|_| Ok(()), environment)
}

pub fn push_branch_with_checkpoint(
    repo_path: &str,
    request: &PushRequest,
    source: &dyn CredentialSource,
    checkpoint: &dyn Fn(TransportCheckpointPhase) -> Result<(), Error>,
    environment: crate::GitEnvironmentPolicy,
) -> Result<PushOutcome, Error> {
    push_named_branch_with_checkpoint(
        repo_path,
        PushTarget {
            remote_name: &request.remote_name,
            source_branch: &request.branch_name,
            destination_branch: &request.branch_name,
            force: request.force,
            expected_oid: None,
            allow_non_branch_source: false,
            no_verify: false,
        },
        source,
        checkpoint,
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
    environment: crate::GitEnvironmentPolicy,
) -> Result<PushOutcome, Error> {
    let expected = expected_remote_oid(request.expected_remote_oid.as_deref())?;
    push_named_branch_with_checkpoint(
        repo_path,
        PushTarget {
            remote_name: &request.remote_name,
            source_branch: &request.source_branch,
            destination_branch: &request.destination_branch,
            force: false,
            expected_oid: expected,
            allow_non_branch_source: true,
            no_verify: request.no_verify,
        },
        source,
        checkpoint,
        environment,
    )
}

fn push_named_branch_with_checkpoint(
    repo_path: &str,
    target: PushTarget<'_>,
    source: &dyn CredentialSource,
    checkpoint: &dyn Fn(TransportCheckpointPhase) -> Result<(), Error>,
    environment: crate::GitEnvironmentPolicy,
) -> Result<PushOutcome, Error> {
    let repo = open_repository(repo_path)?;
    let remote_name = validated_remote_name(target.remote_name)?;
    let source_branch = target.source_branch;
    let destination_branch = target.destination_branch;
    let destination_branch =
        if let Some(branch) = destination_branch.strip_prefix(LOCAL_BRANCH_REF_PREFIX) {
            branch
        } else if destination_branch.starts_with(FULL_REF_PREFIX) {
            return Err(Error::Validation { reason: INVALID_BRANCH_NAME.to_owned() });
        } else {
            destination_branch
        };
    let branch_name = validated_branch_name(destination_branch)?;
    let target = PushTarget { destination_branch: &branch_name, ..target };
    let branch_ref = format!("{LOCAL_BRANCH_REF_PREFIX}{branch_name}");
    let (source_ref, local_oid, is_tag) =
        resolve_push_source(&repo, source_branch, target.allow_non_branch_source)?;
    let local_oid_text = local_oid.to_string();
    let refspec_prefix = if target.force || target.expected_oid.is_some() {
        FORCE_REFSPEC_PREFIX
    } else {
        PLAIN_REFSPEC_PREFIX
    };
    let destination_ref =
        if is_tag { format!("{LOCAL_TAG_REF_PREFIX}{branch_name}") } else { branch_ref };
    let refspec =
        validated_push_refspec(&format!("{refspec_prefix}{source_ref}:{destination_ref}"))?;
    let effective_url =
        effective_remote_url(&repo, repo_path, &remote_name, environment, RemoteIntent::Push)?;
    if ssh_transport::is_ssh(&effective_url)? {
        let mut outcome = ssh_transport::push(
            &repo,
            ssh_transport::TransportTarget { repo_path, url: &effective_url, environment },
            &remote_name,
            target,
            ssh_transport::PushRefs {
                local_oid,
                source_ref: &source_ref,
                destination_ref: &destination_ref,
                is_tag,
            },
            checkpoint,
            source,
        )?;
        if !is_tag
            && !matches!(
                tracking_refs_match(
                    &repo,
                    &remote_name,
                    &destination_ref,
                    Some(local_oid),
                    environment,
                ),
                Ok(true)
            )
        {
            outcome.warnings.push(shared_types::PushWarning::TrackingRefStale);
        }
        return Ok(outcome);
    }
    let (mut remote, session, advertised_oid) =
        advertise(&repo, &effective_url, &destination_ref, RemoteIntent::Push, source)?;
    let expected_mismatch = || Error::PushRejected {
        remote_name: remote_name.clone(),
        rejections: vec![PushRejection {
            ref_name: destination_ref.clone(),
            reason: PUSH_EXPECTED_OID_MISMATCH.to_owned(),
        }],
    };
    if target.expected_oid.is_some() && advertised_oid != target.expected_oid {
        return Err(expected_mismatch());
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
            if !target.force {
                return Err(Error::PushRejected {
                    remote_name,
                    rejections: vec![PushRejection {
                        ref_name: destination_ref.clone(),
                        reason: PUSH_TAG_ALREADY_EXISTS.to_owned(),
                    }],
                });
            }
        }
    } else if let Some(remote_oid) = advertised_oid
        && !target.force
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
    checkpoint(TransportCheckpointPhase::PushBeforeUpload)?;
    let warning = if target.no_verify {
        None
    } else {
        pre_push_hook::run(
            &repo,
            environment,
            &remote_name,
            &session.url,
            pre_push_hook::PushRefs {
                local_ref: Some(&source_ref),
                local_oid: Some(local_oid),
                remote_ref: &destination_ref,
                remote_oid: advertised_oid,
            },
        )?
    };
    let rejections: Cell<Vec<PushRejection>> = Cell::new(Vec::new());
    let non_fast_forward = Cell::new(false);
    let checkpoint_failure: RefCell<Option<Error>> = RefCell::new(None);
    let push_result = {
        let mut callbacks = session.callbacks(RemoteIntent::Push);
        callbacks.push_negotiation(|updates| {
            let observed = updates
                .iter()
                .find(|update| update.dst_refname_bytes() == destination_ref.as_bytes())
                .map(|update| update.src())
                .filter(|oid| !oid.is_zero());
            let result = if target.expected_oid.is_some() && observed != target.expected_oid {
                Err(expected_mismatch())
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
        options.remote_callbacks(callbacks);
        options.follow_redirects(RemoteRedirect::None);
        remote.push(&[refspec], Some(&mut options))
    };
    let checkpoint_failure = checkpoint_failure.into_inner();
    if let Some(error) = checkpoint_failure {
        return Err(error);
    }
    if let Err(err) = push_result {
        if !target.force && err.code() == ErrorCode::NotFastForward {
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
    source.authenticated();
    if non_fast_forward.get() {
        return Err(Error::PushNonFastForward {
            remote_name,
            branch_name,
            remote_oid: advertised_oid.map(|oid| oid.to_string()),
            local_oid: local_oid.to_string(),
        });
    }
    let rejected = bounded_push_rejections(rejections.take());
    if !rejected.is_empty() {
        return Err(Error::PushRejected { remote_name, rejections: rejected });
    }
    let mut warnings: Vec<_> = warning.into_iter().collect();
    if !is_tag
        && update_pushed_tracking_refs(
            &repo,
            &remote_name,
            &destination_ref,
            local_oid,
            environment,
        )
        .is_err()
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

pub(crate) struct DetachedPush<'a> {
    pub(crate) repo_path: &'a str,
    pub(crate) url: &'a str,
    pub(crate) oid: Oid,
    pub(crate) destination_ref: &'a str,
    pub(crate) environment: crate::GitEnvironmentPolicy,
}

pub(crate) fn push_commit_to_url(
    repo: &Repository,
    push: DetachedPush<'_>,
    source: &dyn CredentialSource,
    checkpoint: &dyn Fn(TransportCheckpointPhase) -> Result<(), Error>,
) -> Result<(), Error> {
    let DetachedPush { repo_path, url, oid, destination_ref, environment } = push;
    let branch_name = destination_ref
        .strip_prefix(LOCAL_BRANCH_REF_PREFIX)
        .or_else(|| destination_ref.strip_prefix(crate::team_document_refs::LOCAL_REF_PREFIX))
        .ok_or_else(|| Error::Validation { reason: INVALID_BRANCH_NAME.to_owned() })?;
    let oid_text = oid.to_string();
    if ssh_transport::is_ssh(url)? {
        ssh_transport::push(
            repo,
            ssh_transport::TransportTarget { repo_path, url, environment },
            url,
            PushTarget {
                remote_name: url,
                source_branch: &oid_text,
                destination_branch: branch_name,
                force: false,
                expected_oid: None,
                allow_non_branch_source: true,
                no_verify: true,
            },
            ssh_transport::PushRefs {
                local_oid: oid,
                source_ref: &oid_text,
                destination_ref,
                is_tag: false,
            },
            checkpoint,
            source,
        )?;
        return Ok(());
    }
    let (mut remote, session, advertised_oid) =
        advertise(repo, url, destination_ref, RemoteIntent::Push, source)?;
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
    checkpoint(TransportCheckpointPhase::PushBeforeUpload)?;
    let rejections: Cell<Vec<PushRejection>> = Cell::new(Vec::new());
    let push_result = {
        let mut callbacks = session.callbacks(RemoteIntent::Push);
        callbacks.push_update_reference(|ref_name, status| {
            if let Some(status) = status {
                record_push_status(&rejections, &session.url, ref_name, status);
            }
            Ok(())
        });
        let mut options = PushOptions::new();
        options.remote_callbacks(callbacks);
        options.follow_redirects(RemoteRedirect::None);
        remote.push(&[format!("{oid_text}:{destination_ref}")], Some(&mut options))
    };
    push_result.map_err(|err| session.error(OP_PUSH, err))?;
    source.authenticated();
    let rejected = bounded_push_rejections(rejections.take());
    if rejected.is_empty() {
        Ok(())
    } else {
        Err(Error::PushRejected { remote_name: url.to_owned(), rejections: rejected })
    }
}

pub fn fetch_preserves_local_branches(
    repo_path: &str,
    request: Option<&FetchRequest>,
    environment: crate::GitEnvironmentPolicy,
) -> Result<bool, Error> {
    let repo = open_repository(repo_path)?;
    let (remote_name, requested) = match request {
        Some(request) => (
            validated_remote_name(&request.remote_name)?,
            validated_fetch_refspecs(&request.refspecs)?,
        ),
        None => {
            let head = repo.head().map_err(|error| git_err(OP_FETCH, error))?;
            let branch_ref = head.name().map_err(|error| git_err(OP_FETCH, error))?;
            let Some(branch) = branch_ref.strip_prefix(LOCAL_BRANCH_REF_PREFIX) else {
                return Ok(false);
            };
            let Some((remote, _)) = crate::pull::branch_upstream_config(
                &repo,
                branch_ref,
                branch,
                OP_FETCH,
                environment,
            )?
            else {
                return Ok(false);
            };
            let requested = configured_fetch_refspecs(repo_path, &remote, environment)?;
            (remote, requested)
        }
    };
    let configured = fetch_refspecs(&repo, &remote_name, environment)?;
    if requested.is_empty() || configured.is_empty() {
        return Ok(false);
    }
    for spec in requested.iter().chain(&configured) {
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

fn fetch_refspecs(
    repo: &Repository,
    remote_name: &str,
    environment: crate::GitEnvironmentPolicy,
) -> Result<Vec<String>, Error> {
    if environment == crate::GitEnvironmentPolicy::HonourCaller {
        return caller_fetch_values(
            repo,
            &format!("remote.{remote_name}{FETCH_CONFIG_SUFFIX}"),
            environment,
        );
    }
    let remote = find_remote(repo, remote_name)?;
    remote
        .refspecs()
        .filter(|spec| spec.direction() == Direction::Fetch)
        .map(|spec| spec.str().map(str::to_owned).map_err(|error| git_err(OP_PUSH, error)))
        .collect()
}

fn update_pushed_tracking_refs(
    repo: &Repository,
    remote_name: &str,
    destination_ref: &str,
    oid: Oid,
    environment: crate::GitEnvironmentPolicy,
) -> Result<(), Error> {
    let refspecs = fetch_refspecs(repo, remote_name, environment)?;
    if excluded_by_refspecs(&refspecs, destination_ref) {
        return Ok(());
    }
    for refspec in refspecs {
        let Some(tracking_ref) = pushed_tracking_ref(&refspec, destination_ref) else {
            continue;
        };
        repo.reference(&tracking_ref, oid, true, OP_PUSH)
            .map_err(|error| git_err(OP_PUSH, error))?;
    }
    Ok(())
}

fn tracking_refs_match(
    repo: &Repository,
    remote_name: &str,
    destination_ref: &str,
    expected: Option<Oid>,
    environment: crate::GitEnvironmentPolicy,
) -> Result<bool, Error> {
    let refspecs = fetch_refspecs(repo, remote_name, environment)?;
    if excluded_by_refspecs(&refspecs, destination_ref) {
        return Ok(true);
    }
    for refspec in refspecs {
        let Some(tracking_ref) = pushed_tracking_ref(&refspec, destination_ref) else {
            continue;
        };
        match repo.find_reference(&tracking_ref) {
            Ok(_) if expected.is_none() => return Ok(false),
            Ok(reference) if reference.target() == expected => {}
            Err(error) if error.code() == ErrorCode::NotFound && expected.is_none() => {}
            Ok(_) | Err(_) => return Ok(false),
        }
    }
    Ok(true)
}

fn remove_deleted_tracking_refs(
    repo: &Repository,
    remote_name: &str,
    destination_ref: &str,
    environment: crate::GitEnvironmentPolicy,
) -> Result<(), Error> {
    let refspecs = fetch_refspecs(repo, remote_name, environment)?;
    if excluded_by_refspecs(&refspecs, destination_ref) {
        return Ok(());
    }
    for refspec in refspecs {
        let Some(tracking_ref) = pushed_tracking_ref(&refspec, destination_ref) else {
            continue;
        };
        match repo.find_reference(&tracking_ref) {
            Ok(mut reference) => reference.delete().map_err(|error| git_err(OP_PUSH, error))?,
            Err(error) if error.code() == ErrorCode::NotFound => {}
            Err(error) => return Err(git_err(OP_PUSH, error)),
        }
    }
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
    if allow_non_branch_source && source.starts_with(LOCAL_BRANCH_REF_PREFIX) {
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
        let commit = repo
            .find_object(oid, None)
            .and_then(|object| object.peel_to_commit())
            .map_err(|_| Error::Validation { reason: INVALID_PUSH_SOURCE.to_owned() })?;
        return Ok((commit.id().to_string(), commit.id(), false));
    }
    let is_branch_name =
        Branch::name_is_valid(source).map_err(|error| git_err(OP_BRANCH_NAME_IS_VALID, error))?;
    let branch_ref = format!("{LOCAL_BRANCH_REF_PREFIX}{source}");
    if is_branch_name {
        match repo.find_reference(&branch_ref) {
            Ok(reference) => {
                if allow_non_branch_source && git2::Tag::is_valid_name(source) {
                    let tag_ref = format!("{LOCAL_TAG_REF_PREFIX}{source}");
                    match repo.find_reference(&tag_ref) {
                        Ok(_) => {
                            return Err(Error::Validation {
                                reason: AMBIGUOUS_PUSH_SOURCE.to_owned(),
                            });
                        }
                        Err(error) if error.code() == ErrorCode::NotFound => {}
                        Err(error) => return Err(git_err(OP_FIND_LOCAL_TAG, error)),
                    }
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
    if allow_non_branch_source && git2::Tag::is_valid_name(source) {
        match repo.find_reference(&format!("{LOCAL_TAG_REF_PREFIX}{source}")) {
            Ok(_) => return local_tag_target(repo, source),
            Err(error) if error.code() == ErrorCode::NotFound => {}
            Err(error) => return Err(git_err(OP_FIND_LOCAL_TAG, error)),
        }
    }
    let object =
        repo.revparse_single(source).map_err(|error| git_err(OP_FIND_LOCAL_BRANCH, error))?;
    let commit = object
        .peel_to_commit()
        .map_err(|_| Error::Validation { reason: INVALID_PUSH_SOURCE.to_owned() })?;
    Ok((commit.id().to_string(), commit.id(), false))
}

fn local_tag_target(repo: &Repository, tag_name: &str) -> Result<(String, Oid, bool), Error> {
    let tag_ref = format!("{LOCAL_TAG_REF_PREFIX}{tag_name}");
    let reference = repo.find_reference(&tag_ref).map_err(|err| git_err(OP_FIND_LOCAL_TAG, err))?;
    let oid = reference
        .target()
        .ok_or_else(|| Error::Validation { reason: PUSH_REF_WITHOUT_TARGET.to_owned() })?;
    Ok((tag_ref, oid, true))
}

pub(crate) fn effective_remote_url(
    repo: &Repository,
    repo_path: &str,
    remote_name: &str,
    environment: crate::GitEnvironmentPolicy,
    url_intent: RemoteIntent,
) -> Result<String, Error> {
    let ssh_url = || match url_intent {
        RemoteIntent::Fetch => {
            ssh_transport::effective_fetch_url(repo_path, remote_name, environment)
        }
        RemoteIntent::Push => {
            ssh_transport::effective_push_url(repo_path, remote_name, environment)
        }
    };
    if environment == crate::GitEnvironmentPolicy::HonourCaller {
        return ssh_url();
    }
    let remote = find_remote(repo, remote_name)?;
    let configured_url = match url_intent {
        RemoteIntent::Fetch => fetch_url(&remote)?,
        RemoteIntent::Push => push_url(&remote)?,
    };
    if ssh_transport::is_ssh(configured_url)? { ssh_url() } else { Ok(configured_url.to_owned()) }
}

pub fn remote_tip(
    repo_path: &str,
    remote_name: &str,
    branch_name: &str,
    source: &dyn CredentialSource,
    environment: crate::GitEnvironmentPolicy,
) -> Result<String, Error> {
    let repo = open_repository(repo_path)?;
    let remote_name = validated_remote_name(remote_name)?;
    let branch_name = validated_branch_name(branch_name)?;
    let branch_ref = format!("{LOCAL_BRANCH_REF_PREFIX}{branch_name}");
    let effective_url =
        effective_remote_url(&repo, repo_path, &remote_name, environment, RemoteIntent::Push)?;
    let advertised_oid = if ssh_transport::is_ssh(&effective_url)? {
        ssh_transport::tip(
            &repo,
            ssh_transport::TransportTarget { repo_path, url: &effective_url, environment },
            &remote_name,
            &branch_ref,
            source,
        )?
    } else {
        advertise(&repo, &effective_url, &branch_ref, RemoteIntent::Push, source)?.2
    };
    advertised_oid
        .map(|oid| oid.to_string())
        .ok_or(Error::GitRefNotFound { operation: OP_LIST_REMOTE_HEADS, git_ref: branch_ref })
}

pub fn delete_remote_branch(
    repo_path: &str,
    request: &DeleteRemoteBranchRequest,
    source: &dyn CredentialSource,
    environment: crate::GitEnvironmentPolicy,
) -> Result<DeleteRemoteBranchOutcome, Error> {
    delete_remote_branch_with_checkpoint(repo_path, request, source, &|_| Ok(()), environment)
}

pub fn delete_remote_branch_with_checkpoint(
    repo_path: &str,
    request: &DeleteRemoteBranchRequest,
    source: &dyn CredentialSource,
    checkpoint: &dyn Fn(TransportCheckpointPhase) -> Result<(), Error>,
    environment: crate::GitEnvironmentPolicy,
) -> Result<DeleteRemoteBranchOutcome, Error> {
    let repo = open_repository(repo_path)?;
    let remote_name = validated_remote_name(&request.remote_name)?;
    let branch_name = validated_branch_name(&request.branch_name)?;
    let expected_oid = expected_remote_oid(request.expected_remote_oid.as_deref())?;
    let branch_ref = format!("{LOCAL_BRANCH_REF_PREFIX}{branch_name}");
    let refspec = validated_push_refspec(&format!(":{branch_ref}"))?;
    let effective_url =
        effective_remote_url(&repo, repo_path, &remote_name, environment, RemoteIntent::Push)?;
    if ssh_transport::is_ssh(&effective_url)? {
        return ssh_transport::delete(
            &repo,
            ssh_transport::TransportTarget { repo_path, url: &effective_url, environment },
            &remote_name,
            &branch_ref,
            expected_oid,
            checkpoint,
            source,
        );
    }
    let (mut remote, session, advertised_oid) =
        advertise(&repo, &effective_url, &branch_ref, RemoteIntent::Push, source)?;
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
        let mut callbacks = session.callbacks(RemoteIntent::Push);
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
        options.remote_callbacks(callbacks);
        options.follow_redirects(RemoteRedirect::None);
        remote.push(&[refspec], Some(&mut options))
    };
    if let Some(error) = negotiation_failure.into_inner() {
        return Err(error);
    }
    push_result.map_err(|err| session.error(OP_PUSH, err))?;
    source.authenticated();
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

fn advertise<'repo, 'source>(
    repo: &'repo Repository,
    effective_url: &str,
    ref_name: &str,
    intent: RemoteIntent,
    source: &'source dyn CredentialSource,
) -> Result<(Remote<'repo>, RemoteSession<'source>, Option<Oid>), Error> {
    let mut remote = repo
        .remote_anonymous(effective_url)
        .map_err(|_| Error::RemoteTransport { reason: INVALID_EFFECTIVE_REMOTE_URL })?;
    let session = RemoteSession::open(push_url(&remote)?, source)?;
    let advertised_oid = advertised_branch_oid(&mut remote, ref_name, &session, intent)?;
    source.authenticated();
    Ok((remote, session, advertised_oid))
}

fn advertised_branch_oid(
    remote: &mut Remote<'_>,
    branch_ref: &str,
    session: &RemoteSession<'_>,
    intent: RemoteIntent,
) -> Result<Option<Oid>, Error> {
    let direction = match intent {
        RemoteIntent::Push => Direction::Push,
        RemoteIntent::Fetch => Direction::Fetch,
    };
    let callbacks = session.callbacks(intent);
    let connection = remote
        .connect_auth_with_redirects(direction, callbacks, RemoteRedirect::None)
        .map_err(|err| session.error(OP_CONNECT_REMOTE, err))?;
    let heads = connection.list().map_err(|err| session.error(OP_LIST_REMOTE_HEADS, err))?;
    advertised_ref_oid(heads, branch_ref)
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

pub(crate) fn force_push_ref_under_lease(
    remote: &mut Remote<'_>,
    source: &dyn CredentialSource,
    branch_ref: &str,
    source_oid: Oid,
    decide: impl FnOnce(Option<Oid>) -> Result<PushDecision, Error>,
) -> Result<AdvertisedPush, Error> {
    validated_push_refspec(&format!("{FORCE_REFSPEC_PREFIX}{branch_ref}:{branch_ref}"))
        .map_err(|error| error.with_dispatch_phase(DispatchPhase::PreSend))?;
    let refspec = format!("{FORCE_REFSPEC_PREFIX}{source_oid}:{branch_ref}");
    let url = push_url(remote)
        .map_err(|error| error.with_dispatch_phase(DispatchPhase::PreSend))?
        .to_string();
    let session = RemoteSession::open(&url, source)
        .map_err(|error| error.with_dispatch_phase(DispatchPhase::PreSend))?;
    let rejections: Cell<Vec<PushRejection>> = Cell::new(Vec::new());
    {
        let mut callbacks = session.callbacks(RemoteIntent::Push);
        callbacks.push_update_reference(|ref_name, status| {
            if let Some(status) = status {
                record_push_status(&rejections, &session.url, ref_name, status);
            }
            Ok(())
        });
        let mut options = PushOptions::new();
        options.remote_callbacks(callbacks);
        options.follow_redirects(RemoteRedirect::None);
        let mut connection = remote
            .connect_auth_with_redirects(
                Direction::Push,
                session.callbacks(RemoteIntent::Push),
                RemoteRedirect::None,
            )
            .map_err(|err| {
                session.error(OP_CONNECT_REMOTE, err).with_dispatch_phase(DispatchPhase::PreSend)
            })?;
        let heads = connection.list().map_err(|err| {
            session.error(OP_LIST_REMOTE_HEADS, err).with_dispatch_phase(DispatchPhase::PreSend)
        })?;
        let observed_oid = advertised_ref_oid(heads, branch_ref)?;
        match decide(observed_oid)
            .map_err(|error| error.with_dispatch_phase(DispatchPhase::PreSend))?
        {
            PushDecision::AlreadyApplied => return Ok(AdvertisedPush::AlreadyApplied),
            PushDecision::LeaseMismatch => {
                return Ok(AdvertisedPush::LeaseMismatch { observed_oid });
            }
            PushDecision::Push => {}
        }
        connection.remote().push(&[refspec], Some(&mut options)).map_err(|err| {
            session.error(OP_PUSH, err).with_dispatch_phase(DispatchPhase::PostSend)
        })?;
    }
    let rejected = bounded_push_rejections(rejections.take());
    if rejected.is_empty() {
        return Ok(AdvertisedPush::Applied);
    }
    let observed_oid = advertised_branch_oid(remote, branch_ref, &session, RemoteIntent::Push)
        .map_err(|error| error.with_dispatch_phase(DispatchPhase::PostSend))?;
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

pub(crate) fn filesystem_push_path(remote: &Remote<'_>) -> Result<Option<PathBuf>, Error> {
    filesystem_remote_path(push_url(remote)?)
}

fn is_fast_forward(repo: &Repository, local_oid: Oid, remote_oid: Oid) -> Result<bool, Error> {
    if local_oid == remote_oid {
        return Ok(true);
    }
    match repo.find_commit(remote_oid) {
        Ok(_) => repo
            .graph_descendant_of(local_oid, remote_oid)
            .map_err(|err| git_err(OP_GRAPH_DESCENDANT, err)),
        Err(err) if err.code() == ErrorCode::NotFound => Ok(false),
        Err(err) => Err(git_err(OP_FIND_REMOTE_COMMIT, err)),
    }
}

pub(crate) fn classify_remote_url(url: &str) -> Result<RemoteEndpoint, Error> {
    match filesystem_remote_path(url)? {
        Some(_) => Ok(RemoteEndpoint::Local),
        None => Ok(RemoteEndpoint::Network(RemoteIdentity::parse(url)?)),
    }
}

pub fn remote_credential_identity(url: &str) -> Result<Option<RemoteIdentity>, Error> {
    match classify_remote_url(url)? {
        RemoteEndpoint::Network(identity) => Ok(Some(identity)),
        RemoteEndpoint::Local => Ok(None),
    }
}

pub fn configured_remote_credential_identity(
    repo_path: &str,
    remote_name: &str,
    intent: RemoteIntent,
    environment: crate::GitEnvironmentPolicy,
) -> Result<Option<RemoteIdentity>, Error> {
    let name = validated_remote_name(remote_name)?;
    let url = if environment == crate::GitEnvironmentPolicy::HonourCaller {
        match intent {
            RemoteIntent::Fetch => {
                ssh_transport::effective_fetch_url(repo_path, &name, environment)?
            }
            RemoteIntent::Push => ssh_transport::effective_push_url(repo_path, &name, environment)?,
        }
    } else {
        let repo = open_repository(repo_path)?;
        let remote = find_remote(&repo, &name)?;
        match intent {
            RemoteIntent::Fetch => fetch_url(&remote)?.to_owned(),
            RemoteIntent::Push => push_url(&remote)?.to_owned(),
        }
    };
    remote_credential_identity(&url)
}

pub(crate) fn filesystem_remote_path(url: &str) -> Result<Option<PathBuf>, Error> {
    if let Some(path) = url.strip_prefix(FILE_SCHEME_PREFIX) {
        return local_path(path, url).map(Some);
    }
    if url.contains(SCHEME_SEPARATOR) || is_scp_like_remote_url(url) {
        return Ok(None);
    }
    local_path(url, url).map(Some)
}

fn local_path(path: &str, url: &str) -> Result<PathBuf, Error> {
    canonical_input_path(path).map_err(|_| Error::Validation {
        reason: format!("{LOCAL_REMOTE_UNRESOLVABLE}: '{}'", url_without_userinfo(url)),
    })
}

fn fetch_url<'a>(remote: &'a Remote<'_>) -> Result<&'a str, Error> {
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
