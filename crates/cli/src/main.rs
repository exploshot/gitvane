use clap::{error::ErrorKind, Parser};
use gitvane_cli::{execute, refusal, Cli, Command, RefusalCode, WorktreeCommand};
use shared_errors::Error;
use std::{io::Write, process::ExitCode};

const OUTPUT_OPERATION: &str = "cli_output_write";
const ARGUMENT_ERROR_EXIT: u8 = 2;

#[tokio::main]
async fn main() -> Result<ExitCode, Error> {
    let arguments: Vec<_> = std::env::args_os().collect();
    let cli = match Cli::try_parse_from(&arguments) {
        Ok(cli) => cli,
        Err(error) => {
            if matches!(error.kind(), ErrorKind::DisplayHelp | ErrorKind::DisplayVersion) {
                write_output(std::io::stdout().lock(), &error.to_string())?;
                return Ok(ExitCode::SUCCESS);
            }
            if arguments.iter().any(|argument| argument == "--json") {
                let reply = refusal(
                    RefusalCode::InvalidArguments,
                    Error::Validation { reason: error.to_string() },
                );
                write_output(std::io::stdout().lock(), &format!("{}\n", reply.to_json()?))?;
            } else {
                write_output(std::io::stderr().lock(), &error.to_string())?;
            }
            return Ok(ExitCode::from(ARGUMENT_ERROR_EXIT));
        }
    };
    let (reply, json) = match cli.command {
        Command::Worktree { command: WorktreeCommand::List { repo, json } } => {
            (execute(repo).await, json)
        }
    };
    let status = if reply.succeeded() { ExitCode::SUCCESS } else { ExitCode::FAILURE };
    if json {
        write_output(std::io::stdout().lock(), &format!("{}\n", reply.to_json()?))?;
    } else {
        match reply {
            gitvane_cli::Reply::Success { result, .. } => {
                write_output(std::io::stdout().lock(), &gitvane_cli::views::worktrees(&result)?)?;
            }
            gitvane_cli::Reply::Failure { message, .. } => {
                write_output(std::io::stderr().lock(), &gitvane_cli::views::error(&message))?;
            }
        }
    }
    Ok(status)
}

fn write_output(mut writer: impl Write, output: &str) -> Result<(), Error> {
    writer.write_all(output.as_bytes()).map_err(|error| Error::Repo {
        operation: OUTPUT_OPERATION,
        path: None,
        detail: error.to_string(),
    })
}
