use super::*;

pub struct NativeSessionBackend;

pub(super) fn verify_session_artifacts(
    artifacts: &SessionArtifacts,
    architecture: shared_types::microvm::GuestArchitecture,
    manifest_digest: &str,
) -> Result<()> {
    #[cfg(target_os = "macos")]
    let _ = architecture;
    #[cfg(target_os = "macos")]
    if artifacts.sidecar_directory.is_some() || artifacts.runtime_directory.as_os_str().is_empty() {
        return Err(refused(MicroVmStage::Artifact, MicroVmRefusal::InvalidGuestDigest));
    }
    verify_file_hex(&artifacts.manifest, manifest_digest, artifacts.manifest_bytes, true)?;
    verify_file_digest(&artifacts.kernel, artifacts.kernel_sha256, artifacts.kernel_bytes)?;
    verify_file_digest(
        &artifacts.base_disk,
        artifacts.base_disk_sha256,
        artifacts.base_disk_bytes,
    )?;
    #[cfg(target_os = "linux")]
    {
        let directory = artifacts
            .sidecar_directory
            .as_ref()
            .ok_or_else(|| refused(MicroVmStage::Artifact, MicroVmRefusal::MissingSidecar))?;
        let digest = artifacts
            .sidecar_digest
            .as_ref()
            .ok_or_else(|| refused(MicroVmStage::Artifact, MicroVmRefusal::MissingSidecar))?;
        verify_file_hex(&directory.join(SIDECAR_MANIFEST), digest, MAX_MANIFEST_BYTES, false)
            .map_err(|_| refused(MicroVmStage::Artifact, MicroVmRefusal::SidecarDigestMismatch))?;
        crate::microvm::linux::LinuxSidecars::resolve_with_owner_policy(
            directory,
            architecture,
            artifacts.sidecar_owner_policy,
        )?;
    }
    Ok(())
}

impl SessionBackend for NativeSessionBackend {
    fn verify_artifacts(&self, spec: &SessionSpec) -> Result<()> {
        spec.artifacts
            .verify(spec.description.architecture, spec.description.guest_manifest_sha256())
    }

    fn verify_host(&self, spec: &SessionSpec) -> Result<()> {
        let host = shared_types::microvm::host_guest_architecture()
            .ok_or_else(|| refused(MicroVmStage::Preflight, MicroVmRefusal::WrongArchitecture))?;
        if spec.description.architecture != host {
            return Err(refused(MicroVmStage::Preflight, MicroVmRefusal::WrongArchitecture));
        }
        #[cfg(target_os = "macos")]
        crate::microvm::macos::check_virtualization_entitlement()?;
        #[cfg(target_os = "linux")]
        crate::microvm::linux::LinuxHost::check_kvm(&crate::microvm::linux::RealLinuxHost)?;
        Ok(())
    }

    fn verify_sandbox(&self, _spec: &SessionSpec) -> Result<()> {
        #[cfg(target_os = "linux")]
        crate::microvm::linux::LinuxHost::check_user_namespace(
            &crate::microvm::linux::RealLinuxHost,
        )?;
        Ok(())
    }

    fn launch(
        &self,
        spec: &mut SessionSpec,
        share: &WorktreeShare,
        scratch: &ScratchLayer,
    ) -> Result<BackendHandle> {
        #[cfg(target_os = "macos")]
        let launch_started = Instant::now();
        share.revalidate_for_mount()?;
        let plan = spec.prepare_device_plan(share, scratch)?;
        #[cfg(target_os = "linux")]
        {
            let directory =
                spec.artifacts.sidecar_directory.as_ref().ok_or_else(|| {
                    refused(MicroVmStage::Artifact, MicroVmRefusal::MissingSidecar)
                })?;
            let sidecars = crate::microvm::linux::LinuxSidecars::resolve_with_owner_policy(
                directory,
                spec.description.architecture,
                spec.artifacts.sidecar_owner_policy,
            )?;
            crate::microvm::backend::start_linux(
                &plan,
                &sidecars,
                &spec.artifacts.runtime_directory,
            )
        }
        #[cfg(target_os = "macos")]
        {
            crate::microvm::backend::start_macos(&plan, launch_started)
        }
    }

