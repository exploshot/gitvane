use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use futures_util::{StreamExt, stream};
use git_engine::{FailedObjects, LfsLock, LfsObject, LfsServer};
use providers::lfs::checkout::{PlannedUpload, UploadContent};
use shared_errors::{Error, LfsDownloadRefusal, Result};
use tokio::runtime::{Builder, Runtime};

use crate::lfs_checkout::{Access, Finish, LfsTransfer, Session, Stop, may_pass, signed_in};
use crate::lfs_download::{MAX_CONCURRENT_LFS_DOWNLOADS, cancelled, racing_cancel};

const OBJECTS_PER_REQUEST: usize = 100;
const MAX_LOCK_PAGES: usize = 100;
const UPLOADS: &str = "lfs-push";

type Missing = Vec<(LfsObject, PlannedUpload)>;
type Ready = Vec<(LfsObject, PlannedUpload, UploadContent)>;
type Started<'a> = &'a dyn Fn(Arc<LfsTransfer>);

pub(crate) fn upload(
    access: Access<'_>,
    server: &Arc<LfsServer>,
    objects: &[LfsObject],
    stopped: &AtomicBool,
    started: Started<'_>,
) -> Result<FailedObjects> {
    let runtime = runtime()?;
    let transfer = Arc::new(LfsTransfer::new(server.repo_path(), objects, true));
    let _finish = Finish(&transfer);
    let stop = Stop { stopped, transfer: &transfer };
    let done = signed_in(access, server, &runtime, stop, |session| {
        let mut upload =
            Upload { session, runtime: &runtime, stop, transfer: &transfer, started, shown: false };
        let mut failed = Vec::new();
        for part in objects.chunks(OBJECTS_PER_REQUEST) {
            failed.extend(upload.part(part)?);
        }
        Ok(failed)
    })
    .map(|(failed, _)| failed);
    transfer.settle(&done)?;
    done
}

pub(crate) fn missing(
    access: Access<'_>,
    server: &Arc<LfsServer>,
    objects: &[LfsObject],
    stopped: &AtomicBool,
) -> Result<Vec<LfsObject>> {
    let runtime = runtime()?;
    let transfer = LfsTransfer::new(server.repo_path(), objects, true);
    let stop = Stop { stopped, transfer: &transfer };
    let asked = signed_in(access, server, &runtime, stop, |session| {
        let mut missing = Vec::new();
        for part in objects.chunks(OBJECTS_PER_REQUEST) {
            let (wanted, failed) = planned(session, part)?;
            missing.extend(wanted.into_iter().map(|(object, _)| object));
            missing.extend(failed.into_iter().map(|(object, _)| object));
        }
        Ok(missing)
    });
    asked.map(|(missing, _)| missing)
}

pub(crate) fn foreign_locks(
    access: Access<'_>,
    server: &Arc<LfsServer>,
    ref_name: &str,
    stopped: &AtomicBool,
) -> Result<Option<Vec<LfsLock>>> {
    let runtime = runtime()?;
    let transfer = LfsTransfer::new(server.repo_path(), &[], true);
    let stop = Stop { stopped, transfer: &transfer };
    let asked = signed_in(access, server, &runtime, stop, |session| locks_of(session, ref_name));
    asked.map(|(locks, _)| locks)
}

fn runtime() -> Result<Runtime> {
    Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|error| Error::Ipc { detail: error.to_string() })
}

fn locks_of(session: &mut Session<'_>, ref_name: &str) -> Result<Option<Vec<LfsLock>>> {
    let mut locks = Vec::new();
    let mut cursor: Option<String> = None;
    for _ in 0..MAX_LOCK_PAGES {
        let asked = cursor.as_deref();
        let page = session.signed(async |connection, authorization| {
            connection.verify_locks(authorization, ref_name, asked).await
        })?;
        let Some(page) = page else { return Ok(None) };
        locks.extend(page.theirs.into_iter().map(|lock| LfsLock {
            path: lock.path,
            owner: lock.owner.map(|owner| owner.name).into_iter().collect(),
        }));
        if page.next_cursor.is_empty() {
            return Ok(Some(locks));
        }
        cursor = Some(page.next_cursor);
    }
    Err(Error::LfsDownload { host: None, reason: LfsDownloadRefusal::AnswerInvalid })
}

