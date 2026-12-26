use std::ffi::{OsStr, OsString};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use git2::{Config, ErrorCode, Repository};
use shared_errors::{Error, ProgramRole};
use shared_types::SigningFormat;

use crate::GitEnvironmentPolicy;
use crate::programs::{Invocation, Program, ProgramLimits, run};
use crate::repository::git_err;
use crate::signing::{
    COMMIT_KEY, FORCE_TAG_KEY, FORMAT_KEY, KEY_KEY, OPENPGP, OPENPGP_PROGRAM_KEY, PROGRAM_KEY, SSH,
    SSH_DEFAULT_KEY_COMMAND, SSH_PROGRAM_KEY, TAG_KEY, X509, X509_PROGRAM_KEY,
};

const OPERATION: &str = "sign_payload";
const CONFIG_OPERATION: &str = "read_signing_configuration";
const DEFAULT_OPENPGP_PROGRAM: &str = "gpg";
const DEFAULT_X509_PROGRAM: &str = "gpgsm";
const DEFAULT_SSH_PROGRAM: &str = "ssh-keygen";
const SIGNATURE_CREATED_MARKER: &str = "[GNUPG:] SIG_CREATED ";
const OUTPUT_LIMIT_BYTES: usize = 64 * 1024;
const NO_SSH_SIGNING_KEY: &str = "no ssh signing key is configured";
const EMPTY_DEFAULT_KEY_COMMAND_OUTPUT: &str = "gpg.ssh.defaultKeyCommand produced no key";
const SSH_KEY_INLINE_PREFIX: &str = "key::";
const SSH_KEY_TYPE_PREFIX: &str = "ssh-";
const HOME_PREFIX: &str = "~/";
const SSH_SIGN_NAMESPACE: &str = "git";
const PRIVATE_DIRECTORY_PREFIX: &str = ".gitvane-signing-";
const PRIVATE_DIRECTORY_MODE: u32 = 0o700;
const PAYLOAD_FILE: &str = "payload";
const SIGNATURE_FILE: &str = "payload.sig";
const KEY_FILE: &str = "key";
const PROGRAM_NOT_UTF8: &str = "is not valid UTF-8";
const HOME_NOT_SET: &str = "HOME is not set";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SignedObject {
    Commit,
    Tag,
    AnnotatedTag,
}

enum SigningKey {
    Configured(String),
    DefaultCommand(String),
    Committer(String),
}

pub(crate) struct Signer {
    format: SigningFormat,
    program: String,
    key: SigningKey,
}

fn optional(config: &Config, key: &str) -> Result<Option<String>, Error> {
    match config.get_string(key) {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
        Err(error) => Err(git_err(CONFIG_OPERATION, error)),
    }
}

fn program(config: &Config, key: &str) -> Result<Option<String>, Error> {
    match config.get_path(key) {
        Ok(path) => path
            .into_os_string()
            .into_string()
            .map(Some)
            .map_err(|_| Error::Signing { detail: format!("{key} {PROGRAM_NOT_UTF8}") }),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
        Err(error) => Err(git_err(CONFIG_OPERATION, error)),
    }
}

fn enabled(config: &Config, key: &str) -> Result<bool, Error> {
    match config.get_bool(key) {
        Ok(value) => Ok(value),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(false),
        Err(error) => Err(git_err(CONFIG_OPERATION, error)),
    }
}

fn format(config: &Config) -> Result<SigningFormat, Error> {
    match optional(config, FORMAT_KEY)? {
        None => Ok(SigningFormat::Openpgp),
        Some(value) if value == OPENPGP => Ok(SigningFormat::Openpgp),
        Some(value) if value == SSH => Ok(SigningFormat::Ssh),
        Some(value) if value == X509 => Ok(SigningFormat::X509),
        Some(_) => Err(Error::Signing { detail: "unsupported Git signing format".to_owned() }),
    }
}

pub(crate) fn signing_wanted(config: &Config, object: SignedObject) -> Result<bool, Error> {
    match object {
        SignedObject::Commit => enabled(config, COMMIT_KEY),
        SignedObject::Tag => enabled(config, TAG_KEY),
        SignedObject::AnnotatedTag => {
            Ok(enabled(config, TAG_KEY)? || enabled(config, FORCE_TAG_KEY)?)
        }
    }
}

