use clap::{error::ErrorKind, Parser};
use gitvane_cli::reply::{Failure, Reply, EXIT_INVALID_INPUT};
use gitvane_cli::{commands, views, Cli};
use shared_errors::Error;
use std::{io::Write, process::ExitCode};

const OUTPUT_OPERATION: &str = "cli_output_write";
const JSON_FLAG: &str = "--json";

#[tokio::main]
async fn main() -> Result<ExitCode, Error> {
    let arguments: Vec<_> = std::env::args_os().collect();
    let cli = match Cli::try_parse_from(&arguments) {
        Ok(cli) => cli,
        Err(error) => return Ok(usage(&arguments, &error)?),
    };
    if matches!(&cli.command, commands::Command::Mcp) {
        gitvane_cli::mcp::serve(&cli.global).await?;
        return Ok(ExitCode::SUCCESS);
    }
    let json = cli.global.json;
    match commands::run(cli.command, &cli.global).await {
        Ok(output) if json => {
            write_output(std::io::stdout().lock(), &json_line(&Reply::success(&output))?)?;
            Ok(ExitCode::SUCCESS)
        }
        Ok(output) => {
            write_output(std::io::stdout().lock(), &output.text)?;
            Ok(ExitCode::SUCCESS)
        }
        Err(failure) => {
            if json {
                write_output(std::io::stdout().lock(), &json_line(&Reply::failure(&failure))?)?;
            } else {
                write_output(std::io::stderr().lock(), &views::error(&failure.message()))?;
            }
            Ok(ExitCode::from(failure.exit_code()))
        }
    }
}

fn usage(arguments: &[std::ffi::OsString], error: &clap::Error) -> Result<ExitCode, Error> {
    if matches!(error.kind(), ErrorKind::DisplayHelp | ErrorKind::DisplayVersion) {
        write_output(std::io::stdout().lock(), &error.to_string())?;
        return Ok(ExitCode::SUCCESS);
    }
    if arguments.iter().any(|argument| argument == JSON_FLAG) {
        let failure = Failure::Local(Error::Validation { reason: error.to_string() });
        write_output(std::io::stdout().lock(), &json_line(&Reply::failure(&failure))?)?;
    } else {
        write_output(std::io::stderr().lock(), &error.to_string())?;
    }
    Ok(ExitCode::from(EXIT_INVALID_INPUT))
}

fn json_line(reply: &Reply) -> Result<String, Error> {
    Ok(format!("{}\n", reply.to_json()?))
}

fn write_output(mut writer: impl Write, output: &str) -> Result<(), Error> {
    writer.write_all(output.as_bytes()).map_err(|error| Error::Repo {
        operation: OUTPUT_OPERATION,
        path: None,
        detail: error.to_string(),
    })
}
