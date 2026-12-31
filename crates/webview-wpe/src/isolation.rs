use std::collections::HashSet;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::{fs, process};

use webview_wire::PageUnavailable;

use crate::error::{Result, engine_error, system_error};

const BUBBLEWRAP: &str = env!("GITVANE_WEBVIEW_BWRAP");
const PROBE_ARGUMENTS: [&str; 8] =
    ["--ro-bind", "/", "/", "--proc", "/proc", "--dev", "/dev", "--unshare-all"];
const PROBE_COMMAND: [&str; 2] = [BUBBLEWRAP, "--version"];
const CONTAINER_MARKERS: [&str; 2] = [".flatpak-info", "run/.containerenv"];
const PROCESS_DIRECTORY: &str = "/proc";
const STATUS_FILE: &str = "stat";
const NETWORK_NAMESPACE: &str = "ns/net";
const PAGE_PROCESSES: [&str; 2] = ["WPEWebProcess", "WPEGPUProcess"];
const NO_SUCH_PROCESS: i32 = 3;
const ENDED_STATES: [&str; 2] = ["Z", "X"];

pub fn inside_container(root: &Path) -> Result<bool> {
    for marker in CONTAINER_MARKERS {
        if root.join(marker).try_exists().map_err(system_error("looking for a container"))? {
            return Ok(true);
        }
    }
    Ok(false)
}

pub fn probe_sandbox() -> Result<()> {
    let probe = Command::new(BUBBLEWRAP)
        .args(PROBE_ARGUMENTS)
        .args(PROBE_COMMAND)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    match probe {
        Ok(status) if status.success() => Ok(()),
        _ => Err(PageUnavailable::Sandbox.into()),
    }
}

pub fn require_page_isolation() -> Result<()> {
    isolation_result(page_network(Path::new(PROCESS_DIRECTORY), process::id())?)
}

// a page process that has not started yet, or just ended, is a
// crash, not an unavailable sandbox; only a page sharing the helper's own
// network namespace is actually unsandboxed.
pub fn isolation_result(network: PageNetwork) -> Result<()> {
    match network {
        PageNetwork::Own => Ok(()),
        PageNetwork::NoPage => Err(engine_error("the page process is not running")),
        PageNetwork::Shared => Err(PageUnavailable::Sandbox.into()),
    }
}

pub fn refuse_shared_network() -> Result<()> {
    match page_network(Path::new(PROCESS_DIRECTORY), process::id()) {
        Ok(PageNetwork::Own | PageNetwork::NoPage) => Ok(()),
        _ => Err(PageUnavailable::Sandbox.into()),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageNetwork {
    NoPage,
    Shared,
    Own,
}

struct Process {
    id: u32,
    parent: u32,
    name: String,
}

pub fn page_network(processes: &Path, helper: u32) -> Result<PageNetwork> {
    let list = system_error::<io::Error>("listing the processes");
    let mut running = Vec::new();
    for entry in fs::read_dir(processes).map_err(&list)? {
        let name = entry.map_err(&list)?.file_name();
        if let Some(id) = name.to_str().and_then(|name| name.parse().ok()) {
            running.extend(read_process(processes, id)?);
        }
    }
    let family = descendants(&running, helper);
    let own_network = network_of(processes, helper)?
        .ok_or(engine_error("the helper has no network namespace"))?;
    let mut network_seen = PageNetwork::NoPage;
    for page in running.iter().filter(|process| {
        family.contains(&process.id) && PAGE_PROCESSES.contains(&process.name.as_str())
    }) {
        match network_of(processes, page.id)? {
            Some(network) if network == own_network => return Ok(PageNetwork::Shared),
            Some(_) => network_seen = PageNetwork::Own,
            None => {}
        }
    }
    Ok(network_seen)
}

fn read_process(processes: &Path, id: u32) -> Result<Option<Process>> {
    let path = processes.join(id.to_string()).join(STATUS_FILE);
    let Some(status) = while_running(fs::read(path), "reading a process")? else {
        return Ok(None);
    };
    let status = String::from_utf8_lossy(&status);
    let parsed = status.split_once('(').and_then(|(_, rest)| {
        let (name, fields) = rest.rsplit_once(')')?;
        let mut fields = fields.split_whitespace();
        let state = fields.next()?.to_owned();
        let parent = fields.next()?.parse().ok()?;
        Some((state, Process { id, parent, name: name.to_owned() }))
    });
    let (state, process) = parsed.ok_or(engine_error("a process status is unreadable"))?;
    Ok((!ENDED_STATES.contains(&state.as_str())).then_some(process))
}

fn while_running<T>(outcome: io::Result<T>, what: &'static str) -> Result<Option<T>> {
    match outcome {
        Ok(value) => Ok(Some(value)),
        Err(error)
            if error.kind() == ErrorKind::NotFound
                || error.raw_os_error() == Some(NO_SUCH_PROCESS) =>
        {
            Ok(None)
        }
        Err(error) if error.kind() == ErrorKind::PermissionDenied => {
            Err(PageUnavailable::Sandbox.into())
        }
        Err(error) => Err(system_error(what)(error)),
    }
}

fn descendants(running: &[Process], ancestor: u32) -> HashSet<u32> {
    let mut family = HashSet::from([ancestor]);
    loop {
        let known = family.len();
        let children = running.iter().filter(|process| family.contains(&process.parent));
        let children: Vec<u32> = children.map(|process| process.id).collect();
        family.extend(children);
        if family.len() == known {
            family.remove(&ancestor);
            return family;
        }
    }
}

fn network_of(processes: &Path, id: u32) -> Result<Option<PathBuf>> {
    let path = processes.join(id.to_string()).join(NETWORK_NAMESPACE);
    while_running(fs::read_link(path), "reading a network namespace")
}
