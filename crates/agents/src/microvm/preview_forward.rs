use std::collections::{BTreeMap, VecDeque};
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, SocketAddrV4, TcpListener, TcpStream};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use shared_errors::{Error, MicroVmRefusal, MicroVmStage, Result};
use shared_types::preview::validate_preview_route;

use super::backend::{BackendHandle, PREVIEW_PORT, VmStream};
use super::preview_poll::wait_socket;
use super::preview_services::PreviewServicePort;

const MAX_CONNECTIONS: usize = 16;
const MAX_PENDING_CONNECTIONS: usize = 1;
const TRANSFER_BUFFER_BYTES: usize = 16 * 1024;
const HEAD_TIMEOUT: Duration = Duration::from_secs(5);
const BAD_GATEWAY_WRITE_TIMEOUT: Duration = Duration::from_secs(5);
const PROBE_TIMEOUT: Duration = Duration::from_secs(1);
const PROBE_QUIET_LIMIT: Duration = Duration::from_secs(15);
const PROBE_LIMIT: Duration = Duration::from_secs(120);
const PROBE_INTERVAL: Duration = Duration::from_millis(150);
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
const PORT_CHECK_TIMEOUT: Duration = Duration::from_millis(250);
const ADDRESS_HOST: &str = "127.0.0.1";
const NAMED_HOST: &str = "localhost";
const OTHER_NAMED_HOSTS: &[&str] = &[ADDRESS_HOST];
const IPV6_HOST: &str = "[::1]";
const FRONTEND_NAME: &str = "the frontend";
const BOOTSTRAP_PATH: &str = "/__gitvane_preview_bootstrap/";
const CAPABILITY_COOKIE: &str = "__gitvane_preview_capability";
const FORBIDDEN_RESPONSE: &[u8] =
    b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
const SERVICE_WORKER_HEADER: &str = "service-worker";
const MAX_GUEST_COOKIES: usize = 128;
const MAX_GUEST_COOKIE_VALUES: usize = 8;
const MAX_GUEST_COOKIE_BYTES: usize = 4096;
// what the guest may not leave in the browser for the next server on this port
const WITHHELD_RESPONSE_HEADERS: [&str; 4] =
    ["content-security-policy", "cache-control", "expires", "clear-site-data"];
const BAD_REQUEST_RESPONSE: &[u8] =
    b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
const BAD_GATEWAY_RESPONSE: &[u8] =
    b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
const CAPACITY_RESPONSE: &[u8] =
    b"HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";

fn write_bad_gateway(client: &mut TcpStream) -> Result<()> {
    client.set_write_timeout(Some(BAD_GATEWAY_WRITE_TIMEOUT)).map_err(|_| failure())?;
    client.write_all(BAD_GATEWAY_RESPONSE).map_err(|_| failure())
}

fn failure() -> Error {
    Error::MicroVmRefused {
        stage: MicroVmStage::Stream,
        reason: MicroVmRefusal::InvalidGuestProtocol,
    }
}

struct Capability {
    cookie_name: String,
    cookie_token: String,
    bootstrap_token: Mutex<Option<String>>,
}

#[derive(Default)]
struct GuestCookies(Mutex<BTreeMap<String, VecDeque<String>>>);

impl GuestCookies {
    fn record(&self, header: &str) -> Result<()> {
        let pair = header.split_once(';').map_or(header, |(pair, _)| pair);
        let Some((name, value)) = pair.split_once('=') else { return Ok(()) };
        let (name, value) = (name.trim(), value.trim());
        if name.len() + value.len() > MAX_GUEST_COOKIE_BYTES {
            return Ok(());
        }
        let mut cookies = self.0.lock().map_err(|_| failure())?;
        if cookies.len() >= MAX_GUEST_COOKIES && !cookies.contains_key(name) {
            return Ok(());
        }
        let values = cookies.entry(name.to_owned()).or_default();
        values.retain(|held| held != value);
        values.push_back(value.to_owned());
        if values.len() > MAX_GUEST_COOKIE_VALUES {
            values.pop_front();
        }
        Ok(())
    }

