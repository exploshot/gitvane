use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::num::NonZeroU16;
use std::os::fd::OwnedFd;
use std::os::unix::fs::FileExt;
use std::os::unix::net::UnixStream;
use std::process::{Child, Command, ExitStatus};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use rustix::fs::{MemfdFlags, memfd_create};
use webview_wire::{
    AppToHelper, FRAME_MEMORY_BYTES, FrameDescriptor, HelperToApp, PROTOCOL_VERSION, PageRoute,
    PageScript, PageSize, SCALE_UNIT, decode, encode,
};

pub const PATIENCE: Duration = Duration::from_secs(60);
const POLL: Duration = Duration::from_millis(20);

pub fn size(width: u32, height: u32) -> PageSize {
    PageSize::checked(width, height, SCALE_UNIT).expect("page size")
}

pub fn frame_memory(length: u64) -> File {
    let memory = memfd_create("webview-frames", MemfdFlags::CLOEXEC).expect("memfd");
    let memory = File::from(memory);
    memory.set_len(length).expect("memfd size");
    memory
}

pub struct Helper {
    process: Child,
    stream: UnixStream,
    memory: File,
    pending: Vec<u8>,
}

impl Helper {
    pub fn start(memory_bytes: u64, variables: &[(&str, &str)]) -> Self {
        let (stream, theirs) = UnixStream::pair().expect("socket pair");
        let memory = frame_memory(memory_bytes);
        let binary = std::env::var_os("GITVANE_WEBVIEW_HELPER")
            .unwrap_or_else(|| env!("CARGO_BIN_EXE_gitvane-webview").into());
        let process = Command::new(binary)
            .envs(variables.iter().copied())
            .stdin(OwnedFd::from(theirs))
            .stdout(memory.try_clone().expect("second memfd handle"))
            .spawn()
            .expect("the helper starts");
        Self { process, stream, memory, pending: Vec::new() }
    }

    pub fn open(port: u16, route: &str, page: PageSize, variables: &[(&str, &str)]) -> Self {
        Self::open_with(port, route, page, variables, None)
    }

    pub(crate) fn open_with(
        port: u16,
        route: &str,
        page: PageSize,
        variables: &[(&str, &str)],
        script: Option<PageScript>,
    ) -> Self {
        let mut helper = Self::start(FRAME_MEMORY_BYTES, variables);
        helper.send(&AppToHelper::Hello { version: PROTOCOL_VERSION });
        helper.send(&AppToHelper::Open {
            port: NonZeroU16::new(port).expect("port"),
            route: PageRoute::try_from(route.to_owned()).expect("route"),
            size: page,
            script,
        });
        assert_eq!(
            helper.next(Instant::now() + PATIENCE),
            Some(HelperToApp::Hello { version: PROTOCOL_VERSION })
        );
        helper
    }

    pub fn id(&self) -> u32 {
        self.process.id()
    }

    pub fn send(&mut self, message: &AppToHelper) {
        self.send_bytes(&encode(message).expect("encode"));
    }

    pub fn send_bytes(&mut self, bytes: &[u8]) {
        self.stream.write_all(bytes).expect("write to the helper");
    }

    pub fn next(&mut self, deadline: Instant) -> Option<HelperToApp> {
        loop {
            if let Some(message) = decode(&mut self.pending).expect("a valid message") {
                return Some(message);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            self.stream.set_read_timeout(Some(left)).expect("read timeout");
            let mut chunk = [0; 4096];
            match self.stream.read(&mut chunk) {
                Ok(0) => return None,
                Ok(length) => self.pending.extend_from_slice(&chunk[..length]),
                Err(error) if error.kind() == ErrorKind::WouldBlock => return None,
                Err(error) if error.kind() == ErrorKind::ConnectionReset => return None,
                Err(error) => panic!("reading from the helper: {error}"),
            }
        }
    }

    pub fn pixel(&self, frame: &FrameDescriptor, x: u32, y: u32) -> [u8; 4] {
        let mut pixel = [0; 4];
        let offset = u64::from(y) * u64::from(frame.stride()) + u64::from(x) * 4;
        self.memory.read_exact_at(&mut pixel, frame.slot().offset() + offset).expect("pixel");
        pixel
    }

    pub fn leave(&self) {
        self.stream.shutdown(std::net::Shutdown::Both).expect("close the channel");
    }

    pub fn ended(&mut self) -> ExitStatus {
        let deadline = Instant::now() + PATIENCE;
        loop {
            if let Some(status) = self.process.try_wait().expect("helper status") {
                return status;
            }
            assert!(Instant::now() < deadline, "the helper is still running");
            thread::sleep(POLL);
        }
    }
}

impl Drop for Helper {
    fn drop(&mut self) {
        self.process.kill().expect("stop the helper");
        self.process.wait().expect("reap the helper");
    }
}

#[derive(Clone)]
pub struct Site {
    pub port: u16,
    requests: Arc<Mutex<Vec<String>>>,
}

impl Site {
    pub fn listen() -> (Self, TcpListener) {
        let listener = TcpListener::bind("127.0.0.1:0").expect("listen");
        let port = listener.local_addr().expect("address").port();
        (Self { port, requests: Arc::default() }, listener)
    }

    pub fn serve(&self, listener: TcpListener, answers: BTreeMap<&'static str, String>) {
        let answers = Arc::new(answers);
        let site = self.clone();
        thread::spawn(move || {
            for stream in listener.incoming() {
                let (site, answers) = (site.clone(), Arc::clone(&answers));
                thread::spawn(move || site.answer(stream.expect("a connection"), &answers));
            }
        });
    }

    fn answer(&self, mut stream: TcpStream, answers: &BTreeMap<&'static str, String>) {
        let mut head = Vec::new();
        for line in BufReader::new(&stream).lines() {
            match line {
                Ok(line) if !line.is_empty() => head.push(line),
                _ => break,
            }
        }
        let request = head.join("\n");
        let path = request.split(' ').nth(1).map(str::to_owned);
        self.requests.lock().expect("requests").push(request);
        let missing = "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        let answer = path.and_then(|path| answers.get(path.as_str()).cloned());
        stream.write_all(answer.as_deref().unwrap_or(missing).as_bytes()).ok();
    }

    pub fn requests(&self) -> Vec<String> {
        self.requests.lock().expect("requests").clone()
    }

    pub fn asked_for(&self, path: &str) -> bool {
        self.requests().iter().any(|request| request.starts_with(&format!("GET {path} ")))
    }
}

pub fn answer(headers: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n{body}",
        body.len()
    )
}

pub fn html(body: &str) -> String {
    answer("Content-Type: text/html\r\n", body)
}
