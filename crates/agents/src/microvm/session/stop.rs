use super::*;

pub(super) async fn stop_inner(
    inner: &Arc<SessionInner>,
    grace: Duration,
) -> Result<TeardownReport> {
    stop_inner_with_failure(inner, grace, false).await
}

pub(super) async fn stop_inner_with_failure(
    inner: &Arc<SessionInner>,
    grace: Duration,
    failure: bool,
) -> Result<TeardownReport> {
    let _guard = inner.stop_lock.lock().await;
    let id = &inner.description.session_id;
    if let Some(report) = lock(&inner.report, id)?.as_ref() {
        return report_result(report.clone());
    }
    let traffic = inner.traffic_lock.lock().await;
    let server_ids: Vec<String> = lock(&inner.guest_mcp_servers, id)?.iter().cloned().collect();
    let mut guest_mcp_revocation_failed = false;
    for server_id in server_ids {
        if revoke_guest_mcp_server(inner, &server_id).is_err() {
            guest_mcp_revocation_failed = true;
        } else {
            lock(&inner.guest_mcp_servers, id)?.remove(&server_id);
        }
    }
    inner.stopping.store(true, Ordering::Release);
    let mut residue = Vec::new();
    if guest_mcp_revocation_failed {
        residue.push(residue_step(ResidueKind::Socket, id, GUEST_MCP_RESIDUE));
    }
    let profile_cli = lock(&inner.profile_cli, id)?.clone();
    if let Some(cli) = &profile_cli {
        let sequence = inner.next_sequence()?;
        if revoke_profile(&inner.services, id, inner.nonce, cli, sequence).await.is_err() {
            residue.push(residue_step(ResidueKind::Socket, id, PROFILE_RESIDUE));
        }
    }
    if inner.services.gateway.revoke(id).is_err() {
        residue.push(residue_step(ResidueKind::Socket, id, GATEWAY_RESIDUE));
    }
    let mut stdin_send_failed = false;
    if !inner.stdin_closed.load(Ordering::Acquire) {
        let transport = Arc::clone(&inner.services.transport);
        let closed = match inner.next_sequence() {
            Ok(sequence) => tokio::time::timeout(
                CONTROL_STOP_SEND_TIMEOUT,
                tokio::task::spawn_blocking(move || transport.close_stdin(sequence)),
            )
            .await
            .map_err(|_| failed(MicroVmStage::Stop, id))
            .and_then(|result| result.map_err(|_| failed(MicroVmStage::Stop, id)))
            .and_then(|result| result),
            Err(error) => Err(error),
        };
        stdin_send_failed = closed.is_err();
        if !stdin_send_failed {
            inner.stdin_closed.store(true, Ordering::Release);
        }
    }
    let exit_frame = inner.next_sequence().and_then(|sequence| {
        GuestFrame::new(
            GuestChannel::Control,
            id.clone(),
            inner.nonce,
            sequence,
            CONTROL_EXIT.to_vec(),
            FrameLimits::default(),
        )
    });
    let exit_send_failed = match exit_frame {
        Ok(frame) => {
            let transport = Arc::clone(&inner.services.transport);
            let sent = tokio::time::timeout(
                CONTROL_STOP_SEND_TIMEOUT,
                tokio::task::spawn_blocking(move || transport.send(frame)),
            )
            .await
            .map_err(|_| failed(MicroVmStage::Stop, id))
            .and_then(|result| result.map_err(|_| failed(MicroVmStage::Stop, id)))
            .and_then(|result| result);
            sent.is_err()
        }
        Err(_) => true,
    };
    drop(traffic);
    let transport_closed = inner.services.transport.close(id).is_ok();
    let state = if failure {
        if inner
            .services
            .records
            .transition(id.clone(), MicroVmState::Ready, MicroVmState::Failed)
            .await
            .is_err()
        {
            residue.push(residue_item(ResidueKind::Record, id));
        }
        MicroVmState::Failed
    } else {
        MicroVmState::Ready
    };
    if inner.services.records.transition(id.clone(), state, MicroVmState::Stopping).await.is_err() {
        residue.push(residue_item(ResidueKind::Record, id));
    }
    let backend = Arc::clone(&inner.backend);
    let backend_exit = tokio::task::spawn_blocking(move || stop_backend(&backend, grace))
        .await
        .map_err(|_| failed(MicroVmStage::Stop, id))
        .and_then(|result| result);
    let guest_stopped = backend_exit.is_ok();
    let worktree_scan_guard = inner.worktree_scan_lock.write().await;
    if !transport_closed {
        residue.push(residue_item(ResidueKind::Socket, id));
    }
    if !guest_stopped && stdin_send_failed {
        residue.push(residue_step(ResidueKind::Socket, id, STDIN_RESIDUE));
    }
    if !guest_stopped && exit_send_failed {
        residue.push(residue_step(ResidueKind::Socket, id, EXIT_REQUEST_RESIDUE));
    }
    #[cfg(target_os = "macos")]
    let cleanup_permitted =
        persist_backend_exit(inner.services.records.as_ref(), id, guest_stopped, &mut residue)
            .await;
    #[cfg(not(target_os = "macos"))]
    let cleanup_permitted = backend_processes_exited(&backend_exit);
    if cleanup_permitted {
        lock(&inner.artifacts, id)?.take();
        release_base_view_lease(id);
        let worktree_valid =
            lock(&inner.share, id)?.as_ref().is_some_and(|share| share.revalidate().is_ok());
        if !worktree_valid
            || git_engine::reconcile_microvm_worktree_gitdir(&inner.worktree_path).is_err()
        {
            residue.push(residue_item(ResidueKind::Overlay, id));
        }
    }
    match &backend_exit {
        Ok(_) => {}
        Err(Error::MicroVmTeardown { residue: items, .. }) => {
            if items.is_empty() {
                residue.push(residue_item(ResidueKind::VmProcess, id));
            } else {
                residue.extend(items.clone());
            }
        }
        Err(_) => {
            residue.push(residue_item(ResidueKind::VmProcess, id));
            residue.push(residue_item(ResidueKind::VirtioFsProcess, id));
        }
    }
    let (overlay_removed, mounts_released, scratch_usage) = if cleanup_permitted {
        let scratch = lock(&inner.scratch, id)?.take();
        let scratch_usage = match scratch.as_ref() {
            Some(layer) => scratch_usage(layer.used_bytes()),
            None => ScratchUsage::NotMeasured,
        };
        let overlay_removed = match scratch {
            Some(scratch) => match scratch.discard() {
                Ok(items) => {
                    let clean = items.is_empty();
                    residue.extend(items);
                    clean
                }
                Err(_) => {
                    residue.push(residue_item(ResidueKind::Overlay, id));
                    false
                }
            },
            None => true,
        };
        let mounts_released = {
            let mut held = lock(&inner.share, id)?;
            let released =
                held.as_mut().and_then(Arc::get_mut).is_some_and(|share| share.release().is_ok());
            if released {
                held.take();
            }
            released
        };
        if !mounts_released {
            residue.push(residue_item(ResidueKind::Mount, id));
        }
        (overlay_removed, mounts_released, scratch_usage)
    } else {
        residue.push(residue_item(ResidueKind::Overlay, id));
        residue.push(residue_item(ResidueKind::Mount, id));
        (false, false, ScratchUsage::NotMeasured)
    };
    drop(worktree_scan_guard);
    let outcome = match lock(&inner.exit, id)?.as_ref() {
        Some(exit) => exit.clone(),
        None => match backend_exit {
            Ok(exit) => exit,
            Err(_) => GuestExit::Lost,
        },
    };
    if lock(&inner.diagnostic_failure, id)?.is_some() {
        residue.push(residue_item(ResidueKind::Record, id));
    }
    if inner.emit_exit(outcome).is_err() {
        residue.push(residue_item(ResidueKind::Socket, id));
    }
    if inner.services.records.residue(id.clone(), residue.clone()).await.is_err() {
        residue.push(residue_item(ResidueKind::Record, id));
    }
    let mut report = TeardownReport {
        session_id: id.clone(),
        scratch_usage,
        guest_stopped,
        sidecars_reaped: guest_stopped,
        mounts_released,
        overlay_removed,
        residue,
    };
    if clean(&report)
        && inner
            .services
            .records
            .transition(id.clone(), MicroVmState::Stopping, MicroVmState::Stopped)
            .await
            .is_err()
    {
        report.residue.push(residue_item(ResidueKind::Record, id));
        if inner.services.records.residue(id.clone(), report.residue.clone()).await.is_err() {
            report.residue.push(residue_item(ResidueKind::Record, id));
        }
    }
    *lock(&inner.report, id)? = Some(report.clone());
    inner.stopped_tx.send_replace(true);
    report_result(report)
}