    fn holds(&self, name: &str, value: &str) -> Result<bool> {
        let cookies = self.0.lock().map_err(|_| failure())?;
        Ok(cookies.get(name).is_some_and(|values| values.iter().any(|held| held == value)))
    }
}

struct PreviewAccess {
    capability: Capability,
    cookies: GuestCookies,
    host: &'static str,
    aliases: &'static [&'static str],
    ports: Vec<u16>,
}

impl PreviewAccess {
    fn new(
        host: &'static str,
        aliases: &'static [&'static str],
        ports: Vec<u16>,
    ) -> Result<Arc<Self>> {
        let mut random = [0_u8; CAPABILITY_BYTES];
        getrandom::fill(&mut random).map_err(|_| failure())?;
        let cookie_token = random.iter().map(|byte| format!("{byte:02x}")).collect();
        let frontend_port = ports.first().ok_or_else(failure)?;
        let capability = Capability {
            cookie_name: format!("{CAPABILITY_COOKIE}_{frontend_port}"),
            cookie_token,
            bootstrap_token: Mutex::new(None),
        };
        let cookies = GuestCookies::default();
        Ok(Arc::new(Self { capability, cookies, host, aliases, ports }))
    }

    fn origin(&self, port: u16) -> String {
        format!("http://{}:{port}", self.host)
    }

    fn canonical_location(&self, head: &str, own: u16) -> Option<String> {
        if self.host != NAMED_HOST {
            return None;
        }
        let (first, headers) = parse_head(head, false).ok()?;
        let route = first.split(' ').nth(1)?;
        let (_, asked) = headers.iter().find(|(name, _)| name.eq_ignore_ascii_case("host"))?;
        let other = [ADDRESS_HOST, IPV6_HOST].iter().any(|host| *asked == format!("{host}:{own}"));
        other.then(|| format!("{}{route}", self.origin(own)))
    }

    fn policy(&self, own: u16) -> String {
        let listed = |scheme: &str, skipped: Option<u16>| {
            self.ports
                .iter()
                .filter(|port| Some(**port) != skipped)
                .flat_map(|port| {
                    std::iter::once(&self.host)
                        .chain(self.aliases)
                        .map(move |host| format!("{scheme}://{host}:{port}"))
                })
                .collect::<Vec<_>>()
                .join(" ")
        };
        let origins = listed("http", None);
        let sockets = listed("ws", None);
        let targets = match listed("http", Some(own)) {
            others if others.is_empty() => others,
            others => format!(" {others}"),
        };
        format!(
            "default-src 'self' {origins} data: blob:; connect-src 'self' {origins} {sockets} data: blob:; img-src 'self' {origins} data: blob:; script-src 'self' {origins} 'unsafe-inline' 'unsafe-eval' data: blob:; style-src 'self' {origins} 'unsafe-inline' data: blob:; font-src 'self' {origins} data: blob:; media-src 'self' {origins} data: blob:; frame-src 'self' {origins} data: blob:; worker-src 'self' {origins} data: blob:; form-action 'self'{targets}"
        )
    }
}

struct PreviewPort {
    listener: TcpListener,
    port: u16,
}

impl PreviewPort {
    fn bind(port: u16) -> Result<Self> {
        let listener = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port))
            .map_err(|_| failure())?;
        let port = match listener.local_addr().map_err(|_| failure())? {
            SocketAddr::V4(address) if *address.ip() == Ipv4Addr::LOCALHOST => address.port(),
            _ => return Err(failure()),
        };
        Ok(Self { listener, port })
    }

    fn expected(port: u16, service: &str) -> Result<Vec<Self>> {
        let taken = || Error::PreviewPortUnavailable { port, service: service.to_owned() };
        let served = [
            SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
            SocketAddr::from((Ipv6Addr::LOCALHOST, port)),
        ]
        .iter()
        .any(|address| TcpStream::connect_timeout(address, PORT_CHECK_TIMEOUT).is_ok());
        if served {
            return Err(taken());
        }
        let mut bound = vec![Self::bind(port).map_err(|_| taken())?];
        match TcpListener::bind(SocketAddr::from((Ipv6Addr::LOCALHOST, port))) {
            Ok(listener) => bound.push(Self { listener, port }),
            Err(error) if without_ipv6(&error) => {}
            Err(_) => return Err(taken()),
        }
        Ok(bound)
    }
}

