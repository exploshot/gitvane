use clap::{Parser, error::ErrorKind};
use gitvane_cli::reply::{EXIT_INVALID_INPUT, Failure, Reply};
use gitvane_cli::{
    Cli, commands,
    output::{CLOSED_OUTPUT_EXIT_CODE, write_error, write_output},
    views,
};
use shared_errors::Error;
use std::{io::IsTerminal, process::ExitCode};

const JSON_FLAG: &str = "--json";
const WARNING_PREFIX: &str = "warning: ";

#[tokio::main]
async fn main() -> Result<ExitCode, Error> {
    let executable = gitvane_cli::release_lease::running_executable()?;
    gitvane_cli::release_lease::launch_current(&executable)?;
    let _release = gitvane_cli::release_lease::hold_release(&executable)?;
    gitvane_cli::release_lease::close_launcher_lease(&executable, &_release)?;
    gitvane_core::feedback_log::initialize_deferred()?;
    git_engine::structural_helper::configure_helper_executable(executable)?;
    match run().await {
        Err(Error::CliOutputClosed) => Ok(ExitCode::from(CLOSED_OUTPUT_EXIT_CODE)),
        result => result,
    }
}

async fn run() -> Result<ExitCode, Error> {
    let arguments: Vec<_> = std::env::args_os().collect();
    if gitvane_cli::oauth_session::is_service_argument(&arguments) {
        gitvane_cli::oauth_session::serve().await?;
        return Ok(ExitCode::SUCCESS);
    }
    let mut cli = match Cli::try_parse_from(&arguments) {
        Ok(cli) => cli,
        Err(error) => return usage(&arguments, &error),
    };
    cli.preserve_diff_path_separator(&arguments);
    if let commands::Command::Mcp {
        authorize_conflict_operations,
        authorize_retention_set,
        allow_network,
        allow_path_inspection,
    } = &cli.command
    {
        gitvane_cli::mcp::serve(
            &cli.global,
            *authorize_conflict_operations,
            *authorize_retention_set,
            *allow_network,
            *allow_path_inspection,
        )
        .await?;
        return Ok(ExitCode::SUCCESS);
    }
    cli.global.interactive_credentials =
        std::io::stdin().is_terminal() && std::io::stderr().is_terminal();
    let json = cli.global.json;
    let data_dir = match gitvane_cli::data_dir::app_data_dir() {
        Ok(data_dir) => data_dir,
        Err(error) => {
            let failure = Failure::Local(error);
            if json {
                write_output(std::io::stdout().lock(), &json_line(&Reply::failure(&failure))?)?;
            } else {
                write_error(std::io::stderr().lock(), views::error(&failure.message()))?;
            }
            return Ok(ExitCode::from(failure.exit_code()));
        }
    };
    gitvane_cli::legacy_state::announce(&data_dir)?;
    if let commands::Command::Clone {
        command: commands::clone::CloneCommand::Local { url, destination, yes },
    } = &cli.command
        && !commands::clone::controller_configured(&cli.global)
    {
        let result = commands::clone::run_foreground_local(
            url.clone(),
            destination.clone(),
            *yes,
            |output| {
                if json {
                    write_output(
                        std::io::stdout().lock(),
                        &json_line(&Reply::from_output(output))?,
                    )?;
                } else if output.command == commands::clone::PROGRESS_COMMAND {
                    write_error(
                        std::io::stderr().lock(),
                        gitvane_cli::output::terminal_safe(&output.text),
                    )?;
                } else {
                    write_output(
                        std::io::stdout().lock(),
                        gitvane_cli::output::terminal_safe(&output.text),
                    )?;
                }
                Ok(())
            },
        )
        .await;
        return match result {
            Ok(output) => {
                if json {
                    write_output(
                        std::io::stdout().lock(),
                        &json_line(&Reply::from_output(&output))?,
                    )?;
                } else {
                    write_output(
                        std::io::stdout().lock(),
                        gitvane_cli::output::terminal_safe(&output.text),
                    )?;
                }
                Ok(ExitCode::from(output.exit_code()))
            }
            Err(Failure::Local(Error::CliOutputClosed)) => Err(Error::CliOutputClosed),
            Err(failure) => {
                if json {
                    write_output(std::io::stdout().lock(), &json_line(&Reply::failure(&failure))?)?;
                } else {
                    write_error(std::io::stderr().lock(), views::error(&failure.message()))?;
                }
                Ok(ExitCode::from(failure.exit_code()))
            }
        };
    }
    if let commands::Command::Preview {
        command: commands::preview::PreviewCommand::Start { identity },
    } = &cli.command
    {
        let result = commands::preview::run_foreground_start(identity, &cli.global, |output| {
            if json {
                write_output(std::io::stdout().lock(), &json_line(&Reply::from_output(&output))?)?;
            } else {
                write_output(
                    std::io::stdout().lock(),
                    gitvane_cli::output::terminal_safe(&output.text),
                )?;
            }
            Ok(())
        })
        .await;
        return match result {
            Ok(code) => Ok(ExitCode::from(code)),
            Err(failure) => {
                if json {
                    write_output(std::io::stdout().lock(), &json_line(&Reply::failure(&failure))?)?;
                } else {
                    write_error(std::io::stderr().lock(), views::error(&failure.message()))?;
                }
                Ok(ExitCode::from(failure.exit_code()))
            }
        };
    }
    if let commands::Command::Preview {
        command: commands::preview::PreviewCommand::Compare { pull_request_id, side },
    } = &cli.command
    {
        let result = commands::preview::run_foreground_compare(
            &cli.global,
            pull_request_id,
            *side,
            |output| {
                if json {
                    write_output(
                        std::io::stdout().lock(),
                        &json_line(&Reply::from_output(&output))?,
                    )?;
                } else {
                    write_output(
                        std::io::stdout().lock(),
                        gitvane_cli::output::terminal_safe(&output.text),
                    )?;
                }
                Ok(())
            },
        )
        .await;
        return match result {
            Ok(code) => Ok(ExitCode::from(code)),
            Err(failure) => {
                if json {
                    write_output(std::io::stdout().lock(), &json_line(&Reply::failure(&failure))?)?;
                } else {
                    write_error(std::io::stderr().lock(), views::error(&failure.message()))?;
                }
                Ok(ExitCode::from(failure.exit_code()))
            }
        };
    }
    if matches!(
        &cli.command,
        commands::Command::Log {
            limit: None,
            cursor: None,
            follow: None,
            path: None,
            paths,
            pickaxe_string: None,
            pickaxe_regex: None,
            ..
        } if paths.is_empty()
    ) {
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
            Err(Failure::Local(Error::CliOutputClosed)) => Err(Error::CliOutputClosed),
            Err(failure) => {
                if json {
                    write_output(std::io::stdout().lock(), &json_line(&Reply::failure(&failure))?)?;
                } else {
                    write_error(std::io::stderr().lock(), views::error(&failure.message()))?;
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
            write_output(
                std::io::stdout().lock(),
                gitvane_cli::output::terminal_safe(&output.text),
            )?;
            if let Some(stderr) = output.stderr() {
                write_error(std::io::stderr().lock(), gitvane_cli::output::terminal_safe(stderr))?;
            }
            if let Some(warning) = output.warning() {
                write_error(
                    std::io::stderr().lock(),
                    format!("{WARNING_PREFIX}{}\n", gitvane_cli::output::terminal_safe(warning)),
                )?;
            }
            Ok(ExitCode::from(output.exit_code()))
        }
        Err(Failure::Local(Error::CliOutputClosed)) => Err(Error::CliOutputClosed),
        Err(failure) => {
            if json {
                write_output(std::io::stdout().lock(), &json_line(&Reply::failure(&failure))?)?;
            } else {
                if let Some((stdout, stderr)) = failure.git_output() {
                    write_output(
                        std::io::stdout().lock(),
                        gitvane_cli::output::terminal_safe(stdout),
                    )?;
                    write_error(
                        std::io::stderr().lock(),
                        gitvane_cli::output::terminal_safe(stderr),
                    )?;
                } else {
                    write_error(std::io::stderr().lock(), views::error(&failure.message()))?;
                }
                if let Some(warning) = failure.warning() {
                    write_error(
                        std::io::stderr().lock(),
                        format!(
                            "{WARNING_PREFIX}{}\n",
                            gitvane_cli::output::terminal_safe(warning)
                        ),
                    )?;
                }
            }
            Ok(ExitCode::from(failure.exit_code()))
        }
    }
}

fn usage(arguments: &[std::ffi::OsString], error: &clap::Error) -> Result<ExitCode, Error> {
    if matches!(error.kind(), ErrorKind::DisplayHelp | ErrorKind::DisplayVersion) {
        write_output(std::io::stdout().lock(), error.to_string())?;
        return Ok(ExitCode::SUCCESS);
    }
    if arguments.iter().any(|argument| argument == JSON_FLAG) {
        let failure = Failure::from_clap(error)?;
        write_output(std::io::stdout().lock(), &json_line(&Reply::failure(&failure))?)?;
    } else {
        write_error(std::io::stderr().lock(), error.to_string())?;
    }
    Ok(ExitCode::from(EXIT_INVALID_INPUT))
}

fn json_line(reply: &Reply) -> Result<String, Error> {
    Ok(format!("{}\n", reply.to_json()?))
}
