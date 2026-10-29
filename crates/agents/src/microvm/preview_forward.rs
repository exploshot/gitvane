use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{Ipv4Addr, Shutdown, SocketAddrV4, TcpListener, TcpStream};
use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use shared_errors::{Error, MicroVmRefusal, MicroVmStage, Result};
use shared_types::preview::validate_preview_route;

use super::backend::{BackendHandle, PREVIEW_PORT, VmStream};

const MAX_CONNECTIONS: usize = 16;
const MAX_PENDING_CONNECTIONS: usize = 1;
const TRANSFER_BUFFER_BYTES: usize = 16 * 1024;
const HEAD_TIMEOUT: Duration = Duration::from_secs(5);
const PROBE_TIMEOUT: Duration = Duration::from_secs(1);
const PROBE_DEADLINE: Duration = Duration::from_secs(15);
const PROBE_INTERVAL: Duration = Duration::from_millis(150);
const ACCEPT_INTERVAL: Duration = Duration::from_millis(20);
const ADMISSION_DISCONNECT_SETTLE: Duration = Duration::from_millis(20);
const ADMISSION_DISCONNECT_GRACE: Duration = Duration::from_millis(200);
const RESPONSE_READ_TIMEOUT: Duration = Duration::from_millis(100);
const MAX_HEAD_BYTES: usize = 32 * 1024;
const MAX_CHUNK_LINE_BYTES: usize = 1024;
const MAX_STATUS_LINE_BYTES: u64 = 128;
const HTTP_STATUS_DIGITS: usize = 3;
const HTTP_INFORMATIONAL_START: u16 = 100;
const HTTP_SUCCESS_START: u16 = 200;
const HTTP_REDIRECT_START: u16 = 300;
const HTTP_SWITCHING_PROTOCOLS: u16 = 101;
const HTTP_EARLY_HINTS: u16 = 103;
const MAX_INFORMATIONAL_HEADS: usize = 8;
const CAPABILITY_BYTES: usize = 32;
const OS_ASSIGNED_PORT: u16 = 0;
const MAX_PROBES: usize = 64;
const BOOTSTRAP_PATH: &str = "/__gitvane_preview_bootstrap/";
const CAPABILITY_COOKIE: &str = "__gitvane_preview_capability";
const FORBIDDEN_RESPONSE: &[u8] =
    b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
const BAD_REQUEST_RESPONSE: &[u8] =
    b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
const BAD_GATEWAY_RESPONSE: &[u8] =
    b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
const CAPACITY_RESPONSE: &[u8] =
    b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";

fn failure() -> Error {
    Error::MicroVmRefused {
        stage: MicroVmStage::Stream,
        reason: MicroVmRefusal::InvalidGuestProtocol,
    }
}

struct Capability {
    cookie_token: String,
    bootstrap_token: Mutex<Option<String>>,
}

