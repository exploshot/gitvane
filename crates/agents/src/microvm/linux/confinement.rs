use std::io;

use shared_errors::{Error, HostLayer, MicroVmRefusal, MicroVmStage, Result};
use shared_types::sidecar_manifest::SidecarName;

const APPARMOR_ENABLED: &str = "/sys/module/apparmor/parameters/enabled";
const APPARMOR_ON: &str = "Y";
const APPARMOR_OFF: &str = "N";
const CLOUD_HYPERVISOR_LABEL: &str = "gitvane-cloud-hypervisor (enforce)";
const VIRTIOFSD_LABEL: &str = "gitvane-virtiofsd (enforce)";
const LANDLOCK_VERSION_QUERY: libc::c_uint = 1;
const LANDLOCK_MINIMUM_ABI: i64 = 3;
const USER_NAMESPACE_LIMIT: &str = "/proc/sys/user/max_user_namespaces";
const USER_NAMESPACE_SWITCH: &str = "/proc/sys/kernel/unprivileged_userns_clone";
const SYSCTL_OFF: &str = "0";
const PROCESS_NAMESPACES: &str = "NSpid:";
const SECCOMP: &str = "Seccomp:";
const SECCOMP_FILTER: &str = "2";
const NO_NEW_PRIVILEGES: &str = "NoNewPrivs:";
const SET: &str = "1";
const VMM_THREAD: &str = "vmm";
const NAMESPACE_ROOT: &str = "0";
const SINGLE_ID: &str = "1";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostConfinement {
    AppArmor,
    Landlock,
}

impl HostConfinement {
    pub fn detect() -> Result<Self> {
        Self::select(host_apparmor_active()?, landlock_abi())
    }

    pub fn select(apparmor: bool, landlock_abi: i64) -> Result<Self> {
        if apparmor {
            Ok(Self::AppArmor)
        } else if landlock_abi >= LANDLOCK_MINIMUM_ABI {
            Ok(Self::Landlock)
        } else {
            Err(layer_missing(HostLayer::Landlock))
        }
    }

    pub fn check_label(self, program: SidecarName, label: &str) -> Result<()> {
        let expected = match program {
            SidecarName::CloudHypervisor => CLOUD_HYPERVISOR_LABEL,
            SidecarName::Virtiofsd => VIRTIOFSD_LABEL,
        };
        if self == Self::AppArmor && label.trim_end() != expected {
            return Err(layer_missing(HostLayer::AppArmorProfiles));
        }
        Ok(())
    }

    pub(super) fn check_process(self, program: SidecarName, pid: u32) -> Result<()> {
        if self == Self::Landlock {
            return Ok(());
        }
        let label = std::fs::read_to_string(format!("/proc/{pid}/attr/current"))
            .map_err(|_| layer_missing(HostLayer::AppArmorProfiles))?;
        self.check_label(program, &label)
    }

    pub fn vmm_confined(self, leader_status: &str, vmm_status: &str) -> bool {
        status_field(vmm_status, SECCOMP) == Some(SECCOMP_FILTER)
            && (self == Self::AppArmor
                || status_field(leader_status, NO_NEW_PRIVILEGES) == Some(SET))
    }

    pub(super) fn vmm_ready(self, pid: u32) -> Result<bool> {
        let unreadable = |_| layer_missing(HostLayer::VmmFilter);
        let Some(leader) = read_process(format!("/proc/{pid}/status")).map_err(unreadable)? else {
            return Ok(false);
        };
        for task in std::fs::read_dir(format!("/proc/{pid}/task")).map_err(unreadable)? {
            let task = task.map_err(unreadable)?.path();
            let name = read_process(task.join("comm")).map_err(unreadable)?;
            let status = read_process(task.join("status")).map_err(unreadable)?;
            if let Some((name, status)) = name.zip(status)
                && name.trim_end() == VMM_THREAD
            {
                return Ok(self.vmm_confined(&leader, &status));
            }
        }
        Ok(false)
    }
}

pub fn apparmor_active(enabled: io::Result<String>) -> Result<bool> {
    match enabled {
        Ok(enabled) if enabled.trim_end() == APPARMOR_ON => Ok(true),
        Ok(enabled) if enabled.trim_end() == APPARMOR_OFF => Ok(false),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Ok(_) | Err(_) => Err(layer_missing(HostLayer::AppArmorProfiles)),
    }
}

pub(super) fn host_apparmor_active() -> Result<bool> {
    apparmor_active(std::fs::read_to_string(APPARMOR_ENABLED))
}

fn landlock_abi() -> i64 {
    unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            std::ptr::null::<libc::c_void>(),
            0_usize,
            LANDLOCK_VERSION_QUERY,
        )
    }
}

pub fn user_namespaces_allowed(limit: io::Result<String>, switch: io::Result<String>) -> bool {
    let switched_on = match switch {
        Ok(switch) => switch.trim_end() != SYSCTL_OFF,
        Err(error) => error.kind() == io::ErrorKind::NotFound,
    };
    switched_on && limit.is_ok_and(|limit| limit.trim_end() != SYSCTL_OFF)
}

pub(super) fn host_user_namespaces_allowed() -> bool {
    user_namespaces_allowed(
        std::fs::read_to_string(USER_NAMESPACE_LIMIT),
        std::fs::read_to_string(USER_NAMESPACE_SWITCH),
    )
}

pub fn share_sandboxed(status: &str, uid_map: &str, uid: u32) -> bool {
    status_field(status, PROCESS_NAMESPACES).is_some_and(|ids| ids.split_whitespace().count() > 1)
        && status_field(status, SECCOMP) == Some(SECCOMP_FILTER)
        && uid_map.split_whitespace().eq([NAMESPACE_ROOT, &uid.to_string(), SINGLE_ID])
}

pub(super) fn share_ready(pid: u32) -> Result<bool> {
    let unreadable = |_| layer_missing(HostLayer::ShareSandbox);
    let children = read_process(format!("/proc/{pid}/task/{pid}/children")).map_err(unreadable)?;
    for child in children.iter().flat_map(|children| children.split_whitespace()) {
        let status = read_process(format!("/proc/{child}/status")).map_err(unreadable)?;
        let uid_map = read_process(format!("/proc/{child}/uid_map")).map_err(unreadable)?;
        if let Some((status, uid_map)) = status.zip(uid_map)
            && share_sandboxed(&status, &uid_map, unsafe { libc::geteuid() })
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn read_process(path: impl AsRef<std::path::Path>) -> io::Result<Option<String>> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error)
            if error.kind() == io::ErrorKind::NotFound
                || error.raw_os_error() == Some(libc::ESRCH) =>
        {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

fn status_field<'a>(status: &'a str, name: &str) -> Option<&'a str> {
    status.lines().find_map(|line| line.strip_prefix(name)).map(str::trim)
}

pub(super) fn layer_missing(layer: HostLayer) -> Error {
    Error::MicroVmRefused {
        stage: MicroVmStage::Preflight,
        reason: MicroVmRefusal::HostLayerMissing(layer),
    }
}