    fn recover(&self, record: &MicroVmRecord, _attempt: RunAttempt) -> Result<TeardownReport> {
        let id = &record.session.session_id;
        if record.run_fence == 0 {
            return Err(Error::MicroVmTeardown {
                session_id: id.clone(),
                residue: vec![
                    residue_item(ResidueKind::Record, id),
                    residue_item(ResidueKind::Overlay, id),
                ],
            });
        }
        if record.session.state == MicroVmState::Preparing {
            let launched = record.process_identity != format!("{RECORD_IDENTITY_PREFIX}{id}");
            if launched {
                #[cfg(target_os = "macos")]
                if !macos_process_exited(record, id)? {
                    return Err(macos_unproven_process(id));
                }
                #[cfg(not(target_os = "macos"))]
                return recover_platform(record, id);
            }
            recover_recorded_worktree(record, launched)?;
            let mut residue = Vec::new();
            let scratch_usage = scratch_usage(ScratchLayer::recorded_used_bytes(
                id,
                Path::new(&record.scratch_path),
            ));
            residue.extend(
                ScratchLayer::reclaim_recorded(id, Path::new(&record.scratch_path)).map_err(
                    |_| Error::MicroVmTeardown {
                        session_id: id.clone(),
                        residue: vec![residue_item(ResidueKind::Overlay, id)],
                    },
                )?,
            );
            return report_result(TeardownReport {
                session_id: id.clone(),
                scratch_usage,
                guest_stopped: true,
                sidecars_reaped: true,
                mounts_released: true,
                overlay_removed: residue.is_empty(),
                residue,
            });
        }
        recover_platform(record, id)
    }
}

pub fn native_virtualization_available() -> Result<()> {
    #[cfg(target_os = "macos")]
    crate::microvm::macos::check_virtualization_entitlement()?;
    #[cfg(target_os = "linux")]
    {
        crate::microvm::linux::LinuxHost::check_kvm(&crate::microvm::linux::RealLinuxHost)?;
        crate::microvm::linux::LinuxHost::check_user_namespace(
            &crate::microvm::linux::RealLinuxHost,
        )?;
    }
    Ok(())
}