struct ConnectionSlot {
    stream: TcpStream,
    last_activity: Instant,
    established: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ClientState {
    Open,
    HalfClosed,
    Closed,
}

enum AdmissionOutcome {
    Accepted,
    Evicted,
    Rejected(AdmissionRejection),
}

enum AdmissionRejection {
    Disconnected,
    Capacity,
}

#[derive(Clone, Copy)]
enum RequestBody {
    None,
    Length(u64),
    Chunked,
    Upgrade,
}

pub struct PreviewForwarder {
    address: SocketAddrV4,
    backend: Arc<BackendHandle>,
    guest_port: u16,
    capability: Arc<Capability>,
    stopping: Arc<AtomicBool>,
    connections: Arc<Mutex<BTreeMap<usize, ConnectionSlot>>>,
    thread: Option<JoinHandle<()>>,
}

impl PreviewForwarder {
    pub fn start(backend: Arc<BackendHandle>, guest_port: u16) -> Result<Self> {
        if guest_port == 0 {
            return Err(failure());
        }
        let mut random = [0_u8; CAPABILITY_BYTES];
        getrandom::fill(&mut random).map_err(|_| failure())?;
        let cookie_token = random.iter().map(|byte| format!("{byte:02x}")).collect();
        let capability = Arc::new(Capability { cookie_token, bootstrap_token: Mutex::new(None) });
        let listener = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, OS_ASSIGNED_PORT))
            .map_err(|_| failure())?;
        let address = match listener.local_addr().map_err(|_| failure())? {
            std::net::SocketAddr::V4(address) if *address.ip() == Ipv4Addr::LOCALHOST => address,
            _ => return Err(failure()),
        };
        listener.set_nonblocking(true).map_err(|_| failure())?;
        let stopping = Arc::new(AtomicBool::new(false));
        let connections: Arc<Mutex<BTreeMap<usize, ConnectionSlot>>> =
            Arc::new(Mutex::new(BTreeMap::new()));
        let thread_stop = Arc::clone(&stopping);
        let thread_connections = Arc::clone(&connections);
        let thread_admission = Arc::new(Mutex::new(()));
        let thread_capability = Arc::clone(&capability);
        let thread_backend = Arc::clone(&backend);
        let thread = thread::Builder::new()
            .name("gitvane-preview-forward".to_owned())
            .spawn(move || {
                let next_id = AtomicUsize::new(0);
                while !thread_stop.load(Ordering::Acquire) {
                    match listener.accept() {
                        Ok((mut client, _)) => {
                            let id = next_id.fetch_add(1, Ordering::AcqRel);
                            let close_handle = match client.try_clone() {
                                Ok(stream) => stream,
                                Err(_) => {
                                    let _ = client.write_all(BAD_GATEWAY_RESPONSE);
                                    continue;
                                }
                            };
                            let mut registered = match thread_connections.lock() {
                                Ok(connections) => connections,
                                Err(_) => {
                                    thread_stop.store(true, Ordering::Release);
                                    break;
                                }
                            };
                            if thread_stop.load(Ordering::Acquire) {
                                let _ = client.shutdown(Shutdown::Both);
                                break;
                            }
                            if registered.len() >= MAX_CONNECTIONS + MAX_PENDING_CONNECTIONS {
                                let _ = client.write_all(BAD_GATEWAY_RESPONSE);
                                continue;
                            }
                            registered.insert(
                                id,
                                ConnectionSlot {
                                    stream: close_handle,
                                    last_activity: Instant::now(),
                                    established: false,
                                },
                            );
                            drop(registered);
                            let connection_backend = Arc::clone(&thread_backend);
                            let connection_stop = Arc::clone(&thread_stop);
                            let connection_capability = Arc::clone(&thread_capability);
                            let connection_admission = Arc::clone(&thread_admission);
                            let active = Arc::clone(&thread_connections);
                            if thread::Builder::new()
                                .name("gitvane-preview-connection".to_owned())
                                .spawn(move || {
                                    if !connection_stop.load(Ordering::Acquire) {
                                        let _ = forward(
                                            client,
                                            &connection_backend,
                                            ForwardTarget { guest_port, address },
                                            &connection_capability,
                                            &connection_stop,
                                            ConnectionAdmission {
                                                connections: &active,
                                                serial: &connection_admission,
                                            },
                                            id,
                                        );
                                    }
                                    match active.lock() {
                                        Ok(mut connections) => {
                                            connections.remove(&id);
                                        }
                                        Err(_) => connection_stop.store(true, Ordering::Release),
                                    }
                                })
                                .is_err()
                            {
                                match thread_connections.lock() {
                                    Ok(mut connections) => {
                                        connections.remove(&id);
                                    }
                                    Err(_) => thread_stop.store(true, Ordering::Release),
                                }
                                thread_stop.store(true, Ordering::Release);
                            }
                        }
                        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                            thread::sleep(ACCEPT_INTERVAL);
                        }
                        Err(_) => {
                            thread_stop.store(true, Ordering::Release);
                            break;
                        }
                    }
                }
            })
            .map_err(|_| failure())?;
        Ok(Self {
            address,
            backend,
            guest_port,
            capability,
            stopping,
            connections,
            thread: Some(thread),
        })
    }

    pub fn endpoint(&self) -> String {
        format!("http://{}", self.address)
    }

    pub fn is_available(&self) -> bool {
        !self.stopping.load(Ordering::Acquire)
    }

    pub fn bootstrap_url(&self) -> Result<String> {
        if !self.is_available() {
            return Err(failure());
        }
        let mut random = [0_u8; CAPABILITY_BYTES];
        getrandom::fill(&mut random).map_err(|_| failure())?;
        let token: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
        *self.capability.bootstrap_token.lock().map_err(|_| failure())? = Some(token.clone());
        Ok(format!("{}{BOOTSTRAP_PATH}{token}", self.endpoint()))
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
        if (HTTP_SUCCESS_START..HTTP_REDIRECT_START).contains(&self.probe_status(route)?) {
            Ok(())
        } else {
            Err(failure())
        }
    }

    pub fn probe_status(&self, route: &str) -> Result<u16> {
        validate_preview_route(route).map_err(|_| failure())?;
        if !self.is_available() {
            return Err(failure());
        }
        let mut guest = self.backend.connect_vsock(PREVIEW_PORT)?;
        guest.write_all(&self.guest_port.to_be_bytes()).map_err(|_| failure())?;
        write!(guest, "GET {route} HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
            .map_err(|_| failure())?;
        set_guest_read_timeout(&*guest, Some(PROBE_TIMEOUT))?;
        let mut status = String::new();
        BufReader::new(guest)
            .take(MAX_STATUS_LINE_BYTES)
            .read_line(&mut status)
            .map_err(|_| failure())?;
        let mut parts = status.split_ascii_whitespace();
        let version = parts.next();
        let code = parts.next();
        if !matches!(version, Some("HTTP/1.0" | "HTTP/1.1")) {
            return Err(failure());
        }
        let code = code.ok_or_else(failure)?;
        if code.len() != HTTP_STATUS_DIGITS || !code.bytes().all(|byte| byte.is_ascii_digit()) {
            return Err(failure());
        }
        code.parse().map_err(|_| failure())
    }

    pub fn stop(&mut self) -> Result<()> {
        self.stopping.store(true, Ordering::Release);
        let closed = close_connections(&self.connections);
        let joined = match self.thread.take() {
            Some(handle) => handle.join().map_err(|_| failure()),
            None => Ok(()),
        };
        closed.and(joined)
    }
}

