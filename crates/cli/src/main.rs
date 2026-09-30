use clap::{error::ErrorKind, Parser};
use gitvane_cli::reply::{Failure, Reply, EXIT_INVALID_INPUT};
use gitvane_cli::{commands, views, Cli};
use shared_errors::Error;
use std::{
    io::{IsTerminal, Write},
    process::ExitCode,
};

const OUTPUT_OPERATION: &str = "cli_output_write";
const JSON_FLAG: &str = "--json";
const SIGPIPE_EXIT_CODE: i32 = 141;
const WARNING_PREFIX: &str = "warning: ";

#[tokio::main]
async fn main() -> Result<ExitCode, Error> {
    let arguments: Vec<_> = std::env::args_os().collect();
    let mut cli = match Cli::try_parse_from(&arguments) {
        Ok(cli) => cli,
        Err(error) => return usage(&arguments, &error),
    };
    cli.preserve_diff_path_separator(&arguments);
    if matches!(&cli.command, commands::Command::Mcp) {
        gitvane_cli::mcp::serve(&cli.global).await?;
        return Ok(ExitCode::SUCCESS);
    }
    cli.global.interactive_credentials =
        std::io::stdin().is_terminal() && std::io::stderr().is_terminal();
    let json = cli.global.json;
    if matches!(&cli.command, commands::Command::Log { limit: None, cursor: None, .. }) {
        let result = if json {
            commands::stream_log_json(cli.command, &cli.global, |output| {
                let line = json_line(&Reply::from_output(output))?;
                write_output(std::io::stdout().lock(), &line).map_err(Failure::from)
            })
            .await
        } else {
            commands::stream_log(cli.command, &cli.global, |text| {
                write_output(std::io::stdout().lock(), text).map_err(Failure::from)
            })
            .await
        };
        return match result {
            Ok(()) => Ok(ExitCode::SUCCESS),
            Err(failure) => {
                if json {
                    write_output(std::io::stdout().lock(), &json_line(&Reply::failure(&failure))?)?;
                } else {
                    write_output(std::io::stderr().lock(), &views::error(&failure.message()))?;
                }
                Ok(ExitCode::from(failure.exit_code()))
            }
        };
    }
    match commands::run(cli.command, &cli.global).await {
        Ok(output) if json => {
            write_output(std::io::stdout().lock(), &json_line(&Reply::from_output(&output))?)?;
            Ok(ExitCode::from(output.exit_code()))
        }
        Ok(output) => {
            write_output(std::io::stdout().lock(), &output.text)?;
            if let Some(stderr) = output.stderr() {
                write_output(std::io::stderr().lock(), stderr)?;
            }
            if let Some(warning) = output.warning() {
                write_output(std::io::stderr().lock(), &format!("{WARNING_PREFIX}{warning}\n"))?;
            }
            Ok(ExitCode::from(output.exit_code()))
        }
        Err(failure) => {
            if json {
                write_output(std::io::stdout().lock(), &json_line(&Reply::failure(&failure))?)?;
            } else {
                if let Some((stdout, stderr)) = failure.git_output() {
                    write_output(std::io::stdout().lock(), stdout)?;
                    write_output(std::io::stderr().lock(), stderr)?;
                } else {
                    write_output(std::io::stderr().lock(), &views::error(&failure.message()))?;
                }
                if let Some(warning) = failure.warning() {
                    write_output(
                        std::io::stderr().lock(),
                        &format!("{WARNING_PREFIX}{warning}\n"),
                    )?;
                }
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
        let failure = Failure::from_clap(error)?;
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
    writer.write_all(output.as_bytes()).map_err(|error| {
        if error.kind() == std::io::ErrorKind::BrokenPipe {
            std::process::exit(SIGPIPE_EXIT_CODE);
        }
        Error::Repo { operation: OUTPUT_OPERATION, path: None, detail: error.to_string() }
    })
}