#[cfg(target_os = "linux")]
pub(super) fn recover_platform(
    record: &MicroVmRecord,
    id: &MicroVmSessionId,
) -> Result<TeardownReport> {
    if !matches!(
        record.session.state,
        MicroVmState::Preparing
            | MicroVmState::Booting
            | MicroVmState::Ready
            | MicroVmState::Failed
            | MicroVmState::Stopping
    ) {
        return Err(Error::MicroVmTeardown {
            session_id: id.clone(),
            residue: vec![
                residue_item(ResidueKind::Record, id),
                residue_item(ResidueKind::Overlay, id),
            ],
        });
    }
    let identity: PersistedRecoveryIdentity = serde_json::from_str(&record.process_identity)
        .map_err(|_| Error::MicroVmTeardown {
            session_id: id.clone(),
            residue: vec![
                residue_item(ResidueKind::Record, id),
                residue_item(ResidueKind::VmProcess, id),
                residue_item(ResidueKind::Overlay, id),
            ],
        })?;
    if identity.session_id != id.as_str() || identity.run_fence != record.run_fence {
        return Err(Error::MicroVmTeardown {
            session_id: id.clone(),
            residue: vec![
                residue_item(ResidueKind::Record, id),
                residue_item(ResidueKind::VmProcess, id),
                residue_item(ResidueKind::Overlay, id),
            ],
        });
    }
    let mut residue = match crate::microvm::linux::recover_session(id, &identity.backend) {
        Ok(residue) => residue,
        Err(_) => vec![
            residue_item(ResidueKind::VmProcess, id),
            residue_item(ResidueKind::VirtioFsProcess, id),
            residue_item(ResidueKind::Socket, id),
        ],
    };
    let stopped = residue
        .iter()
        .all(|item| !matches!(item.kind, ResidueKind::VmProcess | ResidueKind::VirtioFsProcess));
    let runtime_removed = residue.iter().all(|item| item.kind != ResidueKind::Socket);
    let worktree_recovered = if stopped && runtime_removed {
        match recover_recorded_worktree(record, true) {
            Ok(()) => true,
            Err(Error::MicroVmTeardown { residue: items, .. }) => {
                residue.extend(items);
                false
            }
            Err(error) => return Err(error),
        }
    } else {
        false
    };
    let scratch_usage = if worktree_recovered {
        scratch_usage(ScratchLayer::recorded_used_bytes(id, Path::new(&record.scratch_path)))
    } else {
        ScratchUsage::NotMeasured
    };
    let overlay_removed = if worktree_recovered {
        match ScratchLayer::reclaim_recorded(id, Path::new(&record.scratch_path)) {
            Ok(items) => {
                let removed = items.is_empty();
                residue.extend(items);
                removed
            }
            Err(_) => {
                residue.push(residue_item(ResidueKind::Overlay, id));
                false
            }
        }
    } else {
        if !residue.iter().any(|item| item.kind == ResidueKind::Overlay) {
            residue.push(residue_item(ResidueKind::Overlay, id));
        }
        false
    };
    report_result(TeardownReport {
        session_id: id.clone(),
        scratch_usage,
        guest_stopped: stopped,
        sidecars_reaped: stopped,
        mounts_released: stopped,
        overlay_removed,
        residue,
    })
}

#[cfg(target_os = "macos")]
pub(super) fn macos_unproven_process(id: &MicroVmSessionId) -> Error {
    Error::MicroVmTeardown {
        session_id: id.clone(),
        residue: vec![
            residue_item(ResidueKind::Record, id),
            residue_item(ResidueKind::VmProcess, id),
            residue_item(ResidueKind::Overlay, id),
        ],
    }
}

#[cfg(target_os = "macos")]
pub(super) fn macos_recovery_identity(
    record: &MicroVmRecord,
    id: &MicroVmSessionId,
) -> Result<PersistedRecoveryIdentity> {
    let identity: PersistedRecoveryIdentity =
        serde_json::from_str(&record.process_identity).map_err(|_| macos_unproven_process(id))?;
    if identity.session_id != id.as_str() || identity.run_fence != record.run_fence {
        return Err(macos_unproven_process(id));
    }
    Ok(identity)
}

#[cfg(target_os = "macos")]
pub(super) fn macos_process_exited(record: &MicroVmRecord, id: &MicroVmSessionId) -> Result<bool> {
    let identity = macos_recovery_identity(record, id)?;
    if identity.backend_exited {
        return Ok(true);
    }
    macos_backend_process_exited(&identity.backend, id)
}

#[cfg(target_os = "macos")]
pub(super) fn macos_backend_process_exited(identity: &str, id: &MicroVmSessionId) -> Result<bool> {
    if let Some(pid) = identity.strip_prefix(MACOS_PROCESS_IDENTITY_PREFIX) {
        let pid = pid.parse::<libc::pid_t>().map_err(|_| macos_unproven_process(id))?;
        if pid <= 0 {
            return Err(macos_unproven_process(id));
        }
        return legacy_macos_process_exited(pid, id);
    }
    process_identity_live_json(identity).map(|live| !live).map_err(|_| macos_unproven_process(id))
}

#[cfg(all(target_os = "macos", feature = "test-support"))]
pub fn macos_backend_process_exited_for_test(
    identity: &str,
    id: &MicroVmSessionId,
) -> Result<bool> {
    macos_backend_process_exited(identity, id)
}

#[cfg(all(target_os = "macos", feature = "test-support"))]
pub fn live_process_identity_for_test() -> WorkerResult<String> {
    current_process_identity_json()
}