impl Drop for PreviewForwarder {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::Release);
        let _ = close_connections(&self.connections);
    }
}

fn close_connections(connections: &Mutex<BTreeMap<usize, ConnectionSlot>>) -> Result<()> {
    let mut connections = connections.lock().map_err(|_| failure())?;
    for (_, slot) in std::mem::take(&mut *connections) {
        slot.stream.shutdown(Shutdown::Both).map_err(|_| failure())?;
    }
    Ok(())
}

fn record_activity(connections: &Mutex<BTreeMap<usize, ConnectionSlot>>, id: usize) -> Result<()> {
    let mut connections = connections.lock().map_err(|_| failure())?;
    let slot = connections.get_mut(&id).ok_or_else(failure)?;
    slot.last_activity = Instant::now();
    Ok(())
}

fn established_connection_count(connections: &BTreeMap<usize, ConnectionSlot>) -> usize {
    connections.values().filter(|slot| slot.established).count()
}

fn admit_authenticated_connection(
    connections: &Mutex<BTreeMap<usize, ConnectionSlot>>,
    id: usize,
    client: &TcpStream,
) -> Result<AdmissionOutcome> {
    let mut connections = connections.lock().map_err(|_| failure())?;
    let state = client_socket_state(client)?;
    if state == ClientState::Closed {
        return Ok(AdmissionOutcome::Rejected(AdmissionRejection::Disconnected));
    }
    let outcome = if established_connection_count(&connections) >= MAX_CONNECTIONS {
        let oldest = connections
            .iter()
            .filter(|(candidate, slot)| **candidate != id && slot.established)
            .min_by_key(|(candidate, slot)| (slot.last_activity, **candidate))
            .map(|(candidate, _)| *candidate);
        let Some(oldest) = oldest else {
            return Ok(AdmissionOutcome::Rejected(AdmissionRejection::Capacity));
        };
        let slot = connections.remove(&oldest).ok_or_else(failure)?;
        let _ = slot.stream.shutdown(Shutdown::Both);
        AdmissionOutcome::Evicted
    } else {
        AdmissionOutcome::Accepted
    };
    let slot = connections.get_mut(&id).ok_or_else(failure)?;
    slot.last_activity = Instant::now();
    slot.established = true;
    Ok(outcome)
}

fn write_admission_response(client: &mut TcpStream, response: &str) -> Result<()> {
    let head = response.strip_suffix("\r\n").ok_or_else(failure)?;
    client.write_all(head.as_bytes()).map_err(|_| failure())?;
    let deadline = Instant::now() + ADMISSION_DISCONNECT_GRACE;
    while Instant::now() < deadline {
        if client_socket_state(client)? == ClientState::Closed {
            return Err(failure());
        }
        thread::sleep(ADMISSION_DISCONNECT_SETTLE);
    }
    client.write_all(b"\r\n").map_err(|_| failure())?;
    thread::sleep(ADMISSION_DISCONNECT_SETTLE);
    Ok(())
}

