use shared_types::remote_connect::SSH_CONFIG_PORT;
use tokio::process::Command;

pub(crate) const HARDENED_SSH_ARGUMENTS: [&str; 21] = [
    "-T",
    "-o",
    "StrictHostKeyChecking=yes",
    "-o",
    "BatchMode=yes",
    "-o",
    "UpdateHostKeys=no",
    "-o",
    "ForwardAgent=no",
    "-o",
    "ForwardX11=no",
    "-o",
    "ControlMaster=no",
    "-o",
    "ControlPath=none",
    "-o",
    "PermitLocalCommand=no",
    "-o",
    "RemoteCommand=none",
    "-o",
    "ForkAfterAuthentication=no",
];

pub(crate) fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

pub(crate) fn add_port(command: &mut Command, port: u16) {
    if port != SSH_CONFIG_PORT {
        command.arg("-p").arg(port.to_string());
    }
}

pub(crate) fn add_pinned_host(command: &mut Command, host: &str) {
    command.arg("-o").arg(format!("HostName={host}"));
    command.arg("-o").arg(format!("HostKeyAlias={host}"));
}
