use std::collections::HashMap;
use std::fs::{self, File};
use std::process::Command;

use git2::{Commit, Config, ConfigLevel, ErrorCode, Oid, Repository, Sort, Tree};
use shared_errors::Error;
use shared_types::{
    EffectiveSigningValues, SigningFormat, SigningSettings, SigningValues, SourcedSigningValue,
};

use crate::GitEnvironmentPolicy;
use crate::git_environment::output_within_limit;
use crate::repository::git_err;

const OPERATION: &str = "signing_configuration";
const SIGN_COMMIT: &str = "sign_commit";
const X509_PROGRAM_KEY: &str = "gpg.x509.program";
const SIGNATURE_HEADER: &str = "gpgsig";
const SIGNATURE_ARMOR: &str = "-----BEGIN";
const SSH_LITERAL_PREFIX: &str = "key::";
const SSH_PUBLIC_KEY_PREFIX: &str = "ssh-";
const REF_GLOBS: [&str; 3] = ["refs/heads/*", "refs/remotes/*", "refs/tags/*"];
pub const FORMAT_KEY: &str = "gpg.format";
pub const KEY_KEY: &str = "user.signingkey";
pub const COMMIT_KEY: &str = "commit.gpgsign";
pub const TAG_KEY: &str = "tag.gpgsign";
pub const PROGRAM_KEY: &str = "gpg.program";
pub const SSH_PROGRAM_KEY: &str = "gpg.ssh.program";
pub const OPENPGP: &str = "openpgp";
pub const SSH: &str = "ssh";
pub const X509: &str = "x509";
pub const TRUE: &str = "true";
pub const FALSE: &str = "false";

fn invalid(detail: &str) -> Error {
    Error::Signing { detail: detail.to_owned() }
}

fn optional(config: &Config, key: &str) -> Result<Option<String>, Error> {
    match config.get_string(key) {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(None),
        Err(error) => Err(git_err(OPERATION, error)),
    }
}

fn enabled(config: &Config, key: &str) -> Result<bool, Error> {
    match config.get_bool(key) {
        Ok(value) => Ok(value),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(false),
        Err(error) => Err(git_err(OPERATION, error)),
    }
}

fn format(config: &Config) -> Result<SigningFormat, Error> {
    match optional(config, FORMAT_KEY)?.as_deref() {
        None | Some(OPENPGP) => Ok(SigningFormat::Openpgp),
        Some(SSH) => Ok(SigningFormat::Ssh),
        Some(X509) => Ok(SigningFormat::X509),
        Some(_) => Err(invalid("unsupported Git signing format")),
    }
}

fn values(config: &Config) -> Result<SigningValues, Error> {
    Ok(SigningValues {
        format: format(config)?,
        key: optional(config, KEY_KEY)?,
        commit_sign: enabled(config, COMMIT_KEY)?,
        tag_sign: enabled(config, TAG_KEY)?,
        gpg_program: optional(config, PROGRAM_KEY)?,
        ssh_program: optional(config, SSH_PROGRAM_KEY)?,
    })
}

fn sourced(config: &Config, key: &str) -> Result<SourcedSigningValue, Error> {
    match config.get_entry(key) {
        Ok(entry) => Ok(SourcedSigningValue {
            value: if entry.has_value() {
                Some(entry.value().map_err(|error| git_err(OPERATION, error))?.to_owned())
            } else {
                Some(TRUE.to_owned())
            },
            level: Some(
                match entry.level() {
                    ConfigLevel::Local | ConfigLevel::Worktree => "local",
                    ConfigLevel::Global | ConfigLevel::XDG => "global",
                    ConfigLevel::System => "system",
                    ConfigLevel::App | ConfigLevel::Highest => "application",
                }
                .to_owned(),
            ),
        }),
        Err(error) if error.code() == ErrorCode::NotFound => {
            Ok(SourcedSigningValue { value: None, level: None })
        }
        Err(error) => Err(git_err(OPERATION, error)),
    }
}

fn sourced_with_default(
    config: &Config,
    key: &str,
    default: &str,
) -> Result<SourcedSigningValue, Error> {
    let mut value = sourced(config, key)?;
    if value.value.is_none() {
        value.value = Some(default.to_owned());
    }
    Ok(value)
}

fn sourced_bool(config: &Config, key: &str) -> Result<SourcedSigningValue, Error> {
    let mut value = sourced(config, key)?;
    value.value = Some(if enabled(config, key)? { TRUE } else { FALSE }.to_owned());
    Ok(value)
}

fn failed(error: git2::Error) -> Error {
    git_err(SIGN_COMMIT, error)
}

fn unsignable(error: std::io::Error) -> Error {
    invalid(&format!("the commit could not be signed: {error}"))
}

