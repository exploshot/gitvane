use shared_types::remote_host_specs::RemoteHostSpecs;

use super::{Listing, RefGroup, RefRowKind, RefRowView, RefSection, RefSectionKind};
use crate::copy;

const DAEMON_ROW_ID: &str = "remote-host:daemon";
const REPOSITORIES_ROW_ID: &str = "remote-host:repositories";
const SPECS_ROW_ID: &str = "remote-host:specs";
const UNAVAILABLE_ROW_ID: &str = "remote-host:unavailable";

#[derive(Debug, Clone)]
pub struct RemoteHostView {
    pub daemon_version: String,
    pub repositories: usize,
    pub specs: Option<Listing<RemoteHostSpecs>>,
}

#[derive(Debug, Clone)]
pub enum RemoteHostState {
    NoSession,
    Unavailable,
    Ready(RemoteHostView),
}

impl RemoteHostState {
    pub fn ready(&self) -> Option<&RemoteHostView> {
        match self {
            Self::Ready(host) => Some(host),
            Self::NoSession | Self::Unavailable => None,
        }
    }

    pub fn section(&self) -> Option<RefSection> {
        match self {
            Self::NoSession => None,
            Self::Unavailable => Some(host_section(vec![note(
                UNAVAILABLE_ROW_ID,
                copy::HOST_UNAVAILABLE.to_owned(),
            )])),
            Self::Ready(host) => Some(remote_host_section(host)),
        }
    }
}

fn host_section(rows: Vec<RefRowView>) -> RefSection {
    RefSection {
        kind: RefSectionKind::RemoteHost,
        groups: vec![RefGroup { heading: None, rows }],
        unavailable: false,
        loading: false,
        count: None,
    }
}

fn note(id: &str, label: String) -> RefRowView {
    RefRowView {
        id: id.to_owned(),
        kind: RefRowKind::HostNote,
        color: None,
        label,
        current: false,
        ahead: 0,
        behind: 0,
        readout: None,
        tooltip: None,
        meta: None,
    }
}

fn specs_label(specs: Option<&Listing<RemoteHostSpecs>>) -> String {
    match specs {
        None | Some(Listing::Pending) => copy::HOST_SPECS_UNKNOWN.to_owned(),
        Some(Listing::Listed(specs)) => {
            copy::host_specs(specs.cpu_count, specs.total_memory_bytes, &specs.os_kernel)
        }
        Some(Listing::Unavailable(_)) => copy::HOST_SPECS_UNAVAILABLE.to_owned(),
    }
}

pub fn remote_host_section(host: &RemoteHostView) -> RefSection {
    host_section(vec![
        note(DAEMON_ROW_ID, copy::host_daemon(&host.daemon_version)),
        note(REPOSITORIES_ROW_ID, copy::host_repositories(host.repositories)),
        note(SPECS_ROW_ID, specs_label(host.specs.as_ref())),
    ])
}
