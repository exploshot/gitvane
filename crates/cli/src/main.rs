use clap::CommandFactory;
use clap::{Parser, error::ErrorKind};
use gitvane_cli::reply::{EXIT_INTERNAL, EXIT_INVALID_INPUT, Failure, Output, Reply};
use gitvane_cli::{
    Cli, commands, copy, help, interrupted, json_requested, language,
    output::{CLOSED_OUTPUT_EXIT_CODE, write_error, write_output},
    views,
};
use providers::git_config_credentials::GitConfigCredentials;
use shared_errors::Error;
use std::{io::IsTerminal, process::ExitCode, sync::Arc};
use texts::Language;
use workspace_runtime::interrupt::{Signals, wait_if_ending};

const VERSION_FLAG: &str = "--version";
const ERROR_PREFIX: &str = "Error: ";

fn main() -> ExitCode {
    agents::run_host_relay_helper();
    gitvane_core::model_providers::model_login_browser_helper();
    if let Err(error) = unsafe { git_engine::network_timeouts::configure_network_timeouts() } {
        return report_internal(&error);
    }
    if let Err(error) = git_engine::configure_promisor_credentials(Arc::new(GitConfigCredentials)) {
        return report_internal(&error);
    }
    run_with_runtime()
}

#[tokio::main]
async fn run_with_runtime() -> ExitCode {
    let prepared = prepare();
    let mut startup = match gitvane_cli::oauth_session::startup_channel() {
        Ok(channel) => channel,
        Err(error) => return report_internal(&error),
    };
    let result = match prepared {
        Ok((executable, _release)) => execute(executable, &mut startup).await,
        Err(error) => Err(error),
    };
    if let Err(error) = gitvane_cli::oauth_session::signal_startup(
        &mut startup,
        result.as_ref().map(|_| ()).map_err(Clone::clone),
    ) {
        return report_internal(&error);
    }
    match result {
        Ok(code) => code,
        Err(Error::CliOutputClosed) => ExitCode::from(CLOSED_OUTPUT_EXIT_CODE),
        Err(error) => report_internal(&error),
    }
}

fn report_interrupted(json: bool) -> bool {
    if !interrupted::take_answer() {
        return false;
    }
    let Some(reach) = interrupted::reached() else {
        return true;
    };
    let written = if json {
        json_line(&Reply::interrupted(reach))
            .and_then(|line| write_output(std::io::stdout().lock(), line))
    } else {
        write_error(std::io::stderr().lock(), format!("{}\n", reach.message))
    };
    if let Err(error) = written {
        eprintln!("{ERROR_PREFIX}{error:?}");
    }
    true
}

fn report_internal(error: &Error) -> ExitCode {
    let arguments: Vec<_> = std::env::args_os().collect();
    let json = json_requested(&arguments);
    let report = if json {
        json_line(&Reply::failure(&Failure::from(error.clone())))
    } else {
        Ok(format!("{ERROR_PREFIX}{error:?}\n"))
    };
    let written = report.and_then(|text| {
        if json {
            write_output(std::io::stdout().lock(), text)
        } else {
            write_error(std::io::stderr().lock(), text)
        }
    });
    match written {
        Ok(()) => ExitCode::from(EXIT_INTERNAL),
        Err(Error::CliOutputClosed) => ExitCode::from(CLOSED_OUTPUT_EXIT_CODE),
        Err(_) => ExitCode::from(EXIT_INTERNAL),
    }
}

fn prepare() -> Result<(std::path::PathBuf, Option<gitvane_cli::release_lease::ReleaseLease>), Error>
{
    let executable = gitvane_cli::release_lease::running_executable()?;
    gitvane_cli::release_lease::launch_current(&executable)?;
    let _release = if std::env::args_os().skip(1).eq([VERSION_FLAG]) {
        None
    } else {
        gitvane_cli::release_lease::hold_release(&executable)?
    };
    gitvane_cli::release_lease::close_launcher_lease(&executable, &_release)?;
    Ok((executable, _release))
}

