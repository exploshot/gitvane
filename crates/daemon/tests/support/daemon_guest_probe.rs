use gitvane_core::agent_run_setup::{RunServiceIsolationProbe, guest_image_installed};
use shared_errors::{Error, MicroVmRefusal, MicroVmStage, Result};
use std::path::Path;
use std::sync::Arc;
use workspace_runtime::agent_run_microvm::{MicroVmBundle, configured_resource_limits};

struct InstalledFixtureProbe {
    digest: String,
}

impl RunServiceIsolationProbe for InstalledFixtureProbe {
    fn virtualization_available(&self) -> Result<()> {
        Ok(())
    }

    fn locate_bundle(&self, resources: &Path, app_data: &Path) -> Result<Option<MicroVmBundle>> {
        if !guest_image_installed(app_data)? {
            return Ok(None);
        }
        let limits = configured_resource_limits()?;
        let bundle = MicroVmBundle::locate_with_limits(resources, app_data, limits)?;
        if bundle.manifest_digest() != self.digest {
            return Err(invalid_fixture());
        }
        Ok(Some(bundle))
    }
}

fn invalid_fixture() -> Error {
    Error::MicroVmRefused {
        stage: MicroVmStage::Artifact,
        reason: MicroVmRefusal::InvalidGuestDigest,
    }
}

pub fn from_environment() -> Result<Option<Arc<dyn RunServiceIsolationProbe>>> {
    let Some(digest) = std::env::var_os(gitvane_daemon::TEST_GUEST_MANIFEST_DIGEST_ENV) else {
        return Ok(None);
    };
    let digest = digest.into_string().map_err(|_| invalid_fixture())?;
    Ok(Some(Arc::new(InstalledFixtureProbe { digest })))
}
