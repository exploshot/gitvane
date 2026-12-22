use std::path::PathBuf;

use shared_errors::{Error, MicroVmRefusal, Result};
use shared_types::preview::PreviewPrecondition;

pub trait PreviewPreflightHost {
    fn checks(&self) -> Vec<(PreviewPrecondition, Result<()>)>;
}

pub fn preview_preflight(host: &dyn PreviewPreflightHost) -> Result<Vec<PreviewPrecondition>> {
    let mut failures = Vec::new();
    for (condition, result) in host.checks() {
        match result {
            Ok(()) => {}
            Err(Error::MicroVmRefused { reason, .. }) => {
                let condition = match (condition, reason) {
                    (
                        PreviewPrecondition::GuestImage,
                        MicroVmRefusal::GuestLayerUnavailable | MicroVmRefusal::MissingGuestImage,
                    ) => PreviewPrecondition::GuestImage,
                    (PreviewPrecondition::GuestImage, _) => PreviewPrecondition::GuestImageInvalid,
                    (_, MicroVmRefusal::HypervisorUnavailable) => PreviewPrecondition::Hypervisor,
                    (condition, _) => condition,
                };
                failures.push(condition);
            }
            Err(error) => return Err(error),
        }
    }
    Ok(failures)
}

pub struct PreviewHostPaths {
    pub app_data: PathBuf,
    pub resources: Option<PathBuf>,
}

impl PreviewPreflightHost for PreviewHostPaths {
    fn checks(&self) -> Vec<(PreviewPrecondition, Result<()>)> {
        let mut checks = vec![
            (
                PreviewPrecondition::GuestImage,
                crate::guest_layers::base_manifest(&self.app_data).map(|_| ()),
            ),
            (
                PreviewPrecondition::Sidecars,
                crate::agent_run_microvm::check_preview_sidecars(self.resources.as_deref()),
            ),
            (
                PreviewPrecondition::ScratchDisk,
                crate::agent_run_microvm::check_scratch_root(&self.app_data).map(|_| ()),
            ),
        ];
        #[cfg(target_os = "linux")]
        {
            use agents::microvm::linux::{
                LinuxHost, RealLinuxHost, check_apparmor, check_pidfd_support,
            };

            checks.extend([
                (PreviewPrecondition::Kvm, RealLinuxHost.check_kvm()),
                (PreviewPrecondition::UserNamespaces, RealLinuxHost.check_user_namespace()),
                (PreviewPrecondition::AppArmor, check_apparmor(&RealLinuxHost).map(|_| ())),
                (PreviewPrecondition::Isolation, check_pidfd_support()),
            ]);
        }
        #[cfg(target_os = "macos")]
        checks.push((
            PreviewPrecondition::Entitlement,
            agents::microvm::backend::check_macos_virtualization_entitlement(),
        ));
        checks
    }
}