async fn execute(
    executable: std::path::PathBuf,
    startup: &mut Option<std::fs::File>,
) -> Result<ExitCode, Error> {
    gitvane_core::feedback_log::initialize_deferred()?;
    git_engine::structural_helper::configure_helper_executable(executable)?;
    gitvane_cli::lfs_checkout::install()?;
    run(startup).await
}

async fn run(startup: &mut Option<std::fs::File>) -> Result<ExitCode, Error> {
    let mut arguments: Vec<_> = std::env::args_os().collect();
    gitvane_cli::expand_log_count(&mut arguments);
    if gitvane_cli::oauth_session::is_service_argument(&arguments) {
        gitvane_cli::oauth_session::serve(startup).await?;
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
        allow_path_inspection,
    } = &cli.command
    {
        gitvane_cli::mcp::serve(
            &cli.global,
            *authorize_conflict_operations,
            *authorize_retention_set,
            *allow_path_inspection,
        )
        .await?;
        return Ok(ExitCode::SUCCESS);
    }
    gitvane_cli::data_dir::enable_legacy_notice();
    cli.global.interactive_credentials =
        std::io::stdin().is_terminal() && std::io::stderr().is_terminal();
    let json = cli.global.json;
    if !json {
        texts::set_language(language_for_people()?);
    }
    if let commands::Command::Clone {
        command: commands::clone::CloneCommand::Local { url, destination, yes, depth },
    } = &cli.command
        && !commands::clone::controller_configured(&cli.global)
    {
        let cloning = commands::clone::run_foreground_local(
            url.clone(),
            destination.clone(),
            *yes,
            *depth,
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
        );
        let result = gitvane_cli::lfs_checkout::naming_left_files(cloning).await;
        return match result {
            Ok(output) => {
                write_terminal_output(json, &output)?;
                Ok(ExitCode::from(output.exit_code()))
            }
            Err(Failure::Local(Error::CliOutputClosed)) => Err(Error::CliOutputClosed),
            Err(failure) => {
                write_failure(json, &failure)?;
                Ok(ExitCode::from(failure.exit_code()))
            }
        };
    }
    if let commands::Command::Preview {
        command: commands::preview::PreviewCommand::Start { identity },
    } = &cli.command
    {
        let result = commands::preview::run_foreground_start(identity, &cli.global, |output| {
            write_terminal_output(json, &output)?;
            Ok(())
        })
        .await;
        write_left_files()?;
        return match result {
            Ok(code) => Ok(ExitCode::from(code)),
            Err(failure) => {
                write_failure(json, &failure)?;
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
                write_terminal_output(json, &output)?;
                Ok(())
            },
        )
        .await;
        write_left_files()?;
        return match result {
            Ok(code) => Ok(ExitCode::from(code)),
            Err(failure) => {
                write_failure(json, &failure)?;
                Ok(ExitCode::from(failure.exit_code()))
            }
        };
    }
    if matches!(
        &cli.command,
        commands::Command::Log {
            args: commands::log::LogArgs {
                limit: None,
                cursor: None,
                follow: None,
                path: None,
                paths,
                pickaxe_string: None,
                pickaxe_regex: None,
                patch: false,
                ..
            },
        } if paths.is_empty()
    ) && commands::lore::repository(&cli.global).is_none()
    {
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
                write_failure(json, &failure)?;
                Ok(ExitCode::from(failure.exit_code()))
            }
        };
    }
    if !commands::handles_signals(&cli.command) {
        tokio::spawn(Signals::listen()?.exit_unless_completed(move || report_interrupted(json)));
    }
    let outcome = commands::run(cli.command, &cli.global).await;
    wait_if_ending().await;
    if !interrupted::take_answer() {
        std::future::pending::<()>().await;
    }
    match outcome {
        Ok(output) if json => {
            write_output(std::io::stdout().lock(), &json_line(&Reply::from_output(&output))?)?;
            Ok(ExitCode::from(output.exit_code()))
        }
        Ok(output) => {
            let safe = gitvane_cli::output::terminal_safe(&output.text);
            let text = if output.raw_text { &output.text } else { &safe };
            write_output(std::io::stdout().lock(), text)?;
            if let Some(stderr) = output.stderr() {
                write_error(std::io::stderr().lock(), gitvane_cli::output::terminal_safe(stderr))?;
            }
            write_warning(output.warning())?;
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
                    write_error(
                        std::io::stderr().lock(),
                        views::error(failure.code(), failure.class(), &failure.message()),
                    )?;
                }
                if let Some(warning) = failure.warning() {
                    write_warning(Some(warning))?;
                }
            }
            Ok(ExitCode::from(failure.exit_code()))
        }
    }
}