impl Signer {
    pub(crate) fn configured(config: &Config, committer: &str) -> Result<Self, Error> {
        let format = format(config)?;
        let program = match format {
            SigningFormat::Openpgp => match program(config, OPENPGP_PROGRAM_KEY)? {
                Some(value) => value,
                None => match program(config, PROGRAM_KEY)? {
                    Some(value) => value,
                    None => DEFAULT_OPENPGP_PROGRAM.to_owned(),
                },
            },
            SigningFormat::X509 => match program(config, X509_PROGRAM_KEY)? {
                Some(value) => value,
                None => DEFAULT_X509_PROGRAM.to_owned(),
            },
            SigningFormat::Ssh => match program(config, SSH_PROGRAM_KEY)? {
                Some(value) => value,
                None => DEFAULT_SSH_PROGRAM.to_owned(),
            },
        };
        let configured_key = match optional(config, KEY_KEY)? {
            Some(value) if !value.is_empty() => Some(value),
            _ => None,
        };
        let key = match (configured_key, format) {
            (Some(key), _) => SigningKey::Configured(key),
            (None, SigningFormat::Ssh) => match optional(config, SSH_DEFAULT_KEY_COMMAND)? {
                Some(command) if !command.is_empty() => SigningKey::DefaultCommand(command),
                _ => return Err(Error::Signing { detail: NO_SSH_SIGNING_KEY.to_owned() }),
            },
            (None, _) => SigningKey::Committer(committer.to_owned()),
        };
        Ok(Self { format, program, key })
    }

    pub(crate) fn sign(
        &self,
        repo: &Repository,
        policy: GitEnvironmentPolicy,
        payload: &[u8],
        checkpoint: Option<&dyn Fn() -> Result<(), Error>>,
    ) -> Result<Vec<u8>, Error> {
        let directory = match repo.workdir() {
            Some(directory) => directory,
            None => repo.path(),
        };
        match self.format {
            SigningFormat::Openpgp | SigningFormat::X509 => {
                self.sign_with_status_fd(repo, policy, directory, payload, checkpoint)
            }
            SigningFormat::Ssh => {
                self.sign_with_ssh_keygen(repo, policy, directory, payload, checkpoint)
            }
        }
    }

    fn resolve_key(
        &self,
        repo: &Repository,
        policy: GitEnvironmentPolicy,
        directory: &Path,
        checkpoint: Option<&dyn Fn() -> Result<(), Error>>,
    ) -> Result<String, Error> {
        match &self.key {
            SigningKey::Configured(key) | SigningKey::Committer(key) => Ok(key.clone()),
            SigningKey::DefaultCommand(command) => {
                let output = run(
                    repo,
                    policy,
                    Program {
                        role: ProgramRole::Signer,
                        configured_by: SSH_DEFAULT_KEY_COMMAND.to_owned(),
                        invocation: Invocation::Shell { script: command, arguments: Vec::new() },
                        directory,
                        environment: Vec::new(),
                        input: None,
                        limits: ProgramLimits {
                            stdout: OUTPUT_LIMIT_BYTES,
                            stderr: OUTPUT_LIMIT_BYTES,
                            time: None,
                        },
                        force_index_file: false,
                        merge_stdout_into_stderr: false,
                    },
                    checkpoint,
                )?;
                if !output.status.success() {
                    return Err(Error::SigningFailed {
                        program: SSH_DEFAULT_KEY_COMMAND.to_owned(),
                        detail: String::from_utf8_lossy(&output.stderr).into_owned(),
                    });
                }
                let text = String::from_utf8_lossy(&output.stdout);
                match text.lines().next() {
                    Some(line) => Ok(line.to_owned()),
                    None => {
                        Err(Error::Signing { detail: EMPTY_DEFAULT_KEY_COMMAND_OUTPUT.to_owned() })
                    }
                }
            }
        }
    }

    fn sign_with_status_fd(
        &self,
        repo: &Repository,
        policy: GitEnvironmentPolicy,
        directory: &Path,
        payload: &[u8],
        checkpoint: Option<&dyn Fn() -> Result<(), Error>>,
    ) -> Result<Vec<u8>, Error> {
        let key = self.resolve_key(repo, policy, directory, checkpoint)?;
        let output = run(
            repo,
            policy,
            Program {
                role: ProgramRole::Signer,
                configured_by: self.program.clone(),
                invocation: Invocation::Direct {
                    program: OsStr::new(&self.program),
                    arguments: ["--status-fd=2", "-bsau", &key]
                        .into_iter()
                        .map(OsString::from)
                        .collect(),
                },
                directory,
                environment: Vec::new(),
                input: Some(payload),
                limits: ProgramLimits {
                    stdout: OUTPUT_LIMIT_BYTES,
                    stderr: OUTPUT_LIMIT_BYTES,
                    time: None,
                },
                force_index_file: false,
                merge_stdout_into_stderr: false,
            },
            checkpoint,
        )?;
        let stderr = String::from_utf8_lossy(&output.stderr);
        let signed = stderr.lines().any(|line| line.starts_with(SIGNATURE_CREATED_MARKER));
        if !output.status.success() || !signed {
            return Err(Error::SigningFailed {
                program: self.program.clone(),
                detail: stderr.into_owned(),
            });
        }
        Ok(strip_cr_before_lf(&output.stdout))
    }

