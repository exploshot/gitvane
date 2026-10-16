use std::io::{self, IsTerminal, Write};
use std::path::PathBuf;

use clap::Subcommand;
use shared_errors::Error;
use shared_types::{FeedbackAttachmentKind, FeedbackDraft};

use crate::reply::{Failure, Output};

const INVALID_DRAFT: &str = "feedback draft payload is invalid";
const KINDS_COMMAND: &str = "feedback.kinds";
const LOGS_COMMAND: &str = "feedback.logs";
const SUBMIT_COMMAND: &str = "feedback.submit";
const LOG_CONFIRMATION_REQUIRED: &str = "feedback logs require a terminal confirmation or --yes";
const LOG_CONFIRMATION_DECLINED: &str = "feedback logs were not confirmed";
const LOG_CONFIRMATION_PROMPT: &str = "\nSend these logs? [y/N] ";
const LOG_PREVIEW_OPERATION: &str = "feedback_log_preview";
const SCREENSHOT_UNSUPPORTED: &str = "view screenshot requires the GUI";
const FILE_NAME_INVALID: &str = "attachment file name is invalid";
const FILE_READ_FAILED: &str = "attachment file could not be read";

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum FeedbackCommand {
    #[command(about = "List available feedback kinds")]
    Kinds,
    #[command(about = "Print the redacted app log preview")]
    Logs,
    #[command(about = "Submit feedback from a JSON draft")]
    Submit {
        #[arg(long, value_parser = crate::parse_text, help = "Feedback draft to submit")]
        draft: String,
        #[arg(long = "attach", help = "Attach an image file")]
        attach: Vec<PathBuf>,
        #[arg(long, help = "Request a view screenshot (GUI only; the CLI refuses it)")]
        screenshot: bool,
        #[arg(long, help = "Include the redacted app log preview")]
        logs: bool,
        #[arg(long, help = "Confirm log inclusion without a prompt")]
        yes: bool,
    },
}

fn confirm_logs(text: &str, yes: bool) -> Result<(), Error> {
    let interactive = io::stdin().is_terminal() && io::stderr().is_terminal();
    if !interactive && !yes {
        return Err(Error::Validation { reason: LOG_CONFIRMATION_REQUIRED.to_owned() });
    }
    let mut stderr = io::stderr().lock();
    stderr.write_all(text.as_bytes()).map_err(|error| Error::Repo {
        operation: LOG_PREVIEW_OPERATION,
        path: None,
        detail: error.to_string(),
    })?;
    if yes {
        return Ok(());
    }
    stderr.write_all(LOG_CONFIRMATION_PROMPT.as_bytes()).map_err(|error| Error::Repo {
        operation: LOG_PREVIEW_OPERATION,
        path: None,
        detail: error.to_string(),
    })?;
    stderr.flush().map_err(|error| Error::Repo {
        operation: LOG_PREVIEW_OPERATION,
        path: None,
        detail: error.to_string(),
    })?;
    let mut answer = String::new();
    io::stdin().read_line(&mut answer).map_err(|error| Error::Repo {
        operation: LOG_PREVIEW_OPERATION,
        path: None,
        detail: error.to_string(),
    })?;
    if answer.trim().eq_ignore_ascii_case("yes") || answer.trim().eq_ignore_ascii_case("y") {
        Ok(())
    } else {
        Err(Error::Validation { reason: LOG_CONFIRMATION_DECLINED.to_owned() })
    }
}

pub async fn run(command: FeedbackCommand) -> Result<Output, Failure> {
    match command {
        FeedbackCommand::Kinds => {
            let kinds = gitvane_core::feedback::kinds().await?;
            let text = kinds
                .iter()
                .map(|kind| format!("{}  {}\n", kind.id, kind.name))
                .collect::<Vec<_>>()
                .join("");
            Output::new(KINDS_COMMAND, &kinds, text)
        }
        FeedbackCommand::Logs => {
            gitvane_core::feedback_log::prepare_preview()?;
            let preview = gitvane_core::feedback_log::preview()?;
            Output::new(LOGS_COMMAND, &preview.text, preview.text.clone())
        }
        FeedbackCommand::Submit { draft, attach, screenshot, logs, yes } => {
            if screenshot {
                return Err(Error::FeedbackUnsupported { feature: SCREENSHOT_UNSUPPORTED }.into());
            }
            let mut draft: FeedbackDraft = serde_json::from_str(&draft)
                .map_err(|_| Error::Validation { reason: INVALID_DRAFT.to_owned() })?;
            if draft.attachments.len() + attach.len() + usize::from(logs)
                > providers::feedback::FEEDBACK_MAX_ATTACHMENTS
            {
                return Err(Error::FeedbackAttachmentLimit { reason: "file count" }.into());
            }
            for path in attach {
                let metadata = std::fs::metadata(&path)
                    .map_err(|_| Error::FeedbackAttachmentInvalid { reason: FILE_READ_FAILED })?;
                if metadata.len() > providers::feedback::FEEDBACK_MAX_FILE_BYTES as u64 {
                    return Err(Error::FeedbackAttachmentLimit { reason: "file size" }.into());
                }
                let file_name = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .ok_or(Error::FeedbackAttachmentInvalid { reason: FILE_NAME_INVALID })?;
                let bytes = std::fs::read(&path)
                    .map_err(|_| Error::FeedbackAttachmentInvalid { reason: FILE_READ_FAILED })?;
                draft.attachments.push(providers::feedback::image_attachment(
                    FeedbackAttachmentKind::UserImage,
                    file_name.to_owned(),
                    &bytes,
                )?);
            }
            if logs {
                gitvane_core::feedback_log::prepare_preview()?;
                let preview = gitvane_core::feedback_log::preview()?;
                confirm_logs(&preview.text, yes)?;
                draft.attachments.push(preview.attachment);
            }
            let receipt = gitvane_core::feedback::submit(draft).await?;
            Output::new(
                SUBMIT_COMMAND,
                &receipt,
                format!("Feedback submitted: {}\n", receipt.issue_id),
            )
        }
    }
}
