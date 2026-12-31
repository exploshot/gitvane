use std::io::{Read, Write};
use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

pub const DEADLINE: Duration = Duration::from_secs(15);
const REAP_DEADLINE: Duration = Duration::from_secs(3);
pub const OUTPUT_LIMIT: u64 = 4097;
pub const POLL: Duration = Duration::from_millis(10);

pub struct Running(pub Child);
impl Drop for Running {
    fn drop(&mut self) {
        if matches!(self.0.try_wait(), Ok(Some(_))) {
            return;
        }
        let _ = self.0.kill();
        let end = Instant::now() + REAP_DEADLINE;
        while Instant::now() < end {
            if matches!(self.0.try_wait(), Ok(Some(_))) {
                return;
            }
            std::thread::sleep(POLL);
        }
    }
}
pub fn spawn(binary: &Path, arguments: &[&str]) -> Running {
    Running(
        Command::new(binary)
            .args(arguments)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    )
}
pub fn finish(mut child: Running) -> Output {
    let stdout = child.0.stdout.take().unwrap();
    let stderr = child.0.stderr.take().unwrap();
    let readers = [
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            stdout.take(OUTPUT_LIMIT).read_to_end(&mut bytes).unwrap();
            bytes
        }),
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            stderr.take(OUTPUT_LIMIT).read_to_end(&mut bytes).unwrap();
            bytes
        }),
    ];
    let deadline = Instant::now() + DEADLINE;
    let status = loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            break status;
        }
        assert!(Instant::now() < deadline, "preparation child failed to exit");
        std::thread::sleep(POLL);
    };
    for reader in &readers {
        while !reader.is_finished() {
            assert!(Instant::now() < deadline, "preparation output pipe failed to drain");
            std::thread::sleep(POLL);
        }
    }
    let [stdout, stderr] = readers.map(|reader| reader.join().unwrap());
    assert!(stdout.len() < OUTPUT_LIMIT as usize);
    assert!(stderr.len() < OUTPUT_LIMIT as usize);
    Output { status, stdout, stderr }
}
pub fn invoke(binary: &Path, arguments: &[&str], frame: &[u8]) -> Output {
    let mut child = spawn(binary, arguments);
    let mut input = child.0.stdin.take().unwrap();
    if !frame.is_empty() {
        let _ = input.write_all(frame);
    }
    drop(input);
    finish(child)
}
