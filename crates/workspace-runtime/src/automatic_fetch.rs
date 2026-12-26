use shared_errors::{AutomaticFetchRefusal, Error, ErrorClass};
use shared_types::automatic_fetch::{AutomaticFetchSettings, FetchScope};
use std::path::{Path, PathBuf};

pub const FETCH_SPREAD_SECONDS: i64 = 30;
const MAX_IN_FLIGHT: usize = 2;
const MAX_BACKOFF_SHIFT: u32 = 6;
pub const MAX_BACKOFF_SECONDS: i64 = 3_600;
const HOST_KEY_ERROR: &str = "transport_host_key";
const UNREACHED_ERRORS: [&str; 3] =
    ["transport_dns", "transport_unreachable", "transport_connection_refused"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NetworkMetering {
    Metered,
    NotMetered,
    Unknown,
}

#[cfg(target_os = "linux")]
pub fn network_metering() -> NetworkMetering {
    use dbus::blocking::Connection;
    use dbus::blocking::stdintf::org_freedesktop_dbus::Properties;
    use std::time::Duration;

    const DESTINATION: &str = "org.freedesktop.NetworkManager";
    const PATH: &str = "/org/freedesktop/NetworkManager";
    const PROPERTY: &str = "Metered";
    const TIMEOUT: Duration = Duration::from_secs(1);
    const YES: u32 = 1;
    const NO: u32 = 2;
    const GUESS_YES: u32 = 3;
    const GUESS_NO: u32 = 4;

    let metered = Connection::new_system().and_then(|connection| {
        connection.with_proxy(DESTINATION, PATH, TIMEOUT).get::<u32>(DESTINATION, PROPERTY)
    });
    match metered {
        Ok(YES | GUESS_YES) => NetworkMetering::Metered,
        Ok(NO | GUESS_NO) => NetworkMetering::NotMetered,
        Ok(_) => NetworkMetering::Unknown,
        Err(error) => {
            tracing::debug!(%error, "automatic fetch network metering unavailable");
            NetworkMetering::Unknown
        }
    }
}

#[cfg(target_os = "macos")]
pub fn network_metering() -> NetworkMetering {
    use block2::{Block, RcBlock};
    use std::ffi::c_void;
    use std::sync::mpsc;
    use std::time::Duration;

    const TIMEOUT: Duration = Duration::from_secs(1);
    const DEFAULT_PRIORITY: isize = 0;
    const NO_FLAGS: usize = 0;

    #[link(name = "Network", kind = "framework")]
    unsafe extern "C" {
        fn nw_path_monitor_create() -> *mut c_void;
        fn nw_path_monitor_set_queue(monitor: *mut c_void, queue: *mut c_void);
        fn nw_path_monitor_set_update_handler(
            monitor: *mut c_void,
            handler: &Block<dyn Fn(*mut c_void)>,
        );
        fn nw_path_monitor_start(monitor: *mut c_void);
        fn nw_path_monitor_cancel(monitor: *mut c_void);
        fn nw_path_is_expensive(path: *mut c_void) -> bool;
        fn nw_path_is_constrained(path: *mut c_void) -> bool;
        fn nw_release(object: *mut c_void);
        fn dispatch_get_global_queue(priority: isize, flags: usize) -> *mut c_void;
    }

    let (sender, receiver) = mpsc::channel();
    let handler = RcBlock::new(move |path: *mut c_void| {
        let metered = unsafe { nw_path_is_expensive(path) || nw_path_is_constrained(path) };
        if sender.send(metered).is_err() {
            tracing::debug!("automatic fetch network metering answered late");
        }
    });
    let monitor = unsafe { nw_path_monitor_create() };
    if monitor.is_null() {
        return NetworkMetering::Unknown;
    }
    unsafe {
        nw_path_monitor_set_queue(monitor, dispatch_get_global_queue(DEFAULT_PRIORITY, NO_FLAGS));
        nw_path_monitor_set_update_handler(monitor, &handler);
        nw_path_monitor_start(monitor);
    }
    let answer = receiver.recv_timeout(TIMEOUT);
    unsafe {
        nw_path_monitor_cancel(monitor);
        nw_release(monitor);
    }
    match answer {
        Ok(true) => NetworkMetering::Metered,
        Ok(false) => NetworkMetering::NotMetered,
        Err(error) => {
            tracing::debug!(%error, "automatic fetch network metering unavailable");
            NetworkMetering::Unknown
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub fn network_metering() -> NetworkMetering {
    NetworkMetering::Unknown
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RemoteFetchState {
    pub last_start: Option<i64>,
    pub last_success: Option<i64>,
    pub last_failure: Option<i64>,
    pub last_error: Option<String>,
    pub failures: u32,
    pub blocked: bool,
    pub running: bool,
    pub refused: Option<AutomaticFetchRefusal>,
    pub asked: Option<String>,
    pub consented: bool,
}

impl RemoteFetchState {
    pub fn succeed(&mut self, at: i64) {
        self.last_success = Some(at);
        self.last_error = None;
        self.refused = None;
        self.failures = 0;
        self.blocked = false;
    }

    pub fn finish(&mut self, now: i64, result: std::result::Result<(), &Error>) -> bool {
        let was_blocked = self.blocked;
        self.running = false;
        match result {
            Ok(_) => self.succeed(now),
            Err(error) => {
                self.last_failure = Some(now);
                self.last_error = Some(error.to_string());
                if let Error::AutomaticFetchRefused { reason, .. } = error {
                    return self.refused.replace(*reason) != Some(*reason);
                }
                if let Error::AutomaticFetchAsks { question, .. } = error {
                    let asked = self.asked.replace(question.digest.clone());
                    return asked.as_ref() != Some(&question.digest);
                }
                if error.class() != ErrorClass::Busy {
                    self.failures = self.failures.saturating_add(1);
                    self.blocked |= error.class() == ErrorClass::Credential
                        || error.code() == HOST_KEY_ERROR
                        || (self.consented && !UNREACHED_ERRORS.contains(&error.code()));
                }
            }
        }
        self.blocked && !was_blocked
    }
}

pub fn next_fetch(
    now: i64,
    network: NetworkMetering,
    settings: &AutomaticFetchSettings,
    remotes: &[(PathBuf, String, RemoteFetchState)],
    active: Option<&Path>,
    open_tabs: &[PathBuf],
) -> Option<usize> {
    if network == NetworkMetering::Metered
        || settings.scope == FetchScope::Off
        || remotes.iter().filter(|(_, _, state)| state.running).count() >= MAX_IN_FLIGHT
        || remotes
            .iter()
            .filter_map(|(_, _, state)| state.last_start)
            .max()
            .is_some_and(|last| now.saturating_sub(last) < FETCH_SPREAD_SECONDS)
    {
        return None;
    }
    remotes
        .iter()
        .enumerate()
        .filter(|(_, (path, _, state))| {
            let eligible = match settings.scope {
                FetchScope::Off => false,
                FetchScope::Active => active == Some(path.as_path()),
                FetchScope::All => open_tabs.contains(path),
            };
            let wait = settings
                .interval
                .seconds()
                .saturating_mul(1_i64 << state.failures.min(MAX_BACKOFF_SHIFT))
                .min(MAX_BACKOFF_SECONDS);
            let last = state.last_success.into_iter().chain(state.last_failure).max();
            eligible
                && !state.blocked
                && !state.running
                && last.is_none_or(|last| now.saturating_sub(last) >= wait)
        })
        .min_by_key(|(_, (_, _, state))| state.last_start)
        .map(|(index, _)| index)
}