#[cfg(target_os = "macos")]
pub(super) fn legacy_macos_process_exited(pid: libc::pid_t, id: &MicroVmSessionId) -> Result<bool> {
    let mut path = vec![0_u8; libc::PROC_PIDPATHINFO_MAXSIZE as usize];
    let length = unsafe { libc::proc_pidpath(pid, path.as_mut_ptr().cast(), path.len() as u32) };
    if length <= 0 {
        if unsafe { libc::kill(pid, 0) } == -1
            && io::Error::last_os_error().raw_os_error() == Some(libc::ESRCH)
        {
            return Ok(true);
        }
        return Err(macos_unproven_process(id));
    }
    let path =
        std::ffi::CStr::from_bytes_until_nul(&path).map_err(|_| macos_unproven_process(id))?;
    let observed = Path::new(std::ffi::OsStr::from_bytes(path.to_bytes()));
    let name = observed.file_name().ok_or_else(|| macos_unproven_process(id))?;
    Ok(!MACOS_HOST_BINARY_NAMES.iter().any(|host| name == std::ffi::OsStr::new(*host)))
}

#[cfg(target_os = "macos")]
pub(super) fn recover_platform(
    record: &MicroVmRecord,
    id: &MicroVmSessionId,
) -> Result<TeardownReport> {
    if !matches!(
        record.session.state,
        MicroVmState::Booting | MicroVmState::Ready | MicroVmState::Failed | MicroVmState::Stopping
    ) || !macos_process_exited(record, id)?
    {
        return Err(macos_unproven_process(id));
    }
    let mut residue = Vec::new();
    let worktree_recovered = match recover_recorded_worktree(record, true) {
        Ok(()) => true,
        Err(Error::MicroVmTeardown { residue: items, .. }) => {
            residue.extend(items);
            false
        }
        Err(error) => return Err(error),
    };
    let scratch_usage = if worktree_recovered {
        scratch_usage(ScratchLayer::recorded_used_bytes(id, Path::new(&record.scratch_path)))
    } else {
        ScratchUsage::NotMeasured
    };
    let overlay_removed = if worktree_recovered {
        match ScratchLayer::reclaim_recorded(id, Path::new(&record.scratch_path)) {
            Ok(items) => {
                let removed = items.is_empty();
                residue.extend(items);
                removed
            }
            Err(_) => {
                residue.push(residue_item(ResidueKind::Overlay, id));
                false
            }
        }
    } else {
        false
    };
    report_result(TeardownReport {
        session_id: id.clone(),
        scratch_usage,
        guest_stopped: true,
        sidecars_reaped: true,
        mounts_released: true,
        overlay_removed,
        residue,
    })
}

pub(super) fn recover_recorded_worktree(record: &MicroVmRecord, started: bool) -> Result<()> {
    let id = &record.session.session_id;
    git_engine::recover_agent_worktree_microvm_gitdir(
        &record.worktree_identity,
        record.session.run_id,
        started,
    )
    .map_err(|error| match error {
        Error::WorktreeStagedDeletionFailed { staging_path, .. } => Error::MicroVmTeardown {
            session_id: id.clone(),
            residue: vec![TeardownResidue {
                kind: ResidueKind::Overlay,
                identifier: staging_path.display().to_string(),
            }],
        },
        error => Error::MicroVmTeardown {
            session_id: id.clone(),
            residue: vec![TeardownResidue {
                kind: ResidueKind::Overlay,
                identifier: format!("{id}: {error}"),
            }],
        },
    })
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
pub(super) fn recover_platform(
    _record: &MicroVmRecord,
    id: &MicroVmSessionId,
) -> Result<TeardownReport> {
    Err(Error::MicroVmTeardown {
        session_id: id.clone(),
        residue: vec![
            residue_item(ResidueKind::VmProcess, id),
            residue_item(ResidueKind::Overlay, id),
        ],
    })
}