fn set_guest_read_timeout(stream: &dyn VmStream, timeout: Option<Duration>) -> Result<()> {
    let descriptor =
        if let Some(socket) = stream.as_any().downcast_ref::<std::os::unix::net::UnixStream>() {
            socket.as_raw_fd()
        } else if let Some(socket) = stream.as_any().downcast_ref::<std::fs::File>() {
            socket.as_raw_fd()
        } else {
            return Err(failure());
        };
    let value = libc::timeval {
        tv_sec: timeout
            .map_or(0, |duration| duration.as_secs())
            .try_into()
            .map_err(|_| failure())?,
        tv_usec: timeout
            .map_or(0, |duration| u64::from(duration.subsec_micros().max(1)))
            .try_into()
            .map_err(|_| failure())?,
    };
    let result = unsafe {
        libc::setsockopt(
            descriptor,
            libc::SOL_SOCKET,
            libc::SO_RCVTIMEO,
            (&raw const value).cast(),
            std::mem::size_of::<libc::timeval>() as libc::socklen_t,
        )
    };
    if result == 0 { Ok(()) } else { Err(failure()) }
}

fn shutdown_guest_stream(stream: &dyn VmStream) -> Result<()> {
    if let Some(socket) = stream.as_any().downcast_ref::<std::os::unix::net::UnixStream>() {
        socket.shutdown(Shutdown::Both).map_err(|_| failure())
    } else if let Some(socket) = stream.as_any().downcast_ref::<std::fs::File>() {
        let result = unsafe { libc::shutdown(socket.as_raw_fd(), libc::SHUT_RDWR) };
        if result == 0 { Ok(()) } else { Err(failure()) }
    } else {
        Err(failure())
    }
}

fn client_socket_state(client: &TcpStream) -> Result<ClientState> {
    #[cfg(target_os = "linux")]
    let read_closed = libc::POLLRDHUP;
    #[cfg(target_os = "macos")]
    let read_closed = libc::POLLHUP;
    let mut descriptor = libc::pollfd {
        fd: client.as_raw_fd(),
        events: (libc::POLLERR | libc::POLLHUP | read_closed) as libc::c_short,
        revents: 0,
    };
    loop {
        let ready = unsafe { libc::poll(&mut descriptor, 1, 0) };
        if ready >= 0 {
            let socket_error = client.take_error().map_err(|_| failure())?;
            if socket_error.is_some()
                || descriptor.revents & (libc::POLLERR | libc::POLLNVAL) as libc::c_short != 0
            {
                return Ok(ClientState::Closed);
            }
            #[cfg(target_os = "linux")]
            if descriptor.revents & libc::POLLHUP as libc::c_short != 0 {
                return Ok(ClientState::Closed);
            }
            if descriptor.revents & read_closed as libc::c_short == 0 {
                return Ok(ClientState::Open);
            }
            let mut byte = [0_u8];
            let peeked = unsafe {
                libc::recv(
                    client.as_raw_fd(),
                    byte.as_mut_ptr().cast(),
                    byte.len(),
                    libc::MSG_PEEK | libc::MSG_DONTWAIT,
                )
            };
            if peeked >= 0 {
                return Ok(ClientState::HalfClosed);
            }
            let error = std::io::Error::last_os_error();
            if error.kind() == ErrorKind::Interrupted {
                continue;
            }
            if error.kind() == ErrorKind::WouldBlock {
                return Ok(ClientState::Open);
            }
            return Ok(ClientState::Closed);
        }
        if std::io::Error::last_os_error().kind() != ErrorKind::Interrupted {
            return Err(failure());
        }
    }
}

fn read_head<R: Read>(
    source: &mut R,
    mut set_timeout: impl FnMut(&mut R, Duration) -> Result<()>,
) -> Result<String> {
    let mut bytes = Vec::new();
    let deadline = Instant::now() + HEAD_TIMEOUT;
    while bytes.len() < MAX_HEAD_BYTES {
        let remaining = deadline.checked_duration_since(Instant::now()).ok_or_else(failure)?;
        set_timeout(source, remaining)?;
        let mut byte = [0_u8];
        source.read_exact(&mut byte).map_err(|_| failure())?;
        bytes.push(byte[0]);
        if bytes.ends_with(b"\r\n\r\n") {
            return String::from_utf8(bytes).map_err(|_| failure());
        }
    }
    Err(failure())
}

