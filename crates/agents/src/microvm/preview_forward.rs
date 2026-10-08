use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use shared_errors::{Error, MicroVmRefusal, MicroVmStage, Result};

use super::backend::{BackendHandle, PREVIEW_PORT, VmStream};

const MAX_CONNECTIONS: usize = 16;
const MAX_TRANSFER_BYTES: usize = 8 * 1024 * 1024;
const TRANSFER_BUFFER_BYTES: usize = 16 * 1024;
const CONNECTION_TIMEOUT: Duration = Duration::from_secs(5);
const PROBE_TIMEOUT: Duration = Duration::from_secs(1);
const PROBE_DEADLINE: Duration = Duration::from_secs(15);
const PROBE_INTERVAL: Duration = Duration::from_millis(150);
const ACCEPT_INTERVAL: Duration = Duration::from_millis(20);
const MAX_STATUS_LINE_BYTES: u64 = 128;
const HTTP_STATUS_DIGITS: usize = 3;
const OS_ASSIGNED_PORT: u16 = 0;
const MAX_PROBES: usize = 64;

fn failure() -> Error {
    Error::MicroVmRefused {
        stage: MicroVmStage::Stream,
        reason: MicroVmRefusal::InvalidGuestProtocol,
    }
}

pub struct PreviewForwarder {
    address: SocketAddrV4,
    stopping: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl PreviewForwarder {
    pub fn start(backend: Arc<BackendHandle>, guest_port: u16) -> Result<Self> {
        if guest_port == 0 {
            return Err(failure());
        }
        let listener = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, OS_ASSIGNED_PORT))
            .map_err(|_| failure())?;
        let address = match listener.local_addr().map_err(|_| failure())? {
            std::net::SocketAddr::V4(address) if *address.ip() == Ipv4Addr::LOCALHOST => address,
            _ => return Err(failure()),
        };
        listener.set_nonblocking(true).map_err(|_| failure())?;
        let stopping = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stopping);
        let thread = thread::Builder::new()
            .name("gitvane-preview-forward".to_owned())
            .spawn(move || {
                let active = Arc::new(AtomicUsize::new(0));
                while !thread_stop.load(Ordering::Acquire) {
                    match listener.accept() {
                        Ok((client, _)) if active.load(Ordering::Acquire) < MAX_CONNECTIONS => {
                            active.fetch_add(1, Ordering::AcqRel);
                            let active_connection = Arc::clone(&active);
                            let connection_backend = Arc::clone(&backend);
                            let connection_stop = Arc::clone(&thread_stop);
                            if thread::Builder::new()
                                .name("gitvane-preview-connection".to_owned())
                                .spawn(move || {
                                    if !connection_stop.load(Ordering::Acquire) {
                                        let _ = forward(client, &connection_backend, guest_port);
                                    }
                                    active_connection.fetch_sub(1, Ordering::AcqRel);
                                })
                                .is_err()
                            {
                                active.fetch_sub(1, Ordering::AcqRel);
                            }
                        }
                        Ok(_) => {}
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(ACCEPT_INTERVAL);
                        }
                        Err(_) => break,
                    }
                }
            })
            .map_err(|_| failure())?;
        Ok(Self { address, stopping, thread: Some(thread) })
    }

    pub fn endpoint(&self) -> String {
        format!("http://{}", self.address)
    }

    pub fn probe(&self, route: &str) -> Result<()> {
        if !route.starts_with('/') || route.contains('\r') || route.contains('\n') {
            return Err(failure());
        }
        let deadline = Instant::now() + PROBE_DEADLINE;
        for _ in 0..MAX_PROBES {
            if self.probe_once(route).is_ok() {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err(failure());
            }
            thread::sleep(PROBE_INTERVAL);
        }
        Err(failure())
    }

    pub fn probe_once(&self, route: &str) -> Result<()> {
        if !route.starts_with('/') || route.contains('\r') || route.contains('\n') {
            return Err(failure());
        }
        let mut stream = TcpStream::connect_timeout(&self.address.into(), PROBE_TIMEOUT)
            .map_err(|_| failure())?;
        stream.set_read_timeout(Some(PROBE_TIMEOUT)).map_err(|_| failure())?;
        stream.set_write_timeout(Some(PROBE_TIMEOUT)).map_err(|_| failure())?;
        write!(stream, "GET {route} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
            .map_err(|_| failure())?;
        let mut status = String::new();
        BufReader::new(stream)
            .take(MAX_STATUS_LINE_BYTES)
            .read_line(&mut status)
            .map_err(|_| failure())?;
        let mut parts = status.split_ascii_whitespace();
        let version = parts.next();
        let code = parts.next();
        if matches!(version, Some("HTTP/1.0" | "HTTP/1.1"))
            && code.is_some_and(|value| {
                value.len() == HTTP_STATUS_DIGITS
                    && value.starts_with('2')
                    && value.bytes().all(|byte| byte.is_ascii_digit())
            })
        {
            Ok(())
        } else {
            Err(failure())
        }
    }

    pub fn stop(&mut self) -> Result<()> {
        self.stopping.store(true, Ordering::Release);
        if let Some(handle) = self.thread.take() {
            handle.join().map_err(|_| failure())?;
        }
        Ok(())
    }
}

impl Drop for PreviewForwarder {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::Release);
    }
}

fn transfer(mut source: impl Read, mut destination: impl Write) -> Result<()> {
    let mut bytes = [0; TRANSFER_BUFFER_BYTES];
    let mut transferred = 0;
    loop {
        let read = source.read(&mut bytes).map_err(|_| failure())?;
        if read == 0 {
            return Ok(());
        }
        transferred = transferred.checked_add(read).ok_or_else(failure)?;
        if transferred > MAX_TRANSFER_BYTES {
            return Err(failure());
        }
        destination.write_all(&bytes[..read]).map_err(|_| failure())?;
    }
}

fn forward(mut client: TcpStream, backend: &BackendHandle, guest_port: u16) -> Result<()> {
    client.set_read_timeout(Some(CONNECTION_TIMEOUT)).map_err(|_| failure())?;
    client.set_write_timeout(Some(CONNECTION_TIMEOUT)).map_err(|_| failure())?;
    let mut guest = backend.connect_vsock(PREVIEW_PORT)?;
    guest.write_all(&guest_port.to_be_bytes()).map_err(|_| failure())?;
    let guest_reader: Box<dyn VmStream> = guest.try_clone_stream().map_err(|_| failure())?;
    let client_writer = client.try_clone().map_err(|_| failure())?;
    let response = thread::Builder::new()
        .name("gitvane-preview-response".to_owned())
        .spawn(move || transfer(guest_reader, client_writer))
        .map_err(|_| failure())?;
    let request = transfer(&mut client, &mut guest);
    let response = response.join().map_err(|_| failure())?;
    request.and(response)
}