pub(super) fn report_result(report: TeardownReport) -> Result<TeardownReport> {
    if clean(&report) {
        Ok(report)
    } else {
        Err(Error::MicroVmTeardown { session_id: report.session_id, residue: report.residue })
    }
}

#[cfg(not(target_os = "macos"))]
pub(super) fn backend_processes_exited(result: &Result<GuestExit>) -> bool {
    match result {
        Ok(_) => true,
        Err(Error::MicroVmTeardown { residue, .. }) => {
            !residue.is_empty()
                && !residue.iter().any(|item| {
                    matches!(item.kind, ResidueKind::VmProcess | ResidueKind::VirtioFsProcess)
                })
        }
        Err(_) => false,
    }
}

pub(super) fn stop_backend(backend: &BackendHandle, grace: Duration) -> Result<GuestExit> {
    let exit = backend.stop(grace)?;
    #[cfg(target_os = "macos")]
    if backend.in_process_vm_active()? {
        return Err(Error::MicroVmRefused {
            stage: MicroVmStage::Stop,
            reason: MicroVmRefusal::InsufficientIsolation,
        });
    }
    Ok(exit)
}

#[cfg(target_os = "macos")]
pub(super) async fn persist_backend_exit(
    records: &dyn SessionRecords,
    id: &MicroVmSessionId,
    stopped: bool,
    residue: &mut Vec<TeardownResidue>,
) -> bool {
    if !stopped {
        return false;
    }
    match record_backend_exited(records, id).await {
        Ok(()) => true,
        Err(_) => {
            residue.push(residue_item(ResidueKind::Record, id));
            false
        }
    }
}