    fn sign_with_ssh_keygen(
        &self,
        repo: &Repository,
        policy: GitEnvironmentPolicy,
        directory: &Path,
        payload: &[u8],
        checkpoint: Option<&dyn Fn() -> Result<(), Error>>,
    ) -> Result<Vec<u8>, Error> {
        let key = self.resolve_key(repo, policy, directory, checkpoint)?;
        let private = tempfile::Builder::new()
            .prefix(PRIVATE_DIRECTORY_PREFIX)
            .permissions(std::fs::Permissions::from_mode(PRIVATE_DIRECTORY_MODE))
            .tempdir()
            .map_err(io_failure)?;
        let result = self.sign_in_directory(
            repo,
            policy,
            (directory, private.path(), key.as_str()),
            payload,
            checkpoint,
        );
        let path = private.path().to_path_buf();
        if let Err(error) = private.close() {
            tracing::warn!(%error, path = %path.display(), "a signing directory was left");
        }
        result
    }

    fn sign_in_directory(
        &self,
        repo: &Repository,
        policy: GitEnvironmentPolicy,
        (directory, private, key): (&Path, &Path, &str),
        payload: &[u8],
        checkpoint: Option<&dyn Fn() -> Result<(), Error>>,
    ) -> Result<Vec<u8>, Error> {
        let (key_file, literal) = materialize_ssh_key(private, key)?;
        let payload_file = private.join(PAYLOAD_FILE);
        std::fs::write(&payload_file, payload).map_err(io_failure)?;
        let mut arguments: Vec<OsString> =
            ["-Y", "sign", "-n", SSH_SIGN_NAMESPACE, "-f"].map(OsString::from).into();
        arguments.push(key_file.into_os_string());
        if literal {
            arguments.push("-U".into());
        }
        arguments.push(payload_file.into_os_string());
        let output = run(
            repo,
            policy,
            Program {
                role: ProgramRole::Signer,
                configured_by: self.program.clone(),
                invocation: Invocation::Direct { program: OsStr::new(&self.program), arguments },
                directory,
                environment: Vec::new(),
                input: None,
                limits: ProgramLimits {
                    stdout: OUTPUT_LIMIT_BYTES,
                    stderr: OUTPUT_LIMIT_BYTES,
                    time: None,
                },
                force_index_file: false,
                merge_stdout_into_stderr: false,
            },
            checkpoint,
        )?;
        let failed =
            |detail: String| Error::SigningFailed { program: self.program.clone(), detail };
        if !output.status.success() {
            return Err(failed(String::from_utf8_lossy(&output.stderr).into_owned()));
        }
        std::fs::read(private.join(SIGNATURE_FILE))
            .map(|signature| strip_cr_before_lf(&signature))
            .map_err(|error| failed(error.to_string()))
    }
}

fn io_failure(error: std::io::Error) -> Error {
    Error::Git { operation: OPERATION, detail: error.to_string() }
}

fn materialize_ssh_key(directory: &Path, key: &str) -> Result<(PathBuf, bool), Error> {
    let literal = match key.strip_prefix(SSH_KEY_INLINE_PREFIX) {
        Some(material) => Some(material),
        None => key.starts_with(SSH_KEY_TYPE_PREFIX).then_some(key),
    };
    if let Some(material) = literal {
        let path = directory.join(KEY_FILE);
        std::fs::write(&path, material).map_err(io_failure)?;
        return Ok((path, true));
    }
    match key.strip_prefix(HOME_PREFIX) {
        Some(rest) => match std::env::var_os("HOME") {
            Some(home) => Ok((PathBuf::from(home).join(rest), false)),
            None => Err(Error::Signing { detail: HOME_NOT_SET.to_owned() }),
        },
        None => Ok((PathBuf::from(key), false)),
    }
}

fn strip_cr_before_lf(bytes: &[u8]) -> Vec<u8> {
    let mut result = Vec::with_capacity(bytes.len());
    let mut iterator = bytes.iter().copied().peekable();
    while let Some(byte) = iterator.next() {
        if byte == b'\r' && iterator.peek() == Some(&b'\n') {
            continue;
        }
        result.push(byte);
    }
    result
}
