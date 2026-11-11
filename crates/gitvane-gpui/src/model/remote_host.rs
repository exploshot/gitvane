use shared_types::remote_host_specs::RemoteHostSpecs;

use super::{Listing, RefGroup, RefRowKind, RefRowView, RefSection, RefSectionKind};
use crate::copy;

const DAEMON_ROW_ID: &str = "remote-host:daemon";
const REPOSITORIES_ROW_ID: &str = "remote-host:repositories";
const SPECS_ROW_ID: &str = "remote-host:specs";

#[derive(Debug, Clone)]
pub struct RemoteHostView {
    pub daemon_version: String,
    pub repositories: usize,
    pub specs: Option<Listing<RemoteHostSpecs>>,
}

fn note(id: &str, label: String) -> RefRowView {
    RefRowView {
        id: id.to_owned(),
        kind: RefRowKind::HostNote,
        label,
        current: false,
        ahead: 0,
        behind: 0,
    }
}

fn specs_label(specs: Option<&Listing<RemoteHostSpecs>>) -> String {
    match specs {
        None => copy::HOST_SPECS_UNKNOWN.to_owned(),
        Some(Listing::Listed(specs)) => {
            copy::host_specs(specs.cpu_count, specs.total_memory_bytes, &specs.os_kernel)
        }
        Some(Listing::Unavailable(_)) => copy::HOST_SPECS_UNAVAILABLE.to_owned(),
    }
}

pub fn remote_host_section(host: &RemoteHostView) -> RefSection {
    RefSection {
        kind: RefSectionKind::RemoteHost,
        groups: vec![RefGroup {
            heading: None,
            rows: vec![
                note(DAEMON_ROW_ID, copy::host_daemon(&host.daemon_version)),
                note(REPOSITORIES_ROW_ID, copy::host_repositories(host.repositories)),
                note(SPECS_ROW_ID, specs_label(host.specs.as_ref())),
            ],
        }],
    }
}