fn parse_head(head: &str, response: bool) -> Result<(&str, Vec<(&str, &str)>)> {
    let content = head.strip_suffix("\r\n\r\n").ok_or_else(failure)?;
    let mut lines = content.split("\r\n");
    let first = lines.next().ok_or_else(failure)?;
    if first.is_empty() || first.contains('\r') || first.contains('\n') {
        return Err(failure());
    }
    if response {
        let mut parts = first.split(' ');
        let version = parts.next();
        let code = parts.next();
        if !matches!(version, Some("HTTP/1.0" | "HTTP/1.1"))
            || !code.is_some_and(|value| {
                value.len() == HTTP_STATUS_DIGITS
                    && value.as_bytes().first().is_some_and(|digit| (b'1'..=b'5').contains(digit))
                    && value.bytes().all(|byte| byte.is_ascii_digit())
            })
        {
            return Err(failure());
        }
    } else {
        let mut parts = first.split(' ');
        let method = parts.next().ok_or_else(failure)?;
        let route = parts.next().ok_or_else(failure)?;
        let version = parts.next();
        if method.is_empty()
            || !method.bytes().all(|byte| byte.is_ascii_uppercase())
            || !route.starts_with('/')
            || !matches!(version, Some("HTTP/1.0" | "HTTP/1.1"))
            || parts.next().is_some()
        {
            return Err(failure());
        }
    }
    let mut headers = Vec::new();
    for line in lines {
        let (name, value) = line.split_once(':').ok_or_else(failure)?;
        if name.is_empty()
            || !name.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
            || value.contains('\r')
            || value.contains('\n')
        {
            return Err(failure());
        }
        headers.push((name, value.trim_ascii()));
    }
    Ok((first, headers))
}

fn constant_time_match(expected: &str, candidate: &str) -> bool {
    if expected.len() != candidate.len() {
        return false;
    }
    let mut difference = 0_u8;
    for (left, right) in expected.bytes().zip(candidate.bytes()) {
        difference |= left ^ right;
    }
    difference == 0
}

fn authorized_request(head: &str, capability: &Capability) -> Result<Option<String>> {
    let (first, headers) = parse_head(head, false)?;
    let mut parts = first.split(' ');
    let method = parts.next().ok_or_else(failure)?;
    let route = parts.next().ok_or_else(failure)?;
    if route.starts_with(BOOTSTRAP_PATH) {
        let mut token = capability.bootstrap_token.lock().map_err(|_| failure())?;
        if method == "GET"
            && token.as_ref().is_some_and(|expected| {
                constant_time_match(expected, &route[BOOTSTRAP_PATH.len()..])
            })
        {
            token.take();
            return Ok(None);
        }
        return Err(failure());
    }
    let mut valid = false;
    let mut remaining_cookies = Vec::new();
    let upgrade = headers.iter().any(|(name, value)| {
        name.eq_ignore_ascii_case("upgrade") && value.eq_ignore_ascii_case("websocket")
    });
    for (name, value) in &headers {
        if !name.eq_ignore_ascii_case("cookie") {
            continue;
        }
        for cookie in value.split(';').map(str::trim).filter(|value| !value.is_empty()) {
            let (cookie_name, cookie_value) = cookie.split_once('=').ok_or_else(failure)?;
            if cookie_name == CAPABILITY_COOKIE {
                if valid || !constant_time_match(&capability.cookie_token, cookie_value) {
                    return Err(failure());
                }
                valid = true;
            } else {
                remaining_cookies.push(cookie);
            }
        }
    }
    if !valid {
        return Err(failure());
    }
    let mut sanitized = format!("{first}\r\n");
    for (name, value) in headers {
        if !name.eq_ignore_ascii_case("cookie")
            && (upgrade || !name.eq_ignore_ascii_case("connection"))
        {
            sanitized.push_str(&format!("{name}: {value}\r\n"));
        }
    }
    if !remaining_cookies.is_empty() {
        sanitized.push_str(&format!("Cookie: {}\r\n", remaining_cookies.join("; ")));
    }
    if !upgrade {
        sanitized.push_str("Connection: close\r\n");
    }
    sanitized.push_str("\r\n");
    Ok(Some(sanitized))
}

fn content_length(headers: &[(&str, &str)]) -> Result<Option<u64>> {
    let lengths: Vec<_> =
        headers.iter().filter(|(name, _)| name.eq_ignore_ascii_case("content-length")).collect();
    if lengths.len() > 1 {
        return Err(failure());
    }
    match lengths.first() {
        Some((_, value)) => value.parse::<u64>().map(Some).map_err(|_| failure()),
        None => Ok(None),
    }
}

