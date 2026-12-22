use std::path::PathBuf;

use shared_errors::{Error, MicroVmRefusal};
use shared_types::preview::PreviewUnavailable;

pub struct PreviewHostPaths {
    pub app_data: PathBuf,
    pub resources: Option<PathBuf>,
}

pub fn preview_preflight(host: &PreviewHostPaths) -> Vec<PreviewUnavailable> {
    let mut checks = vec![
        (
            PreviewUnavailable::Sidecars,
            crate::agent_run_microvm::check_preview_sidecars(host.resources.as_deref()),
        ),
        (
            PreviewUnavailable::ScratchDisk,
            crate::agent_run_microvm::check_scratch_root(&host.app_data),
        ),
    ];
    #[cfg(target_os = "linux")]
    {
        use agents::microvm::linux::{
            LinuxHost, RealLinuxHost, check_apparmor, check_pidfd_support,
        };
        checks.extend([
            (PreviewUnavailable::Kvm, RealLinuxHost.check_kvm()),
            (PreviewUnavailable::UserNamespaces, RealLinuxHost.check_user_namespace()),
            (PreviewUnavailable::AppArmor, check_apparmor(&RealLinuxHost).map(|_| ())),
            (PreviewUnavailable::Isolation, check_pidfd_support()),
        ]);
    }
    #[cfg(target_os = "macos")]
    checks.push((
        PreviewUnavailable::Entitlement,
        agents::microvm::backend::check_macos_virtualization_entitlement(),
    ));
    checks
        .into_iter()
        .filter_map(|(condition, result)| match result {
            Ok(()) => None,
            Err(Error::MicroVmRefused {
                reason: MicroVmRefusal::HypervisorUnavailable, ..
            }) => Some(PreviewUnavailable::Hypervisor),
            Err(_) => Some(condition),
        })
        .collect()
}