fn without_ipv6(error: &std::io::Error) -> bool {
    error.kind() == ErrorKind::AddrNotAvailable || error.raw_os_error() == Some(libc::EAFNOSUPPORT)
}

pub struct PreviewExposure {
    access: Arc<PreviewAccess>,
    frontend: PreviewPort,
    frontend_other: Vec<PreviewPort>,
    published: Vec<PreviewPort>,
}

pub struct PreviewForwarders {
    pub frontend: PreviewForwarder,
    pub published: Vec<PreviewForwarder>,
}

impl PreviewExposure {
    pub fn private() -> Result<Self> {
        let frontend = PreviewPort::bind(OS_ASSIGNED_PORT)?;
        let access = PreviewAccess::new(ADDRESS_HOST, &[], vec![frontend.port])?;
        Ok(Self { access, frontend, frontend_other: Vec::new(), published: Vec::new() })
    }

    pub fn expected(frontend_port: u16, services: &[PreviewServicePort]) -> Result<Self> {
        let mut own = PreviewPort::expected(frontend_port, FRONTEND_NAME)?.into_iter();
        let frontend = own.next().ok_or_else(failure)?;
        let mut ports = vec![frontend_port];
        let mut published = Vec::new();
        for service in services {
            if service.port == frontend_port {
                let service = service.service.clone();
                return Err(Error::PreviewPortUnavailable { port: frontend_port, service });
            }
            if !ports.contains(&service.port) {
                published.extend(PreviewPort::expected(service.port, &service.service)?);
                ports.push(service.port);
            }
        }
        let access = PreviewAccess::new(NAMED_HOST, OTHER_NAMED_HOSTS, ports)?;
        Ok(Self { access, frontend, frontend_other: own.collect(), published })
    }

    pub fn serve(self, backend: &Arc<BackendHandle>, guest_port: u16) -> Result<PreviewForwarders> {
        let frontend_origin = self.access.origin(self.frontend.port);
        let mut published = self
            .published
            .into_iter()
            .map(|port| {
                let target = port.port;
                let trusted = Some(frontend_origin.clone());
                let access = Arc::clone(&self.access);
                PreviewForwarder::serve(Arc::clone(backend), port, target, (access, trusted))
            })
            .collect::<Result<Vec<_>>>()?;
        for port in self.frontend_other {
            let access = (Arc::clone(&self.access), None);
            published.push(PreviewForwarder::serve(Arc::clone(backend), port, guest_port, access)?);
        }
        let access = (Arc::clone(&self.access), None);
        let frontend =
            PreviewForwarder::serve(Arc::clone(backend), self.frontend, guest_port, access)?;
        Ok(PreviewForwarders { frontend, published })
    }
}

struct ForwardTarget {
    port: u16,
    guest_port: u16,
    policy: String,
    trusted_origin: Option<String>,
}

struct ConnectionSlot {
    stream: TcpStream,
    last_activity: Instant,
    established: bool,
}

#[derive(Clone, Copy)]
enum RequestBody {
    None,
    Length(u64),
    Chunked,
    Upgrade,
}

pub struct PreviewForwarder {
    port: u16,
    backend: Arc<BackendHandle>,
    guest_port: u16,
    access: Arc<PreviewAccess>,
    stopping: Arc<AtomicBool>,
    connections: Arc<Mutex<BTreeMap<usize, ConnectionSlot>>>,
    wake: UnixStream,
    thread: Option<JoinHandle<()>>,
}

impl PreviewForwarder {
    pub fn start(backend: Arc<BackendHandle>, guest_port: u16) -> Result<Self> {
        let exposure = PreviewExposure::private()?;
        Self::serve(backend, exposure.frontend, guest_port, (exposure.access, None))
    }

