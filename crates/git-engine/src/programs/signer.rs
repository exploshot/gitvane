use std::path::PathBuf;

use git2::{Config, ErrorCode, Repository};
use shared_errors::{Error, ProgramRole};
use shared_types::SigningFormat;

use crate::GitEnvironmentPolicy;
use crate::programs::{Invocation, Program, ProgramLimits, run};
use crate::repository::git_err;
use crate::signing::{
    COMMIT_KEY, FORMAT_KEY, KEY_KEY, OPENPGP, PROGRAM_KEY, SSH, SSH_PROGRAM_KEY, TAG_KEY, X509,
};

const OPERATION: &str = "sign_payload";
const CONFIG_OPERATION: &str = "read_signing_configuration";
const OPENPGP_PROGRAM_KEY: &str = "gpg.openpgp.program";
const X509_PROGRAM_KEY: &str = "gpg.x509.program";
const SSH_DEFAULT_KEY_COMMAND_KEY: &str = "gpg.ssh.defaultKeyCommand";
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
const HOME_NOT_SET: &str = "HOME is not set";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SignedObject {
    Commit,
    Tag,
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
    let key = match object {
        SignedObject::Commit => COMMIT_KEY,
        SignedObject::Tag => TAG_KEY,
    };
    enabled(config, key)
}

impl Signer {
    pub(crate) fn configured(config: &Config, committer: &str) -> Result<Self, Error> {
        let format = format(config)?;
        let program = match format {
            SigningFormat::Openpgp => match optional(config, OPENPGP_PROGRAM_KEY)? {
                Some(value) => value,
                None => match optional(config, PROGRAM_KEY)? {
                    Some(value) => value,
                    None => DEFAULT_OPENPGP_PROGRAM.to_owned(),
                },
            },
            SigningFormat::X509 => match optional(config, X509_PROGRAM_KEY)? {
                Some(value) => value,
                None => DEFAULT_X509_PROGRAM.to_owned(),
            },
            SigningFormat::Ssh => match optional(config, SSH_PROGRAM_KEY)? {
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
            (None, SigningFormat::Ssh) => match optional(config, SSH_DEFAULT_KEY_COMMAND_KEY)? {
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
        directory: &std::path::Path,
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
                        configured_by: SSH_DEFAULT_KEY_COMMAND_KEY.to_owned(),
                        invocation: Invocation::Shell { script: command, arguments: Vec::new() },
                        directory,
                        environment: Vec::new(),
                        input: None,
                        limits: ProgramLimits {
                            stdout: OUTPUT_LIMIT_BYTES,
                            stderr: OUTPUT_LIMIT_BYTES,
                            time: None,
                        },
                    },
                    checkpoint,
                )?;
                if !output.status.success() {
                    return Err(Error::SigningFailed {
                        program: SSH_DEFAULT_KEY_COMMAND_KEY.to_owned(),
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
        directory: &std::path::Path,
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
                    program: std::ffi::OsStr::new(&self.program),
                    arguments: ["--status-fd=2", "-bsau", &key]
                        .into_iter()
                        .map(std::ffi::OsString::from)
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
        directory: &std::path::Path,
        payload: &[u8],
        checkpoint: Option<&dyn Fn() -> Result<(), Error>>,
    ) -> Result<Vec<u8>, Error> {
        let key = self.resolve_key(repo, policy, directory, checkpoint)?;
        let (key_file, literal) = materialize_ssh_key(directory, &key)?;
        let payload_file =
            directory.join(format!(".gitvane-signer-payload-{}", std::process::id()));
        let signature_file = payload_file.with_extension("sig");
        let written = std::fs::write(&payload_file, payload);
        let result = match written {
            Err(error) => Err(Error::Git { operation: OPERATION, detail: error.to_string() }),
            Ok(()) => {
                let mut arguments = vec![
                    "-Y".to_owned(),
                    "sign".to_owned(),
                    "-n".to_owned(),
                    SSH_SIGN_NAMESPACE.to_owned(),
                    "-f".to_owned(),
                    key_file.to_string_lossy().into_owned(),
                ];
                if literal {
                    arguments.push("-U".to_owned());
                }
                arguments.push(payload_file.to_string_lossy().into_owned());
                let outcome = run(
                    repo,
                    policy,
                    Program {
                        role: ProgramRole::Signer,
                        configured_by: self.program.clone(),
                        invocation: Invocation::Direct {
                            program: std::ffi::OsStr::new(&self.program),
                            arguments: arguments
                                .into_iter()
                                .map(std::ffi::OsString::from)
                                .collect(),
                        },
                        directory,
                        environment: Vec::new(),
                        input: None,
                        limits: ProgramLimits {
                            stdout: OUTPUT_LIMIT_BYTES,
                            stderr: OUTPUT_LIMIT_BYTES,
                            time: None,
                        },
                    },
                    checkpoint,
                );
                match outcome {
                    Ok(output) if output.status.success() => std::fs::read(&signature_file)
                        .map_err(|error| Error::SigningFailed {
                            program: self.program.clone(),
                            detail: error.to_string(),
                        }),
                    Ok(output) => Err(Error::SigningFailed {
                        program: self.program.clone(),
                        detail: String::from_utf8_lossy(&output.stderr).into_owned(),
                    }),
                    Err(error) => Err(error),
                }
            }
        };
        let _ = std::fs::remove_file(&payload_file);
        let _ = std::fs::remove_file(&signature_file);
        if literal {
            let _ = std::fs::remove_file(&key_file);
        }
        Ok(strip_cr_before_lf(&result?))
    }
}

fn materialize_ssh_key(directory: &std::path::Path, key: &str) -> Result<(PathBuf, bool), Error> {
    if let Some(material) = key.strip_prefix(SSH_KEY_INLINE_PREFIX) {
        Ok((write_temporary_key(directory, material)?, true))
    } else if key.starts_with(SSH_KEY_TYPE_PREFIX) {
        Ok((write_temporary_key(directory, key)?, true))
    } else if let Some(rest) = key.strip_prefix(HOME_PREFIX) {
        match std::env::var_os("HOME") {
            Some(home) => Ok((PathBuf::from(home).join(rest), false)),
            None => Err(Error::Signing { detail: HOME_NOT_SET.to_owned() }),
        }
    } else {
        Ok((PathBuf::from(key), false))
    }
}

#[cfg(unix)]
fn write_temporary_key(directory: &std::path::Path, material: &str) -> Result<PathBuf, Error> {
    use std::io::Write as _;
    use std::os::unix::fs::OpenOptionsExt;
    let path = directory.join(format!(".gitvane-signer-key-{}", std::process::id()));
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    file.write_all(material.as_bytes())
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    Ok(path)
}

#[cfg(not(unix))]
fn write_temporary_key(directory: &std::path::Path, material: &str) -> Result<PathBuf, Error> {
    let path = directory.join(format!(".gitvane-signer-key-{}", std::process::id()));
    std::fs::write(&path, material)
        .map_err(|error| Error::Git { operation: OPERATION, detail: error.to_string() })?;
    Ok(path)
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
