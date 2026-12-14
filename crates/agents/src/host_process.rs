use rustix::process::{Pid, Signal, kill_process_group};
use shared_errors::{Error, Result};
use std::ffi::OsString;
use std::path::Path;
use std::process::Stdio;
use tokio::io::AsyncReadExt;
use tokio::process::{Child, Command};
use tokio::sync::mpsc;

const HOST_PROCESS_READ_BYTES: usize = 2_048;
const HOST_PROCESS_OUTPUT_UPDATES: usize = 8;
const HOST_PROCESS_NEW_GROUP: i32 = 0;

pub struct HostProcess {
    pub child: Child,
    pub output: mpsc::Receiver<Result<Vec<u8>>>,
}

pub fn start_bounded_host_process(
    program: &Path,
    arguments: &[&str],
    directory: &Path,
    environment: Vec<(OsString, OsString)>,
) -> Result<HostProcess> {
    start_bounded_host_process_with_output(program, arguments, directory, environment, true)
}

pub fn start_bounded_host_process_stdout(
    program: &Path,
    arguments: &[&str],
    directory: &Path,
    environment: Vec<(OsString, OsString)>,
) -> Result<HostProcess> {
    start_bounded_host_process_with_output(program, arguments, directory, environment, false)
}

fn start_bounded_host_process_with_output(
    program: &Path,
    arguments: &[&str],
    directory: &Path,
    environment: Vec<(OsString, OsString)>,
    include_stderr: bool,
) -> Result<HostProcess> {
    let mut command = Command::new(program);
    command
        .args(arguments)
        .current_dir(directory)
        .env_clear()
        .envs(environment)
        .process_group(HOST_PROCESS_NEW_GROUP);
    command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    let mut child = command.spawn().map_err(|_| Error::ModelProviderLoginUnavailable)?;
    let stdout = child.stdout.take().ok_or(Error::ModelProviderLoginFailed)?;
    let stderr = child.stderr.take().ok_or(Error::ModelProviderLoginFailed)?;
    let (sender, output) = mpsc::channel(HOST_PROCESS_OUTPUT_UPDATES);
    let readers: Vec<Box<dyn tokio::io::AsyncRead + Unpin + Send>> = if include_stderr {
        vec![Box::new(stdout), Box::new(stderr)]
    } else {
        tokio::spawn(async move {
            let mut stderr = stderr;
            if let Err(error) = tokio::io::copy(&mut stderr, &mut tokio::io::sink()).await {
                eprintln!("host process stderr drain failed: {error}");
            }
        });
        vec![Box::new(stdout)]
    };
    for mut reader in readers {
        let sender = sender.clone();
        tokio::spawn(async move {
            let mut buffer = [0_u8; HOST_PROCESS_READ_BYTES];
            loop {
                match reader.read(&mut buffer).await {
                    Ok(0) => break,
                    Ok(count) => {
                        if sender.send(Ok(buffer[..count].to_vec())).await.is_err() {
                            break;
                        }
                    }
                    Err(_) => {
                        if sender.send(Err(Error::ModelProviderLoginFailed)).await.is_err() {
                            break;
                        }
                        break;
                    }
                }
            }
        });
    }
    drop(sender);
    Ok(HostProcess { child, output })
}

pub async fn kill_host_process_group(child: &mut Child) -> Result<()> {
    if let Some(raw) = child.id() {
        let group = i32::try_from(raw)
            .ok()
            .and_then(Pid::from_raw)
            .ok_or(Error::ModelProviderLoginFailed)?;
        match kill_process_group(group, Signal::KILL) {
            Ok(()) | Err(rustix::io::Errno::SRCH) => {}
            Err(_) => return Err(Error::ModelProviderLoginFailed),
        }
    }
    child.kill().await.map_err(|_| Error::ModelProviderLoginFailed)
}
