use std::io::{self, Write};
use std::path::Path;
use std::process::{Child, ExitStatus};
use std::sync::mpsc;
use std::time::Instant;

pub fn publish(path: &Path, bytes: impl AsRef<[u8]>) {
    let mut pending = tempfile::NamedTempFile::new_in(path.parent().unwrap()).unwrap();
    pending.write_all(bytes.as_ref()).unwrap();
    pending.persist(path).unwrap();
}

pub fn wait_child_until(mut child: Child, deadline: Instant) -> ExitStatus {
    let pid = child.id() as libc::pid_t;
    let (sender, receiver) = mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let result = loop {
            match child.wait() {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                result => break result,
            }
        };
        let _ = sender.send(result);
    });
    match receiver.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        Ok(result) => result.unwrap(),
        Err(error) => {
            unsafe { libc::kill(-pid, libc::SIGKILL) };
            unsafe { libc::kill(pid, libc::SIGKILL) };
            panic!("child {pid} wait failed: {error}");
        }
    }
}