#[cfg(target_os = "macos")]
pub(super) async fn record_backend_exited(
    records: &dyn SessionRecords,
    id: &MicroVmSessionId,
) -> Result<()> {
    let record = records.record(id.clone()).await?.ok_or_else(|| failed(MicroVmStage::Stop, id))?;
    if record.process_identity == format!("{RECORD_IDENTITY_PREFIX}{id}") {
        return Ok(());
    }
    let mut identity = macos_recovery_identity(&record, id)?;
    identity.backend_exited = true;
    let stopped = serde_json::to_string(&identity).map_err(|_| failed(MicroVmStage::Stop, id))?;
    records.process_exited(id.clone(), record.process_identity, stopped).await
}

pub(super) fn clean(report: &TeardownReport) -> bool {
    report.guest_stopped
        && report.sidecars_reaped
        && report.mounts_released
        && report.overlay_removed
        && report.residue.is_empty()
}

pub(super) fn discard_unstarted(scratch: ScratchLayer) -> Result<()> {
    let id = scratch.session_id().clone();
    let residue = scratch.discard()?;
    if residue.is_empty() {
        Ok(())
    } else {
        Err(Error::MicroVmTeardown { session_id: id, residue })
    }
}

pub(super) async fn stop_without_record_state(
    id: &MicroVmSessionId,
    backend: Option<Arc<BackendHandle>>,
) -> Result<()> {
    if let Some(backend) = backend {
        let session_id = id.clone();
        tokio::task::spawn_blocking(move || stop_backend(&backend, DEFAULT_STOP_GRACE))
            .await
            .map_err(|_| failed(MicroVmStage::Stop, &session_id))??;
    }
    #[cfg(target_os = "macos")]
    {
        let session_id = id.clone();
        tokio::task::spawn_blocking(move || crate::microvm::macos::stop_failed_boot(&session_id))
            .await
            .map_err(|_| failed(MicroVmStage::Stop, id))??;
    }
    Ok(())
}