    fn serve(
        backend: Arc<BackendHandle>,
        port: PreviewPort,
        guest_port: u16,
        (access, trusted_origin): (Arc<PreviewAccess>, Option<String>),
    ) -> Result<Self> {
        if guest_port == 0 {
            return Err(failure());
        }
        let PreviewPort { listener, port } = port;
        let policy = access.policy(port);
        let target = Arc::new(ForwardTarget { port, guest_port, policy, trusted_origin });
        listener.set_nonblocking(true).map_err(|_| failure())?;
        let (wake, thread_wake) = UnixStream::pair().map_err(|_| failure())?;
        let thread_wake = Arc::new(thread_wake);
        let stopping = Arc::new(AtomicBool::new(false));
        let connections: Arc<Mutex<BTreeMap<usize, ConnectionSlot>>> =
            Arc::new(Mutex::new(BTreeMap::new()));
        let thread_stop = Arc::clone(&stopping);
        let thread_connections = Arc::clone(&connections);
        let thread_admission = Arc::new(Mutex::new(()));
        let thread_access = Arc::clone(&access);
        let thread_backend = Arc::clone(&backend);
        let thread = thread::Builder::new()
            .name("gitvane-preview-forward".to_owned())
            .spawn(move || {
                let run = || -> Result<()> {
                    let next_id = AtomicUsize::new(0);
                    while !thread_stop.load(Ordering::Acquire) {
                        let (mut client, _) = match listener.accept() {
                            Ok(client) => client,
                            Err(error) if error.kind() == ErrorKind::WouldBlock => {
                                if !wait_socket(
                                    listener.as_raw_fd(),
                                    &thread_wake,
                                    libc::POLLIN,
                                    None,
                                )? {
                                    break;
                                }
                                continue;
                            }
                            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
                            Err(_) => return Err(failure()),
                        };
                        if client.set_nonblocking(false).is_err() {
                            continue;
                        }
                        let id = next_id.fetch_add(1, Ordering::AcqRel);
                        let close_handle = match client.try_clone() {
                            Ok(handle) => handle,
                            Err(_) => continue,
                        };
                        let mut registered = thread_connections.lock().map_err(|_| failure())?;
                        if thread_stop.load(Ordering::Acquire) {
                            break;
                        }
                        if registered.len() >= MAX_CONNECTIONS + MAX_PENDING_CONNECTIONS {
                            drop(registered);
                            let _ = write_bad_gateway(&mut client);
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
                        let slot = RegisteredConnection {
                            id,
                            connections: Arc::clone(&thread_connections),
                            stopping: Arc::clone(&thread_stop),
                            serial: Arc::clone(&thread_admission),
                            wake: Arc::clone(&thread_wake),
                        };
                        let connection_backend = Arc::clone(&thread_backend);
                        let connection_access = Arc::clone(&thread_access);
                        let connection_target = Arc::clone(&target);
                        if thread::Builder::new()
                            .name("gitvane-preview-connection".to_owned())
                            .spawn(move || {
                                if !slot.stopping.load(Ordering::Acquire) {
                                    let _ = forward(
                                        client,
                                        &connection_backend,
                                        &connection_target,
                                        &connection_access,
                                        &slot,
                                    );
                                }
                            })
                            .is_err()
                        {
                            continue;
                        }
                    }
                    Ok(())
                };
                if run().is_err() {
                    thread_stop.store(true, Ordering::Release);
                }
            })
            .map_err(|_| failure())?;
        Ok(Self {
            port,
            backend,
            guest_port,
            access,
            stopping,
            connections,
            wake,
            thread: Some(thread),
        })
    }

    pub fn endpoint(&self) -> String {
        self.access.origin(self.port)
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
        *self.access.capability.bootstrap_token.lock().map_err(|_| failure())? =
            Some(token.clone());
        Ok(format!("{}{BOOTSTRAP_PATH}{token}", self.endpoint()))
    }

    pub fn probe(&self, route: &str, output: &dyn Fn() -> Option<u64>) -> Result<()> {
        if !route.starts_with('/') || route.contains('\r') || route.contains('\n') {
            return Err(failure());
        }
        let started = Instant::now();
        let mut heard = (started, 0);
        while self.probe_once(route).is_err() {
            let received = output().ok_or_else(failure)?;
            if received != heard.1 {
                heard = (Instant::now(), received);
            }
            if heard.0.elapsed() >= PROBE_QUIET_LIMIT || started.elapsed() >= PROBE_LIMIT {
                return Err(failure());
            }
            thread::sleep(PROBE_INTERVAL);
        }
        Ok(())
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
        set_guest_read_timeout(&*guest, PROBE_TIMEOUT)?;
        let deadline = Instant::now() + PROBE_TIMEOUT;
        let in_time = || Instant::now() < deadline;
        let mut status = String::new();
        BufReader::new(Gated { inner: guest, open: &in_time })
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
        let wake = self.wake.shutdown(Shutdown::Both).map_err(|_| failure());
        let closed = close_connections(&self.connections);
        let joined = match self.thread.take() {
            Some(handle) => handle.join().map_err(|_| failure()),
            None => Ok(()),
        };
        wake.and(closed).and(joined)
    }
}

impl Drop for PreviewForwarder {
    fn drop(&mut self) {
        self.stopping.store(true, Ordering::Release);
        let _ = self.wake.shutdown(Shutdown::Both);
        let _ = close_connections(&self.connections);
    }
}

struct RegisteredConnection {
    id: usize,
    connections: Arc<Mutex<BTreeMap<usize, ConnectionSlot>>>,
    stopping: Arc<AtomicBool>,
    serial: Arc<Mutex<()>>,
    wake: Arc<UnixStream>,
}

impl Drop for RegisteredConnection {
    fn drop(&mut self) {
        match self.connections.lock() {
            Ok(mut connections) => {
                if let Some(slot) = connections.remove(&self.id) {
                    let _ = slot.stream.shutdown(Shutdown::Both);
                }
            }
            Err(_) => self.stopping.store(true, Ordering::Release),
        }
    }
}

fn close_connections(connections: &Mutex<BTreeMap<usize, ConnectionSlot>>) -> Result<()> {
    let mut connections = connections.lock().map_err(|_| failure())?;
    let mut result = Ok(());
    for slot in std::mem::take(&mut *connections).into_values() {
        result = result.and(slot.stream.shutdown(Shutdown::Both).map_err(|_| failure()));
    }
    result
}

fn record_activity(connections: &Mutex<BTreeMap<usize, ConnectionSlot>>, id: usize) -> Result<()> {
    let mut connections = connections.lock().map_err(|_| failure())?;
    let slot = connections.get_mut(&id).ok_or_else(failure)?;
    slot.last_activity = Instant::now();
    Ok(())
}

fn established_streams(connections: &BTreeMap<usize, ConnectionSlot>, id: usize) -> usize {
    connections.iter().filter(|(candidate, slot)| **candidate != id && slot.established).count()
}

fn admit_authenticated_connection(
    connections: &Mutex<BTreeMap<usize, ConnectionSlot>>,
    id: usize,
    client: &TcpStream,
    wake: &UnixStream,
    stopping: &AtomicBool,
) -> Result<()> {
    let established_at_capacity = {
        let connections = connections.lock().map_err(|_| failure())?;
        established_streams(&connections, id) >= MAX_CONNECTIONS
    };
    if established_at_capacity {
        let deadline = Some(Instant::now() + ADMISSION_DISCONNECT_GRACE);
        if wait_socket(client.as_raw_fd(), wake, libc::POLLHUP, deadline)?
            && !client_disconnected(client)?
        {
            wait_socket(-1, wake, libc::POLLHUP, deadline)?;
        }
    }
    let mut connections = connections.lock().map_err(|_| failure())?;
    if !connections.contains_key(&id)
        || stopping.load(Ordering::Acquire)
        || client_disconnected(client)?
    {
        return Err(failure());
    }
    if established_streams(&connections, id) >= MAX_CONNECTIONS {
        let oldest = connections
            .iter()
            .filter(|(candidate, slot)| **candidate != id && slot.established)
            .min_by_key(|(candidate, slot)| (slot.last_activity, **candidate))
            .map(|(candidate, _)| *candidate)
            .ok_or_else(failure)?;
        let slot = connections.remove(&oldest).ok_or_else(failure)?;
        let _ = slot.stream.shutdown(Shutdown::Both);
    }
    let slot = connections.get_mut(&id).ok_or_else(failure)?;
    slot.last_activity = Instant::now();
    slot.established = true;
    Ok(())
}

pub(super) struct Gated<'a, R> {
    pub(super) inner: R,
    pub(super) open: &'a dyn Fn() -> bool,
}