fn planned(session: &mut Session<'_>, objects: &[LfsObject]) -> Result<(Missing, FailedObjects)> {
    let answered = session.signed(async |connection, authorization| {
        connection.plan_uploads(authorization, objects).await
    })?;
    let mut missing = Vec::new();
    let mut failed = Vec::new();
    for (object, plan) in answered {
        match plan {
            Ok(Some(plan)) => missing.push((object, plan)),
            Ok(None) => {}
            Err(error) => failed.push((object, error)),
        }
    }
    Ok((missing, failed))
}

struct Upload<'a, 'session> {
    session: &'a mut Session<'session>,
    runtime: &'a Runtime,
    stop: Stop<'a>,
    transfer: &'a Arc<LfsTransfer>,
    started: Started<'a>,
    shown: bool,
}

impl Upload<'_, '_> {
    fn part(&mut self, objects: &[LfsObject]) -> Result<FailedObjects> {
        let mut first = self.attempt(objects)?;
        let passing: Vec<_> = first
            .iter()
            .filter(|(_, error)| may_pass(error) || may_be_expired(error))
            .map(|(object, _)| object.clone())
            .collect();
        if !passing.is_empty() {
            first.retain(|(object, _)| !passing.contains(object));
            first.extend(self.attempt(&passing)?);
        }
        Ok(first)
    }

    fn attempt(&mut self, objects: &[LfsObject]) -> Result<FailedObjects> {
        let (missing, mut failed) = planned(self.session, objects)?;
        let (ready, absent) = self.opened(missing)?;
        failed.extend(absent);
        if !ready.is_empty() && !self.shown {
            (self.started)(Arc::clone(self.transfer));
            self.shown = true;
        }
        failed.extend(self.send(ready)?);
        Ok(failed)
    }

    fn opened(&self, missing: Missing) -> Result<(Ready, FailedObjects)> {
        let checkpoint = || match self.is_stopped() {
            true => Err(cancelled(UPLOADS)),
            false => Ok(()),
        };
        let mut ready = Vec::new();
        let mut absent = Vec::new();
        for (object, plan) in missing {
            let repo_path = self.session.repo_path();
            match git_engine::lfs_file_to_send(repo_path, &object, &checkpoint)? {
                Some(file) => {
                    let sent = Arc::clone(self.transfer.received());
                    let content = UploadContent::new(file, object.size(), sent);
                    ready.push((object, plan, content));
                }
                None => {
                    let reason = LfsDownloadRefusal::NotOnServer;
                    absent.push((object, Error::LfsDownload { host: None, reason }));
                }
            }
        }
        Ok((ready, absent))
    }

    fn is_stopped(&self) -> bool {
        self.stop.stopped.load(Ordering::Relaxed) || self.transfer.is_cancelled()
    }

    fn send(&self, ready: Ready) -> Result<FailedObjects> {
        let session: &Session<'_> = self.session;
        let work = async {
            let mut running = stream::iter(ready)
                .map(|(object, plan, content)| async move {
                    let sent = send_one(session, &object, &plan, &content).await;
                    if sent.is_err() {
                        content.forget();
                    }
                    (object, sent)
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
        self.runtime.block_on(racing_cancel(&self.stop, UPLOADS, work))
    }
}

fn may_be_expired(error: &Error) -> bool {
    matches!(
        error,
        Error::LfsDownload {
            reason: LfsDownloadRefusal::SignInRefused | LfsDownloadRefusal::AccessRefused,
            ..
        }
    )
}

async fn send_one(
    session: &Session<'_>,
    object: &LfsObject,
    plan: &PlannedUpload,
    content: &UploadContent,
) -> Result<()> {
    session.connection.upload(&plan.upload, object, content).await?;
    match &plan.verify {
        Some(verify) => session.connection.verify(verify, object).await,
        None => Ok(()),
    }
}