fn request_body(headers: &[(&str, &str)]) -> Result<RequestBody> {
    let length = content_length(headers)?;
    let encodings: Vec<_> =
        headers.iter().filter(|(name, _)| name.eq_ignore_ascii_case("transfer-encoding")).collect();
    let upgrade = headers.iter().any(|(name, value)| {
        name.eq_ignore_ascii_case("upgrade") && value.eq_ignore_ascii_case("websocket")
    });
    if encodings.len() > 1 || (length.is_some() && (!encodings.is_empty() || upgrade)) {
        return Err(failure());
    }
    match encodings.first() {
        Some((_, value)) if value.eq_ignore_ascii_case("chunked") && !upgrade => {
            Ok(RequestBody::Chunked)
        }
        Some(_) => Err(failure()),
        None if upgrade => Ok(RequestBody::Upgrade),
        None => Ok(length.map_or(RequestBody::None, RequestBody::Length)),
    }
}

fn transfer_exact(
    source: &mut impl Read,
    destination: &mut impl Write,
    mut remaining: u64,
    connections: &Mutex<BTreeMap<usize, ConnectionSlot>>,
    id: usize,
) -> Result<()> {
    let mut bytes = [0; TRANSFER_BUFFER_BYTES];
    while remaining > 0 {
        let count = remaining.min(bytes.len() as u64) as usize;
        let read = source.read(&mut bytes[..count]).map_err(|_| failure())?;
        if read == 0 {
            return Err(failure());
        }
        destination.write_all(&bytes[..read]).map_err(|_| failure())?;
        record_activity(connections, id)?;
        remaining -= read as u64;
    }
    Ok(())
}

fn read_chunk_line(source: &mut impl Read, limit: usize) -> Result<Vec<u8>> {
    let mut line = Vec::new();
    while line.len() < limit {
        let mut byte = [0];
        source.read_exact(&mut byte).map_err(|_| failure())?;
        line.push(byte[0]);
        if line.ends_with(b"\r\n") {
            return Ok(line);
        }
    }
    Err(failure())
}

fn transfer_chunked(
    source: &mut impl Read,
    destination: &mut impl Write,
    connections: &Mutex<BTreeMap<usize, ConnectionSlot>>,
    id: usize,
) -> Result<()> {
    loop {
        let line = read_chunk_line(source, MAX_CHUNK_LINE_BYTES)?;
        let size_line = line.strip_suffix(b"\r\n").ok_or_else(failure)?;
        let size_text = size_line.split(|byte| *byte == b';').next().ok_or_else(failure)?;
        if size_text.is_empty() || !size_text.iter().all(u8::is_ascii_hexdigit) {
            return Err(failure());
        }
        let size = u64::from_str_radix(std::str::from_utf8(size_text).map_err(|_| failure())?, 16)
            .map_err(|_| failure())?;
        destination.write_all(&line).map_err(|_| failure())?;
        record_activity(connections, id)?;
        if size == 0 {
            let mut trailers = 0;
            loop {
                let remaining = MAX_HEAD_BYTES.checked_sub(trailers).ok_or_else(failure)?;
                let line = read_chunk_line(source, remaining)?;
                trailers += line.len();
                if line != b"\r\n" {
                    let field = line.strip_suffix(b"\r\n").ok_or_else(failure)?;
                    let separator =
                        field.iter().position(|byte| *byte == b':').ok_or_else(failure)?;
                    let name = &field[..separator];
                    if name.is_empty()
                        || !name.iter().all(|byte| byte.is_ascii_alphanumeric() || *byte == b'-')
                    {
                        return Err(failure());
                    }
                }
                destination.write_all(&line).map_err(|_| failure())?;
                record_activity(connections, id)?;
                if line == b"\r\n" {
                    return Ok(());
                }
            }
        }
        transfer_exact(source, destination, size, connections, id)?;
        let mut ending = [0; 2];
        source.read_exact(&mut ending).map_err(|_| failure())?;
        if ending != *b"\r\n" {
            return Err(failure());
        }
        destination.write_all(&ending).map_err(|_| failure())?;
        record_activity(connections, id)?;
    }
}

fn transfer_upgrade(
    source: &mut impl Read,
    destination: &mut impl Write,
    connections: &Mutex<BTreeMap<usize, ConnectionSlot>>,
    id: usize,
) -> Result<()> {
    let mut bytes = [0; TRANSFER_BUFFER_BYTES];
    loop {
        let read = source.read(&mut bytes).map_err(|_| failure())?;
        if read == 0 {
            return Ok(());
        }
        destination.write_all(&bytes[..read]).map_err(|_| failure())?;
        record_activity(connections, id)?;
    }
}

