use std::path::PathBuf;

use shared_errors::{Error, HostLayer, MicroVmRefusal};
use shared_types::preview::PreviewUnavailable;

pub struct PreviewHostPaths {
    pub app_data: PathBuf,
    pub resources: Option<PathBuf>,
}

pub fn preview_preflight(host: &PreviewHostPaths) -> Vec<PreviewUnavailable> {
    let mut checks = vec![(
        PreviewUnavailable::ScratchDisk,
        crate::agent_run_microvm::check_scratch_root(&host.app_data),
    )];
    #[cfg(not(target_os = "linux"))]
    checks.push((
        PreviewUnavailable::Sidecars,
        host.resources.as_ref().map(|_| ()).ok_or(Error::MicroVmRefused {
            stage: shared_errors::MicroVmStage::Artifact,
            reason: MicroVmRefusal::MissingSidecar,
        }),
    ));
    #[cfg(target_os = "linux")]
    {
        use agents::microvm::linux::{RealLinuxHost, check_pidfd_support};
        checks.extend([
            (PreviewUnavailable::Kvm, RealLinuxHost.check_kvm()),
            (PreviewUnavailable::UserNamespaces, RealLinuxHost.check_user_namespace()),
            (PreviewUnavailable::Isolation, check_pidfd_support()),
            match crate::agent_run_microvm::linux_sidecars(host.resources.as_deref()) {
                Ok(sidecars) => {
                    (PreviewUnavailable::Isolation, sidecars.check_confinement().map(drop))
                }
                Err(error) => (PreviewUnavailable::Sidecars, Err(error)),
            },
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
            Err(Error::MicroVmRefused {
                reason: MicroVmRefusal::HostLayerMissing(HostLayer::AppArmorProfiles),
                ..
            }) => Some(PreviewUnavailable::AppArmor),
            Err(Error::MicroVmRefused { reason: MicroVmRefusal::HostLayerMissing(_), .. }) => {
                Some(PreviewUnavailable::Isolation)
            }
            Err(_) => Some(condition),
        })
        .collect()
}
