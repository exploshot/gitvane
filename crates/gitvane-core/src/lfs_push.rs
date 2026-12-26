use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64};

use futures_util::{StreamExt, stream};
use git_engine::{FailedObjects, LfsObject, LfsServer};
use providers::lfs::checkout::{PlannedUpload, UploadContent};
use shared_errors::{Error, LfsDownloadRefusal, Result};
use tokio::runtime::Runtime;

use crate::lfs_checkout::{Access, Finish, LfsTransfer, Session, Stop, signed_in};
use crate::lfs_download::{MAX_CONCURRENT_LFS_DOWNLOADS, racing_cancel};

const OBJECTS_PER_REQUEST: usize = 100;
const UPLOADS: &str = "lfs-push";

pub(crate) fn upload(
    access: Access<'_>,
    server: &Arc<LfsServer>,
    objects: &[LfsObject],
    stopped: &AtomicBool,
    started: &dyn Fn(Arc<LfsTransfer>),
) -> Result<FailedObjects> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| Error::Ipc { detail: error.to_string() })?;
    let planning = LfsTransfer::new(server.repo_path(), objects, true);
    let stop = Stop { stopped, transfer: &planning };
    let (failed, _) = signed_in(access, server, &runtime, stop, |session| {
        let (missing, mut failed) = planned(session, objects)?;
        if !missing.is_empty() {
            let sent: Vec<_> = missing.iter().map(|(object, _)| object.clone()).collect();
            let transfer = Arc::new(LfsTransfer::new(server.repo_path(), &sent, true));
            let _finish = Finish(&transfer);
            started(Arc::clone(&transfer));
            let stop = Stop { stopped, transfer: &transfer };
            let done = send(session, &runtime, stop, missing);
            transfer.settle(&done)?;
            failed.extend(done?);
        }
        Ok(failed)
    })?;
    Ok(failed)
}

type Missing = Vec<(LfsObject, PlannedUpload)>;

fn planned(session: &mut Session<'_>, objects: &[LfsObject]) -> Result<(Missing, FailedObjects)> {
    let mut missing = Vec::new();
    let mut failed = Vec::new();
    for part in objects.chunks(OBJECTS_PER_REQUEST) {
        let answered = session.signed(async |connection, authorization| {
            connection.plan_uploads(authorization, part).await
        })?;
        for (object, plan) in answered {
            match plan {
                Ok(Some(plan)) => missing.push((object, plan)),
                Ok(None) => {}
                Err(error) => failed.push((object, error)),
            }
        }
    }
    Ok((missing, failed))
}

fn send(
    session: &Session<'_>,
    runtime: &Runtime,
    stop: Stop<'_>,
    missing: Missing,
) -> Result<FailedObjects> {
    let received = Arc::clone(stop.transfer.received());
    let work = async {
        let mut running = stream::iter(missing)
            .map(|(object, plan)| {
                let received = Arc::clone(&received);
                async move {
                    let sent = send_one(session, &object, &plan, received).await;
                    (object, sent)
                }
            })
            .buffer_unordered(MAX_CONCURRENT_LFS_DOWNLOADS);
        let mut failed = Vec::new();
        while let Some((object, sent)) = running.next().await {
            if let Err(error) = sent {
                failed.push((object, error));
            }
        }
        Ok(failed)
    };
    runtime.block_on(racing_cancel(&stop, UPLOADS, work))
}

async fn send_one(
    session: &Session<'_>,
    object: &LfsObject,
    plan: &PlannedUpload,
    received: Arc<AtomicU64>,
) -> Result<()> {
    let file = git_engine::lfs_file_to_send(session.repo_path(), object)?
        .ok_or(Error::LfsDownload { host: None, reason: LfsDownloadRefusal::NotOnServer })?;
    let content = UploadContent::new(file, object.size(), received);
    session.connection.upload(&plan.upload, object, content).await?;
    match &plan.verify {
        Some(verify) => session.connection.verify(verify, object).await,
        None => Ok(()),
    }
}