fn transfer_response(
    source: &mut dyn VmStream,
    client: &mut TcpStream,
    stopping: &AtomicBool,
    connections: &Mutex<BTreeMap<usize, ConnectionSlot>>,
    id: usize,
) -> Result<()> {
    let mut bytes = [0; TRANSFER_BUFFER_BYTES];
    loop {
        if stopping.load(Ordering::Acquire) {
            shutdown_guest_stream(source)?;
            return Ok(());
        }
        match source.read(&mut bytes) {
            Ok(0) => {
                shutdown_guest_stream(source)?;
                return Ok(());
            }
            Ok(read) => {
                if client.write_all(&bytes[..read]).is_err() {
                    shutdown_guest_stream(source)?;
                    return Err(failure());
                }
                record_activity(connections, id)?;
            }
            Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                if stopping.load(Ordering::Acquire) {
                    shutdown_guest_stream(source)?;
                    return Ok(());
                }
                if client_socket_state(client)? == ClientState::Closed {
                    shutdown_guest_stream(source)?;
                    return Ok(());
                }
            }
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            Err(_) => {
                shutdown_guest_stream(source)?;
                return Err(failure());
            }
        }
    }
}

#[derive(Clone, Copy)]
struct ForwardTarget {
    guest_port: u16,
    address: SocketAddrV4,
}

struct ConnectionAdmission<'a> {
    connections: &'a Arc<Mutex<BTreeMap<usize, ConnectionSlot>>>,
    serial: &'a Mutex<()>,
}