impl<R: Read> Read for Gated<'_, R> {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if !(self.open)() {
            return Err(std::io::ErrorKind::ConnectionAborted.into());
        }
        self.inner.read(buffer)
    }
}

pub(super) fn set_guest_read_timeout(stream: &dyn VmStream, timeout: Duration) -> Result<()> {
    set_guest_timeout(stream, libc::SO_RCVTIMEO, timeout)
}

pub(super) fn set_guest_timeout(
    stream: &dyn VmStream,
    direction: libc::c_int,
    timeout: Duration,
) -> Result<()> {
    let descriptor = guest_descriptor(stream)?;
    let value = libc::timeval {
        tv_sec: timeout.as_secs().try_into().map_err(|_| failure())?,
        tv_usec: u64::from(timeout.subsec_micros().max(1)).try_into().map_err(|_| failure())?,
    };
    let result = unsafe {
        libc::setsockopt(
            descriptor,
            libc::SOL_SOCKET,
            direction,
            (&raw const value).cast(),
            std::mem::size_of::<libc::timeval>() as libc::socklen_t,
        )
    };
    let shut_down_by_peer =
        result != 0 && std::io::Error::last_os_error().raw_os_error() == Some(libc::EINVAL);
    if result == 0 || shut_down_by_peer { Ok(()) } else { Err(failure()) }
}

