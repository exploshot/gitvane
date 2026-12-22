use super::*;
use shared_types::microvm::GuestExit;
use std::os::unix::process::ExitStatusExt;
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStdout, Command};

pub struct ProcessBackend;

struct ProcessSession {
    worktree: PathBuf,
    child: Option<Child>,
    output: Option<BufReader<ChildStdout>>,
    buffer: Vec<u8>,
    sequence: u64,
    termination_grace: Duration,
}

fn io(error: std::io::Error) -> Error {
    Error::Ipc { detail: error.to_string() }
}

impl ContainedWorkerBackend for ProcessBackend {
    fn preflight(&self, _task: &GuestTask) -> WorkerResult<()> {
        Ok(())
    }

    fn session_id(&self) -> Result<MicroVmSessionId, Error> {
        Ok(fake_vm_id())
    }

    fn start(
        &self,
        _id: MicroVmSessionId,
        launch: agents::ContainedVmLaunch,
    ) -> ContainedFuture<'_, Box<dyn ContainedWorkerSession>> {
        let session = ProcessSession {
            worktree: launch.worktree().to_owned(),
            child: None,
            output: None,
            buffer: Vec::new(),
            sequence: 0,
            termination_grace: Duration::ZERO,
        };
        Box::pin(async move { Ok(Box::new(session) as Box<dyn ContainedWorkerSession>) })
    }

    fn stop_start(&self, _id: MicroVmSessionId) -> ContainedFuture<'_, TeardownReport> {
        Box::pin(async { Ok(clean_vm_report()) })
    }

    fn force_stop(&self, _id: &MicroVmSessionId) -> Result<(), Error> {
        Ok(())
    }
}

impl ProcessSession {
    fn signal(&self, signal: rustix::process::Signal) -> Result<(), Error> {
        if let Some(pid) = self.child.as_ref().and_then(Child::id) {
            let pid = rustix::process::Pid::from_raw(i32::try_from(pid).expect("child PID"))
                .expect("nonzero child PID");
            match rustix::process::kill_process_group(pid, signal) {
                Ok(()) | Err(rustix::io::Errno::SRCH) => {}
                Err(error) => return Err(io(error.into())),
            }
        }
        Ok(())
    }
}

impl Drop for ProcessSession {
    fn drop(&mut self) {
        let _ = self.signal(rustix::process::Signal::KILL);
    }
}

impl ContainedWorkerSession for ProcessSession {
    fn session_id(&self) -> MicroVmSessionId {
        fake_vm_id()
    }

    fn acknowledge(&mut self, task: &GuestTask) -> ContainedFuture<'_, ()> {
        self.termination_grace = task.limits().termination_grace;
        let profile = task.profile();
        let spawned = Command::new(profile.executable())
            .args(profile.arguments())
            .env_clear()
            .envs(profile.environment().iter().cloned())
            .current_dir(&self.worktree)
            .process_group(0)
            .kill_on_drop(true)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        let input = task.input().map(|input| input.as_str().as_bytes().to_vec());
        Box::pin(async move {
            let mut child = spawned.map_err(io)?;
            self.output = Some(BufReader::new(child.stdout.take().expect("piped stdout")));
            let mut stdin = child.stdin.take().expect("piped stdin");
            self.child = Some(child);
            if let Some(input) = input {
                stdin.write_all(&input).await.map_err(io)?;
            }
            stdin.shutdown().await.map_err(io)?;
            Ok(())
        })
    }

    fn next_event(&mut self) -> ContainedFuture<'_, Option<SessionEvent>> {
        Box::pin(async move {
            let read = self
                .output
                .as_mut()
                .expect("acknowledged session")
                .read_until(b'\n', &mut self.buffer)
                .await
                .map_err(io)?;
            if read > 0 {
                self.sequence += 1;
                return Ok(Some(SessionEvent::Stdout {
                    sequence: self.sequence,
                    bytes: EventBytes::try_from(std::mem::take(&mut self.buffer))?,
                }));
            }
            let status = self.child.as_mut().expect("running child").wait().await.map_err(io)?;
            self.sequence += 1;
            let outcome = match status.code() {
                Some(code) => GuestExit::Code { code },
                None => GuestExit::Signal { signal: status.signal().expect("signal exit") },
            };
            Ok(Some(SessionEvent::Exited { sequence: self.sequence, outcome }))
        })
    }

    fn stop(&mut self) -> ContainedFuture<'_, TeardownReport> {
        Box::pin(async move {
            self.signal(rustix::process::Signal::TERM)?;
            if let Some(child) = self.child.as_mut() {
                match timeout(self.termination_grace, child.wait()).await {
                    Ok(status) => {
                        status.map_err(io)?;
                    }
                    Err(_) => {
                        self.signal(rustix::process::Signal::KILL)?;
                        self.child.as_mut().expect("running child").wait().await.map_err(io)?;
                    }
                }
            }
            Ok(clean_vm_report())
        })
    }
}