fn forward(
    mut client: TcpStream,
    backend: &BackendHandle,
    target: ForwardTarget,
    capability: &Capability,
    stopping: &AtomicBool,
    admission: ConnectionAdmission<'_>,
    id: usize,
) -> Result<()> {
    let connections = admission.connections;
    let request_head = match read_head(&mut client, |stream, remaining| {
        stream.set_read_timeout(Some(remaining)).map_err(|_| failure())
    }) {
        Ok(head) => head,
        Err(error) => {
            let _ = client.write_all(BAD_REQUEST_RESPONSE);
            return Err(error);
        }
    };
    let request_head = match authorized_request(&request_head, capability) {
        Ok(Some(head)) => head,
        Ok(None) => {
            write!(client, "HTTP/1.1 302 Found\r\nSet-Cookie: {CAPABILITY_COOKIE}={}; HttpOnly; SameSite=Strict; Path=/\r\nLocation: /\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nContent-Length: 0\r\nConnection: close\r\n\r\n", capability.cookie_token)
                .map_err(|_| failure())?;
            return Ok(());
        }
        Err(error) => {
            let _ = client.write_all(FORBIDDEN_RESPONSE);
            return Err(error);
        }
    };
    let (_, request_headers) = parse_head(&request_head, false)?;
    let request_body = match request_body(&request_headers) {
        Ok(body) => body,
        Err(error) => {
            client.write_all(BAD_REQUEST_RESPONSE).map_err(|_| failure())?;
            return Err(error);
        }
    };
    let pending_at_capacity = {
        let connections = connections.lock().map_err(|_| failure())?;
        connections.len() > MAX_CONNECTIONS && connections.values().all(|slot| !slot.established)
    };
    if pending_at_capacity {
        client.write_all(CAPACITY_RESPONSE).map_err(|_| failure())?;
        return Err(failure());
    }
    let mut guest = match backend.connect_vsock(PREVIEW_PORT) {
        Ok(guest) => guest,
        Err(error) => {
            client.write_all(BAD_GATEWAY_RESPONSE).map_err(|_| failure())?;
            return Err(error);
        }
    };
    if guest.write_all(&target.guest_port.to_be_bytes()).is_err()
        || guest.write_all(request_head.as_bytes()).is_err()
    {
        client.write_all(BAD_GATEWAY_RESPONSE).map_err(|_| failure())?;
        return Err(failure());
    }
    client.set_read_timeout(None).map_err(|_| failure())?;
    let mut guest_reader = guest.try_clone_stream().map_err(|_| failure())?;
    let mut request_thread = None;
    if !matches!(request_body, RequestBody::None | RequestBody::Length(0)) {
        let mut client_reader = client.try_clone().map_err(|_| failure())?;
        let mut guest_writer = guest;
        let request_connections = Arc::clone(connections);
        request_thread = Some(
            thread::Builder::new()
                .name("gitvane-preview-request".to_owned())
                .spawn(move || match request_body {
                    RequestBody::Length(length) => transfer_exact(
                        &mut client_reader,
                        &mut guest_writer,
                        length,
                        &request_connections,
                        id,
                    ),
                    RequestBody::Chunked => transfer_chunked(
                        &mut client_reader,
                        &mut guest_writer,
                        &request_connections,
                        id,
                    ),
                    RequestBody::Upgrade => transfer_upgrade(
                        &mut client_reader,
                        &mut guest_writer,
                        &request_connections,
                        id,
                    ),
                    RequestBody::None => Ok(()),
                })
                .map_err(|_| failure())?,
        );
    }
    let origin = format!("http://{}", target.address);
    let websocket_origin = format!("ws://{}", target.address);
    let csp = format!(
        "default-src 'self' {origin} data: blob:; connect-src 'self' {origin} {websocket_origin} data: blob:; img-src 'self' {origin} data: blob:; script-src 'self' {origin} 'unsafe-inline' 'unsafe-eval' data: blob:; style-src 'self' {origin} 'unsafe-inline' data: blob:; font-src 'self' {origin} data: blob:; media-src 'self' {origin} data: blob:; frame-src 'self' {origin} data: blob:; worker-src 'self' {origin} data: blob:; form-action 'self'"
    );
    let response_result = (|| -> Result<()> {
        let mut informational_heads = 0;
        loop {
            let response_head = match read_head(&mut guest_reader, |stream, remaining| {
                set_guest_read_timeout(&**stream, Some(remaining))
            }) {
                Ok(head) if parse_head(&head, true).is_ok() => head,
                _ => {
                    let _ = client.write_all(BAD_GATEWAY_RESPONSE);
                    return Err(failure());
                }
            };
            let (status_line, headers) = parse_head(&response_head, true)?;
            let code = status_line
                .split(' ')
                .nth(1)
                .ok_or_else(failure)?
                .parse::<u16>()
                .map_err(|_| failure())?;
            if code == HTTP_EARLY_HINTS {
                client.write_all(BAD_GATEWAY_RESPONSE).map_err(|_| failure())?;
                return Err(failure());
            }
            let informational = (HTTP_INFORMATIONAL_START..HTTP_SUCCESS_START).contains(&code)
                && code != HTTP_SWITCHING_PROTOCOLS;
            if informational {
                informational_heads += 1;
                if informational_heads > MAX_INFORMATIONAL_HEADS {
                    client.write_all(BAD_GATEWAY_RESPONSE).map_err(|_| failure())?;
                    return Err(failure());
                }
            }
            let mut response = format!("{status_line}\r\n");
            for (name, value) in headers {
                if !name.eq_ignore_ascii_case("content-security-policy") {
                    response.push_str(name);
                    response.push_str(": ");
                    response.push_str(value);
                    response.push_str("\r\n");
                }
            }
            response.push_str(&format!("Content-Security-Policy: {csp}\r\n\r\n"));
            if informational {
                client.write_all(response.as_bytes()).map_err(|_| failure())?;
                continue;
            }
            let _admission = admission.serial.lock().map_err(|_| failure())?;
            let at_capacity =
                established_connection_count(&connections.lock().map_err(|_| failure())?)
                    >= MAX_CONNECTIONS;
            if at_capacity {
                write_admission_response(&mut client, &response)?;
            }
            match admit_authenticated_connection(connections, id, &client)? {
                AdmissionOutcome::Accepted | AdmissionOutcome::Evicted => {}
                AdmissionOutcome::Rejected(AdmissionRejection::Disconnected) => {
                    return Err(failure());
                }
                AdmissionOutcome::Rejected(AdmissionRejection::Capacity) => {
                    client.write_all(CAPACITY_RESPONSE).map_err(|_| failure())?;
                    return Err(failure());
                }
            }
            if !at_capacity {
                client.write_all(response.as_bytes()).map_err(|_| failure())?;
            }
            break;
        }
        set_guest_read_timeout(&*guest_reader, Some(RESPONSE_READ_TIMEOUT))?;
        transfer_response(&mut *guest_reader, &mut client, stopping, connections, id)
    })();
    let _ = shutdown_guest_stream(&*guest_reader);
    let shutdown = client.shutdown(Shutdown::Read).map_err(|_| failure());
    let request = match request_thread {
        Some(thread) => thread.join().map_err(|_| failure())?,
        None => Ok(()),
    };
    response_result.and(shutdown).and(request)
}