pub(crate) fn commit(
    repository: &Repository,
    author: &git2::Signature<'_>,
    committer: &git2::Signature<'_>,
    message: &str,
    tree: &Tree<'_>,
    parents: &[&Commit<'_>],
) -> Result<Oid, Error> {
    let config = repository.config().map_err(failed)?;
    if !enabled(&config, COMMIT_KEY)? {
        return repository.commit(None, author, committer, message, tree, parents).map_err(failed);
    }
    let buffer = repository
        .commit_create_buffer(author, committer, message, tree, parents)
        .map_err(failed)?;
    let content =
        std::str::from_utf8(&buffer).map_err(|_| invalid("a commit to sign must be UTF-8"))?;
    let signature = signature(repository, &config, content)?;
    repository.commit_signed(content, &signature, None).map_err(failed)
}

pub(crate) fn amend(
    repository: &Repository,
    head: &Commit<'_>,
    message: &str,
    tree: &Tree<'_>,
) -> Result<Oid, Error> {
    let parents = head.parents().collect::<Vec<_>>();
    let parents = parents.iter().collect::<Vec<_>>();
    commit(repository, &head.author(), &head.committer(), message, tree, &parents)
}

fn signature(repository: &Repository, config: &Config, content: &str) -> Result<String, Error> {
    let format = format(config)?;
    let (program_key, fallback) = match format {
        SigningFormat::Openpgp => (PROGRAM_KEY, "gpg"),
        SigningFormat::Ssh => (SSH_PROGRAM_KEY, "ssh-keygen"),
        SigningFormat::X509 => (X509_PROGRAM_KEY, "gpgsm"),
    };
    let program = match optional(config, program_key)? {
        Some(program) => program,
        None => fallback.to_owned(),
    };
    if !valid_program(&program) {
        return Err(invalid("the configured signing program path is not allowed"));
    }
    let key = optional(config, KEY_KEY)?.filter(|key| !key.is_empty());
    let directory = tempfile::tempdir().map_err(unsignable)?;
    let payload = directory.path().join("commit");
    fs::write(&payload, content).map_err(unsignable)?;
    let mut command = Command::new(&program);
    if format == SigningFormat::Ssh {
        let key = key.ok_or_else(|| invalid("user.signingkey is not set for SSH signing"))?;
        command.args(["-Y", "sign", "-n", "git", "-f"]);
        let literal = match key.strip_prefix(SSH_LITERAL_PREFIX) {
            Some(literal) => Some(literal),
            None => key.starts_with(SSH_PUBLIC_KEY_PREFIX).then_some(key.as_str()),
        };
        match literal {
            Some(literal) => {
                let file = directory.path().join("key");
                fs::write(&file, format!("{literal}\n")).map_err(unsignable)?;
                command.arg(file).arg("-U");
            }
            None => {
                command.arg(config.get_path(KEY_KEY).map_err(failed)?);
            }
        }
        command.arg(&payload);
    } else {
        let key = match key {
            Some(key) => key,
            None => {
                let identity = repository.signature().map_err(failed)?;
                let name = identity.name().map_err(failed)?;
                format!("{name} <{}>", identity.email().map_err(failed)?)
            }
        };
        command.args(["--status-fd=2", "-bsau", &key]);
        command.stdin(File::open(&payload).map_err(unsignable)?);
    }
    let output = output_within_limit(&mut command, SIGN_COMMIT)?;
    if !output.status.success() {
        let detail = String::from_utf8_lossy(&output.stderr);
        return Err(invalid(&format!("{program} could not sign: {}", detail.trim())));
    }
    let signed = match format {
        SigningFormat::Ssh => fs::read(payload.with_extension("sig")).map_err(unsignable)?,
        SigningFormat::Openpgp | SigningFormat::X509 => output.stdout,
    };
    match std::str::from_utf8(&signed) {
        Ok(signed) if signed.starts_with(SIGNATURE_ARMOR) => Ok(signed.trim_end().to_owned()),
        _ => Err(invalid(&format!("{program} returned no signature"))),
    }
}

fn is_signed(commit: &Commit<'_>) -> Result<bool, Error> {
    match commit.header_field_bytes(SIGNATURE_HEADER) {
        Ok(_) => Ok(true),
        Err(error) if error.code() == ErrorCode::NotFound => Ok(false),
        Err(error) => Err(failed(error)),
    }
}

pub(crate) fn sign_new(repository: &Repository, tips: &mut [&mut Oid]) -> Result<(), Error> {
    if tips.is_empty() || !enabled(&repository.config().map_err(failed)?, COMMIT_KEY)? {
        return Ok(());
    }
    let mut walk = repository.revwalk().map_err(failed)?;
    walk.set_sorting(Sort::TOPOLOGICAL | Sort::REVERSE).map_err(failed)?;
    for tip in tips.iter() {
        walk.push(**tip).map_err(failed)?;
    }
    for glob in REF_GLOBS {
        walk.hide_glob(glob).map_err(failed)?;
    }
    let mut signed = HashMap::<Oid, Oid>::new();
    for oid in walk {
        let original = repository.find_commit(oid.map_err(failed)?).map_err(failed)?;
        let remapped = original
            .parent_ids()
            .any(|parent| signed.get(&parent).is_some_and(|new| *new != parent));
        if !remapped && is_signed(&original)? {
            continue;
        }
        let parents = original
            .parent_ids()
            .map(|parent| repository.find_commit(*signed.entry(parent).or_insert(parent)))
            .collect::<Result<Vec<_>, _>>()
            .map_err(failed)?;
        let replaced = commit(
            repository,
            &original.author(),
            &original.committer(),
            original.message_raw().map_err(failed)?,
            &original.tree().map_err(failed)?,
            &parents.iter().collect::<Vec<_>>(),
        )?;
        signed.insert(original.id(), replaced);
    }
    for tip in tips {
        if let Some(replaced) = signed.get(&**tip) {
            **tip = *replaced;
        }
    }
    Ok(())
}

pub(crate) fn lost_signatures(
    repository: &Repository,
    rewritten: impl Iterator<Item = Result<Oid, git2::Error>>,
) -> Result<usize, Error> {
    if enabled(&repository.config().map_err(failed)?, COMMIT_KEY)? {
        return Ok(0);
    }
    let mut signed = 0;
    for oid in rewritten {
        let commit = repository.find_commit(oid.map_err(failed)?).map_err(failed)?;
        signed += usize::from(is_signed(&commit)?);
    }
    Ok(signed)
}

pub fn get_signing_settings(
    repo_path: Option<&str>,
    environment: GitEnvironmentPolicy,
) -> Result<SigningSettings, Error> {
    let global = values(&crate::caller_config::global_files(None, false)?)?;
    let effective = match repo_path {
        Some(path) => {
            let repo = crate::caller_config::open(path, environment)?;
            let config = repo.config().map_err(|error| git_err(OPERATION, error))?;
            Some(EffectiveSigningValues {
                format: sourced_with_default(&config, FORMAT_KEY, OPENPGP)?,
                key: sourced(&config, KEY_KEY)?,
                commit_sign: sourced_bool(&config, COMMIT_KEY)?,
                tag_sign: sourced_bool(&config, TAG_KEY)?,
                gpg_program: sourced(&config, PROGRAM_KEY)?,
                ssh_program: sourced(&config, SSH_PROGRAM_KEY)?,
            })
        }
        None => None,
    };
    Ok(SigningSettings { global, effective })
}

fn valid_program(value: &str) -> bool {
    let path = std::path::Path::new(value);
    !value.is_empty()
        && !value.chars().any(char::is_control)
        && !path.components().any(|part| part == std::path::Component::ParentDir)
        && (!value.contains(std::path::MAIN_SEPARATOR) || path.is_absolute())
}

pub fn set_global_signing_value(key: &str, value: &str) -> Result<(), Error> {
    let global = crate::caller_config::global_files(None, true)?;
    let reset = matches!(key, KEY_KEY | PROGRAM_KEY | SSH_PROGRAM_KEY) && value.is_empty();
    let mut removed = Vec::new();
    (|| loop {
        let level = match global.get_entry(key) {
            Ok(entry) => entry.level(),
            Err(error) if error.code() == ErrorCode::NotFound && reset => return Ok(()),
            Err(error) if error.code() == ErrorCode::NotFound => ConfigLevel::Global,
            Err(error) => return Err(git_err(OPERATION, error)),
        };
        let mut config = global.open_level(level).map_err(|error| git_err(OPERATION, error))?;
        match key {
            FORMAT_KEY if matches!(value, OPENPGP | SSH | X509) => config.set_str(key, value),
            COMMIT_KEY | TAG_KEY if matches!(value, TRUE | FALSE) => config.set_str(key, value),
            _ if reset => config.remove(key),
            KEY_KEY if !value.chars().any(char::is_control) => config.set_str(key, value),
            PROGRAM_KEY | SSH_PROGRAM_KEY if valid_program(value) => config.set_str(key, value),
            _ => return Err(invalid("invalid signing configuration value")),
        }
        .map_err(|error| git_err(OPERATION, error))?;
        if !reset {
            return Ok(());
        }
        removed.push(level);
    })()
    .map_err(|error| {
        if removed.is_empty() {
            error
        } else {
            invalid(&format!(
                "reset {key} removed definitions at {removed:?} before failing: {error}"
            ))
        }
    })
}