fn usage(arguments: &[std::ffi::OsString], error: &clap::Error) -> Result<ExitCode, Error> {
    if error.kind() == ErrorKind::DisplayVersion {
        write_output(std::io::stdout().lock(), error.to_string())?;
        return Ok(ExitCode::SUCCESS);
    }
    if error.kind() == ErrorKind::DisplayHelp {
        write_output(std::io::stdout().lock(), help_text(arguments, error)?)?;
        return Ok(ExitCode::SUCCESS);
    }
    if json_requested(arguments) {
        let failure = Failure::from_clap(error)?;
        write_output(std::io::stdout().lock(), &json_line(&Reply::failure(&failure))?)?;
    } else {
        write_error(std::io::stderr().lock(), help_text(arguments, error)?)?;
    }
    Ok(ExitCode::from(EXIT_INVALID_INPUT))
}

fn language_for_people() -> Result<Language, Error> {
    match language::chosen_language() {
        Ok(language) => Ok(language),
        Err(error) => {
            write_warning(Some(&error.to_string()))?;
            Ok(language::system_language())
        }
    }
}

fn help_text(arguments: &[std::ffi::OsString], error: &clap::Error) -> Result<String, Error> {
    let shows_help = matches!(
        error.kind(),
        ErrorKind::DisplayHelp | ErrorKind::DisplayHelpOnMissingArgumentOrSubcommand
    );
    if json_requested(arguments) || language_for_people()? != Language::German {
        return Ok(error.to_string());
    }
    texts::set_language(Language::German);
    if !shows_help {
        return Ok(help::refusal(&error.to_string()));
    }
    let command = help::translated(Cli::command(), "", &help::german_texts()?);
    match command.try_get_matches_from(arguments) {
        Err(translated) => Ok(help::framed(&translated.to_string())),
        Ok(_) => Ok(error.to_string()),
    }
}

fn write_failure(json: bool, failure: &Failure) -> Result<(), Error> {
    if json {
        write_output(std::io::stdout().lock(), &json_line(&Reply::failure(failure))?)
    } else {
        write_error(
            std::io::stderr().lock(),
            views::error(failure.code(), failure.class(), &failure.message()),
        )
    }
}

fn write_terminal_output(json: bool, output: &Output) -> Result<(), Error> {
    if json {
        write_output(std::io::stdout().lock(), &json_line(&Reply::from_output(output))?)
    } else {
        write_output(std::io::stdout().lock(), gitvane_cli::output::terminal_safe(&output.text))?;
        write_warning(output.warning())
    }
}

fn write_left_files() -> Result<(), Error> {
    write_warning(gitvane_cli::lfs_checkout::take_left_files().as_deref())
}

fn write_warning(warning: Option<&str>) -> Result<(), Error> {
    match warning {
        Some(warning) => write_error(
            std::io::stderr().lock(),
            format!("{} {}\n", copy::WARNING_PREFIX, gitvane_cli::output::terminal_safe(warning)),
        ),
        None => Ok(()),
    }
}

fn json_line(reply: &Reply) -> Result<String, Error> {
    Ok(format!("{}\n", reply.to_json()?))
}
