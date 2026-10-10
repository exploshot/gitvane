use crate::reply::{Failure, Output, result_mismatch};
use crate::target::Target;
use crate::views;
use clap::{Args, Subcommand};
use shared_errors::Error;
use shared_types::history_purge::{PathMatcher, PruneEmpty, PurgeRequest, RefScope, SecretPattern};
use std::io::{self, BufRead, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use workspace_runtime::mutations::{MutationOperation, MutationResult};
use workspace_runtime::reads::{ReadOperation, ReadResult};

const PURGE_COMMAND: &str = "history.purge";
const UNDO_COMMAND: &str = "history.purge_undo";
const FINALIZE_COMMAND: &str = "history.purge_finalize";
const LIST_COMMAND: &str = "history.purges";
const PROMPT_OPERATION: &str = "history_confirmation";
const REPLACE_TEXT_OPERATION: &str = "history_replace_text";
const CONFIRM_PROMPT: &str = "Type 'yes' to continue: ";
const CONFIRM_WORD: &str = "yes";
const CONFIRM_REQUIRED: &str = "non-interactive history purge requires --yes";
const CONFIRM_REFUSED: &str = "history purge was not confirmed";
const CONFIRM_TOO_LONG: &str = "history confirmation exceeds the input limit";
const PREVIEW_FINGERPRINT_MISSING: &str = "preview omitted its plan fingerprint";
pub const CONFIRMATION_MAX_BYTES: usize = 1024;
const REPLACE_REGEX_PREFIX: &[u8] = b"regex:";
const REPLACE_TEXT_MAX_BYTES: u64 = 1_048_576;
const REPLACE_TEXT_TOO_LARGE: &str = "history replace-text file exceeds the 1 MiB limit";
const REF_SELECTION_HELP: &str = "Select this ref; repeat to select several refs";

#[derive(Debug, Clone, Args, PartialEq, Eq)]
pub struct RefSelection {
    #[arg(long = "ref", help = REF_SELECTION_HELP, value_name = "REF", value_parser = crate::parse_text)]
    refs: Vec<String>,
}

impl RefSelection {
    pub fn into_scope(self) -> RefScope {
        if self.refs.is_empty() { RefScope::All } else { RefScope::Explicit { refs: self.refs } }
    }
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum HistoryCommand {
    #[command(about = "Remove paths and secrets from selected history")]
    Purge {
        #[arg(help = "Repository-relative path or glob to purge")]
        paths: Vec<PathBuf>,
        #[command(flatten)]
        refs: RefSelection,
        #[arg(long, help = "Read literal or regex: patterns from this file", value_name = "FILE")]
        replace_text: Option<PathBuf>,
        #[arg(long, help = "Keep commits emptied by the purge")]
        keep_empty: bool,
        #[arg(long, help = "Add exact purged paths to the root .gitignore")]
        add_to_gitignore: bool,
        #[arg(long, help = "Preview the purge without changing repository objects or refs")]
        dry_run: bool,
        #[arg(long, help = "Confirm the purge without a terminal prompt")]
        yes: bool,
    },
    #[command(about = "Restore refs from a history purge backup")]
    PurgeUndo {
        #[arg(help = "Purge identifier", value_parser = crate::parse_text)]
        purge_id: String,
    },
    #[command(about = "Delete purge backups and prune unreachable objects")]
    PurgeFinalize {
        #[arg(help = "Purge identifier", value_parser = crate::parse_text)]
        purge_id: String,
        #[arg(long, help = "Confirm irreversible finalization without a terminal prompt")]
        yes: bool,
    },
    #[command(about = "List restorable history purges")]
    Purges,
}

pub async fn run(command: HistoryCommand, target: &Target) -> Result<Output, Failure> {
    match command {
        HistoryCommand::Purge {
            paths,
            refs,
            replace_text,
            keep_empty,
            add_to_gitignore,
            dry_run,
            yes,
        } => {
            let mut request = PurgeRequest {
                paths: paths.iter().map(|path| matcher(path)).collect::<Result<_, _>>()?,
                refs: refs.into_scope(),
                replace_text: match replace_text {
                    Some(path) => patterns(&path)?,
                    None => Vec::new(),
                },
                prune_empty: if keep_empty { PruneEmpty::Keep } else { PruneEmpty::Drop },
                dry_run,
                add_to_gitignore,
                expected_plan_fingerprint: None,
            };
            if !dry_run && !yes {
                require_terminal()?;
                let mut preview = request.clone();
                preview.dry_run = true;
                let result =
                    target.mutate(MutationOperation::PurgeHistory { request: preview }).await?;
                let MutationResult::PurgeHistory(report) = result else {
                    return Err(result_mismatch(PURGE_COMMAND));
                };
                confirm(&views::history_report(&report, true))?;
                request.expected_plan_fingerprint =
                    Some(report.plan_fingerprint.ok_or_else(|| Error::HistoryPurgeRefused {
                        reason: PREVIEW_FINGERPRINT_MISSING.to_owned(),
                    })?);
            }
            let result = target.mutate(MutationOperation::PurgeHistory { request }).await?;
            let MutationResult::PurgeHistory(report) = &result else {
                return Err(result_mismatch(PURGE_COMMAND));
            };
            Output::new(PURGE_COMMAND, &result, views::history_report(report, dry_run))
        }
        HistoryCommand::PurgeUndo { purge_id } => {
            let result = target.mutate(MutationOperation::UndoHistoryPurge { purge_id }).await?;
            let MutationResult::UndoHistoryPurge(report) = &result else {
                return Err(result_mismatch(UNDO_COMMAND));
            };
            Output::new(UNDO_COMMAND, &result, views::history_undone(report))
        }
        HistoryCommand::PurgeFinalize { purge_id, yes } => {
            if !yes {
                require_terminal()?;
                confirm(&finalize_prompt(&purge_id))?;
            }
            let result = target
                .mutate(MutationOperation::FinalizeHistoryPurge { purge_id: purge_id.clone() })
                .await?;
            let MutationResult::FinalizeHistoryPurge(()) = &result else {
                return Err(result_mismatch(FINALIZE_COMMAND));
            };
            Output::new(FINALIZE_COMMAND, &result, views::history_finalized(&purge_id))
        }
        HistoryCommand::Purges => {
            let result = target.read(ReadOperation::HistoryPurges {}).await?;
            let ReadResult::HistoryPurges(manifests) = &result else {
                return Err(result_mismatch(LIST_COMMAND));
            };
            Output::new(LIST_COMMAND, &result, views::history_purges(manifests))
        }
    }
}

pub fn finalize_prompt(purge_id: &str) -> String {
    format!("Finalize purge {}? This cannot be undone.\n", views::sanitize(purge_id))
}

fn matcher(path: &Path) -> Result<PathMatcher, Failure> {
    #[cfg(unix)]
    let bytes = {
        use std::os::unix::ffi::OsStrExt;
        path.as_os_str().as_bytes().to_vec()
    };
    #[cfg(not(unix))]
    let bytes = path
        .to_str()
        .ok_or_else(|| Error::Validation { reason: "path is not valid UTF-8".to_owned() })?
        .as_bytes()
        .to_vec();
    if bytes.contains(&b'*') || bytes.contains(&b'?') || bytes.contains(&b'[') {
        Ok(PathMatcher::Glob { pattern: bytes })
    } else if bytes.ends_with(b"/") {
        Ok(PathMatcher::Directory { path: bytes[..bytes.len() - 1].to_vec() })
    } else {
        Ok(PathMatcher::Exact { path: bytes })
    }
}

fn replace_text_too_large() -> Failure {
    Error::Validation { reason: REPLACE_TEXT_TOO_LARGE.to_owned() }.into()
}

fn patterns(path: &Path) -> Result<Vec<SecretPattern>, Failure> {
    let file = std::fs::File::open(path).map_err(|error| Error::Repo {
        operation: REPLACE_TEXT_OPERATION,
        path: Some(path.to_path_buf()),
        detail: error.to_string(),
    })?;
    let length = file
        .metadata()
        .map_err(|error| Error::Repo {
            operation: REPLACE_TEXT_OPERATION,
            path: Some(path.to_path_buf()),
            detail: error.to_string(),
        })?
        .len();
    if length > REPLACE_TEXT_MAX_BYTES {
        return Err(replace_text_too_large());
    }
    let mut contents = Vec::new();
    file.take(REPLACE_TEXT_MAX_BYTES + 1).read_to_end(&mut contents).map_err(|error| {
        Error::Repo {
            operation: REPLACE_TEXT_OPERATION,
            path: Some(path.to_path_buf()),
            detail: error.to_string(),
        }
    })?;
    if contents.len() as u64 > REPLACE_TEXT_MAX_BYTES {
        return Err(replace_text_too_large());
    }
    Ok(contents
        .split(|byte| *byte == b'\n')
        .map(|line| if line.ends_with(b"\r") { &line[..line.len() - 1] } else { line })
        .filter(|line| !line.is_empty())
        .map(|line| match line.strip_prefix(REPLACE_REGEX_PREFIX) {
            Some(pattern) if !pattern.is_empty() => {
                SecretPattern::Regex { pattern: pattern.to_vec() }
            }
            _ => SecretPattern::Literal { bytes: line.to_vec() },
        })
        .collect::<Vec<_>>())
}

fn confirm(summary: &str) -> Result<(), Failure> {
    require_terminal()?;
    let mut stderr = io::stderr().lock();
    stderr.write_all(summary.as_bytes()).map_err(prompt_error)?;
    stderr.write_all(CONFIRM_PROMPT.as_bytes()).map_err(prompt_error)?;
    stderr.flush().map_err(prompt_error)?;
    read_confirmation(io::stdin().lock())
}

pub fn read_confirmation<R: BufRead>(reader: R) -> Result<(), Failure> {
    let mut answer = Vec::new();
    reader
        .take((CONFIRMATION_MAX_BYTES + 1) as u64)
        .read_until(b'\n', &mut answer)
        .map_err(prompt_error)?;
    if answer.len() > CONFIRMATION_MAX_BYTES {
        return Err(Error::Validation { reason: CONFIRM_TOO_LONG.to_owned() }.into());
    }
    let answer = std::str::from_utf8(&answer)
        .map_err(|error| prompt_error(io::Error::new(io::ErrorKind::InvalidData, error)))?;
    if answer.trim() != CONFIRM_WORD {
        return Err(Error::Validation { reason: CONFIRM_REFUSED.to_owned() }.into());
    }
    Ok(())
}

fn require_terminal() -> Result<(), Failure> {
    if !io::stdin().is_terminal() || !io::stderr().is_terminal() {
        return Err(Error::Validation { reason: CONFIRM_REQUIRED.to_owned() }.into());
    }
    Ok(())
}

fn prompt_error(error: io::Error) -> Failure {
    Error::Repo { operation: PROMPT_OPERATION, path: None, detail: error.to_string() }.into()
}
