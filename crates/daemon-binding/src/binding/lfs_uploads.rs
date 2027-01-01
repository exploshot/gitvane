use super::*;
use shared_errors::LfsDownloadRefusal;
use text_sources::copy;
use workspace_runtime::lfs_files::abandon_upload;
use workspace_runtime::mutations::MutationResult;

const MAX_LFS_UPLOADS: usize = 8;

type Key = (PathBuf, String);

pub(super) struct LfsUpload {
    key: Key,
    repository: String,
    is_given_up: bool,
}

struct Sender {
    session: RemoteSessionId,
    repository: String,
}

#[derive(Clone, Default)]
pub(super) struct LfsUploads(Arc<Mutex<BTreeMap<Key, Sender>>>);

impl LfsUploads {
    fn open(&self) -> MutexGuard<'_, BTreeMap<Key, Sender>> {
        match self.0.lock() {
            Ok(open) => open,
            Err(poisoned) => poisoned.into_inner(),
        }
    }

    pub(super) fn reserve(
        &self,
        session: &Session,
        admission: &RepositoryAdmission,
        operation: &MutationOperation,
    ) -> Result<Option<LfsUpload>> {
        let MutationOperation::StoreLfsObject { blob_oid, part } = operation else {
            return Ok(None);
        };
        let refused = |reason| Err(Error::LfsDownload { host: None, reason });
        let repository = admission
            .local()
            .to_str()
            .ok_or_else(|| refusal(copy::REPOSITORY_IDENTITY_ENCODING))?
            .to_owned();
        let key = (admission.common().to_path_buf(), blob_oid.clone());
        let mut open = self.open();
        match open.get(&key) {
            Some(sender) if sender.session != session.id || sender.repository != repository => {
                return refused(LfsDownloadRefusal::AlreadyRunning);
            }
            Some(_) => {}
            None if open.len() >= MAX_LFS_UPLOADS => {
                return refused(LfsDownloadRefusal::TooManyWaiting);
            }
            None => {
                let sender = Sender { session: session.id.clone(), repository: repository.clone() };
                open.insert(key.clone(), sender);
            }
        }
        Ok(Some(LfsUpload { key, repository, is_given_up: part.is_none() }))
    }

    pub(super) fn settle(
        &self,
        upload: LfsUpload,
        session: &Session,
        result: &Result<MutationResult>,
    ) {
        let is_ended = upload.is_given_up || !session.active.load(Ordering::Acquire);
        if !is_ended && matches!(result, Ok(MutationResult::StoreLfsObject(false))) {
            return;
        }
        self.open().remove(&upload.key);
        abandon_upload(&upload.repository, &upload.key.1);
    }

    pub(super) fn forget(&self, session: &RemoteSessionId) {
        let mut ended = Vec::new();
        self.open().retain(|(_, blob_oid), sender| {
            let is_kept = sender.session != *session;
            if !is_kept {
                ended.push((sender.repository.clone(), blob_oid.clone()));
            }
            is_kept
        });
        for (repository, blob_oid) in ended {
            abandon_upload(&repository, &blob_oid);
        }
    }
}