fn guest_descriptor(stream: &dyn VmStream) -> Result<std::os::fd::RawFd> {
    if let Some(socket) = stream.as_any().downcast_ref::<UnixStream>() {
        Ok(socket.as_raw_fd())
    } else {
        stream.as_any().downcast_ref::<std::fs::File>().map(AsRawFd::as_raw_fd).ok_or_else(failure)
    }
}

fn shutdown_guest_stream(stream: &dyn VmStream) -> Result<()> {
    let result = unsafe { libc::shutdown(guest_descriptor(stream)?, libc::SHUT_RDWR) };
    if result == 0 { Ok(()) } else { Err(failure()) }
}

fn client_disconnected(client: &TcpStream) -> Result<bool> {
    let mut descriptor = libc::pollfd { fd: client.as_raw_fd(), events: libc::POLLHUP, revents: 0 };
    loop {
        let ready = unsafe { libc::poll(&mut descriptor, 1, 0) };
        if ready >= 0 {
            #[cfg(target_os = "linux")]
            let closed = libc::POLLHUP | libc::POLLERR | libc::POLLNVAL;
            #[cfg(target_os = "macos")]
            let closed = libc::POLLERR | libc::POLLNVAL;
            return Ok(client.take_error().map_err(|_| failure())?.is_some()
                || descriptor.revents & closed != 0);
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

fn authorized_request(
    head: &str,
    PreviewAccess { capability, cookies, .. }: &PreviewAccess,
    trusted_origin: Option<&str>,
) -> Result<Option<String>> {
    let (first, headers) = parse_head(head, false)?;
    if headers.iter().any(|(name, _)| name.eq_ignore_ascii_case(SERVICE_WORKER_HEADER)) {
        return Err(failure());
    }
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
    let trusted = trusted_origin.is_some_and(|expected| {
        headers
            .iter()
            .any(|(name, value)| name.eq_ignore_ascii_case("origin") && *value == expected)
    });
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
            let Some((cookie_name, cookie_value)) = cookie.split_once('=') else { continue };
            if cookie_name == capability.cookie_name {
                if valid {
                    return Err(failure());
                }
                valid = constant_time_match(&capability.cookie_token, cookie_value);
                if !valid && !trusted {
                    return Err(failure());
                }
            } else if !cookie_name.starts_with(CAPABILITY_COOKIE)
                && cookies.holds(cookie_name, cookie_value)?
            {
                remaining_cookies.push(cookie);
            }
        }
    }
    if !valid && !trusted {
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
        if stopping.load(Ordering::Acquire) || client_disconnected(client)? {
            return Ok(());
        }
        match source.read(&mut bytes) {
            Ok(0) => return Ok(()),
            Ok(read) => {
                client.write_all(&bytes[..read]).map_err(|_| failure())?;
                record_activity(connections, id)?;
            }
            Err(error)
                if matches!(
                    error.kind(),
                    ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                ) => {}
            Err(_) => return Err(failure()),
        }
    }
}

fn forward(
    mut client: TcpStream,
    backend: &BackendHandle,
    target: &ForwardTarget,
    access: &PreviewAccess,
    admission: &RegisteredConnection,
) -> Result<()> {
    let connections = &admission.connections;
    let stopping = &*admission.stopping;
    let id = admission.id;
    let request_head = match read_head(&mut client, |stream, remaining| {
        stream.set_read_timeout(Some(remaining)).map_err(|_| failure())
    }) {
        Ok(head) => head,
        Err(error) => {
            let _ = client.write_all(BAD_REQUEST_RESPONSE);
            return Err(error);
        }
    };
    let request_head = match authorized_request(
        &request_head,
        access,
        target.trusted_origin.as_deref(),
    ) {
        Ok(Some(head)) => head,
        Ok(None) => {
            write!(client, "HTTP/1.1 302 Found\r\nSet-Cookie: {}={}; HttpOnly; SameSite=Strict; Path=/\r\nLocation: /\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nContent-Length: 0\r\nConnection: close\r\n\r\n", access.capability.cookie_name, access.capability.cookie_token)
                .map_err(|_| failure())?;
            return Ok(());
        }
        Err(error) => {
            if let Some(location) = access.canonical_location(&request_head, target.port) {
                write!(client, "HTTP/1.1 307 Temporary Redirect\r\nLocation: {location}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                    .map_err(|_| failure())?;
                return Ok(());
            }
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
            write_bad_gateway(&mut client)?;
            return Err(error);
        }
    };
    if guest.write_all(&target.guest_port.to_be_bytes()).is_err()
        || guest.write_all(request_head.as_bytes()).is_err()
    {
        write_bad_gateway(&mut client)?;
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
    let csp = &target.policy;
    let response_result = (|| -> Result<()> {
        let mut informational_heads = 0;
        loop {
            let response_head = match read_head(&mut guest_reader, |stream, remaining| {
                set_guest_read_timeout(&**stream, remaining)
            }) {
                Ok(head) if parse_head(&head, true).is_ok() => head,
                _ => {
                    let _ = write_bad_gateway(&mut client);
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
                write_bad_gateway(&mut client)?;
                return Err(failure());
            }
            let informational = (HTTP_INFORMATIONAL_START..HTTP_SUCCESS_START).contains(&code)
                && code != HTTP_SWITCHING_PROTOCOLS;
            if informational {
                informational_heads += 1;
                if informational_heads > MAX_INFORMATIONAL_HEADS {
                    write_bad_gateway(&mut client)?;
                    return Err(failure());
                }
            }
            let mut response = format!("{status_line}\r\n");
            for (name, value) in headers {
                if name.eq_ignore_ascii_case("set-cookie") {
                    access.cookies.record(value)?;
                }
                if !WITHHELD_RESPONSE_HEADERS.iter().any(|held| name.eq_ignore_ascii_case(held)) {
                    response.push_str(name);
                    response.push_str(": ");
                    response.push_str(value);
                    response.push_str("\r\n");
                }
            }
            response.push_str(&format!(
                "Content-Security-Policy: {csp}\r\nCache-Control: no-store\r\n\r\n"
            ));
            if informational {
                client.write_all(response.as_bytes()).map_err(|_| failure())?;
                continue;
            }
            client.write_all(response.as_bytes()).map_err(|_| failure())?;
            let _admission = admission.serial.lock().map_err(|_| failure())?;
            admit_authenticated_connection(connections, id, &client, &admission.wake, stopping)?;
            break;
        }
        set_guest_read_timeout(&*guest_reader, RESPONSE_READ_TIMEOUT)?;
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
