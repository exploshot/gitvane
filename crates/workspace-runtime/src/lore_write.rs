use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use engine_git::StagePathspecOutcome;
use engine_lore::{LorePosition, LoreRevision, LoreWork};
use engine_lore_wire::{
    HELPER_PROGRAM, LoreCall, LoreHelper, LoreOutcome, LoreProgress, LoreRequest, refused,
};
use shared_errors::{DiscardRejection, Error, LoreRefusal};
use shared_types::{
    CommitIdentity, CommitOutcome, CommitRequest, DiscardCaptureOutcome, JobId, Signature,
};
use texts::copy;

use crate::jobs::{
    GitScheduler, JobContext, MutationInterruption, mutation_submission_job, named_job_for_request,
};
use crate::lore::LoreRepository;
use crate::mutations::{MutationOperation, MutationResult};

const PRIVATE_DIRECTORY: &str = "lore-helper";
const CHANGE_DEADLINE: Duration = Duration::from_secs(30 * 60);
const PROGRESS_DEADLINE: Duration = Duration::from_secs(60);
const CALL_LIMIT: Duration = Duration::from_secs(12 * 60 * 60);
const STOP_GRACE: Duration = Duration::from_secs(10);
const WHOLE_TREE: &str = ".";
const LITERAL_PATH: &str = ":(literal)";
const NO_BACKUP: &str = "GitVane keeps no backup of discarded changes in a Lore repository";
pub(crate) const UNEXPECTED_ANSWER: &str = "the helper answered something else than asked";
const PRIVATE_OPERATION: &str = "prepare_lore_helper";

pub struct LoreWorkplace<'a> {
    pub data_dir: &'a Path,
    pub stop: &'a dyn Fn() -> bool,
    pub told: &'a dyn Fn(LoreProgress),
}

pub(crate) struct LoreMutation {
    pub(crate) operation: MutationOperation,
    pub(crate) job: Option<JobId>,
    pub(crate) data_dir: PathBuf,
    pub(crate) stop: Option<Arc<AtomicBool>>,
}

pub(crate) async fn mutate<B>(
    scheduler: &GitScheduler,
    lore: LoreRepository,
    mutation: LoreMutation,
    before_effect: B,
) -> Result<MutationResult, Error>
where
    B: FnOnce() -> Result<(), Error> + Send + 'static,
{
    let LoreMutation { operation, job, data_dir, stop } = mutation;
    let job = match job {
        Some(job) => job,
        None => mutation_submission_job(named_job_for_request(
            operation.command_name(),
            lore.root(),
            &operation,
        )?)?,
    };
    let root = lore.root().to_path_buf();
    let run = move |_: JobContext| {
        before_effect()?;
        let stopped = || stop.as_ref().is_some_and(|asked| asked.load(Ordering::Acquire));
        lore.write(operation, &data_dir, &stopped)
    };
    scheduler.run_mutation(MutationInterruption::Unsupported, Some(root), Some(job), run).await
}

impl LoreRepository {
    pub fn write(
        &self,
        operation: MutationOperation,
        data_dir: &Path,
        stop: &dyn Fn() -> bool,
    ) -> Result<MutationResult, Error> {
        let change = |call| match self.change(call, data_dir, stop)? {
            (LoreOutcome::Changed, _) => Ok(()),
            _ => Err(refused(LoreRefusal::Failed, UNEXPECTED_ANSWER)),
        };
        match operation {
            MutationOperation::StageFile { path } => {
                change(LoreCall::Stage { paths: inside([path]) }).map(MutationResult::StageFile)
            }
            MutationOperation::StagePathspec { force: true, .. } => Err(invalid(copy::NO_FORCE)),
            MutationOperation::StagePathspec { paths, force: false } => {
                change(LoreCall::Stage { paths: inside(paths.clone()) })?;
                let outcome = StagePathspecOutcome { paths, warnings: Vec::new() };
                Ok(MutationResult::StagePathspec(outcome))
            }
            MutationOperation::UnstageFile { path } => {
                change(LoreCall::Unstage { paths: inside([path]) }).map(MutationResult::UnstageFile)
            }
            MutationOperation::UnstagePaths { paths } => {
                change(LoreCall::Unstage { paths: inside(paths.clone()) })?;
                Ok(MutationResult::UnstagePaths(paths))
            }
            MutationOperation::RestorePaths { paths, confirm_without_backup: false, .. } => {
                let rejection =
                    DiscardRejection::SaveRequired { paths, reason: NO_BACKUP.to_owned() };
                Err(Error::Discard { reason: rejection })
            }
            MutationOperation::RestorePaths { paths, confirm_without_backup: true, .. } => {
                change(LoreCall::Discard { paths: inside(paths.clone()) })?;
                Ok(MutationResult::RestorePaths(DiscardCaptureOutcome {
                    unsaved_paths: paths,
                    ..Default::default()
                }))
            }
            MutationOperation::CreateCommit { request } => {
                let CommitRequest { message, author, author_date, committer_date, .. } = request;
                if author_date.is_some() || committer_date.is_some() {
                    return Err(invalid(copy::NO_DATES));
                }
                let call = LoreCall::Commit { message, author: written_author(author) };
                match self.change(call, data_dir, stop)? {
                    (LoreOutcome::Committed { revision, .. }, note) => {
                        Ok(MutationResult::CreateCommit(CommitOutcome {
                            commit_oid: revision,
                            stdout: None,
                            stderr: note,
                        }))
                    }
                    _ => Err(refused(LoreRefusal::Failed, UNEXPECTED_ANSWER)),
                }
            }
            _ => Err(self.refusal()),
        }
    }

    pub fn author(
        &self,
        environment: engine_git::GitEnvironmentPolicy,
    ) -> Result<Option<CommitIdentity>, Error> {
        match engine_lore::configured_author(self.root())? {
            Some(author) => Ok(Some(read_author(&author))),
            None => engine_git::commit_identity_outside_repositories(environment),
        }
    }

    fn change(
        &self,
        call: LoreCall,
        data_dir: &Path,
        stop: &dyn Fn() -> bool,
    ) -> Result<(LoreOutcome, Option<String>), Error> {
        let work = match &call {
            LoreCall::Commit { message, .. } => LoreWork::Commit { message: message.clone() },
            LoreCall::Discard { .. } => LoreWork::Discard,
            _ => LoreWork::Staging,
        };
        let before = LorePosition::read(self.root(), &|| Ok(()))?;
        match self.call(call, data_dir, stop) {
            Err(Error::Lore { refusal: LoreRefusal::Stopped, detail }) => {
                let written = before.cut_short(self.root(), &work, &detail, &|| Ok(()))?;
                let LoreRevision { id: revision, number, .. } = written;
                let note = format!("{}\n", copy::LORE_COMMIT_WRITTEN);
                Ok((LoreOutcome::Committed { revision, number }, Some(note)))
            }
            outcome => Ok((outcome?, None)),
        }
    }

    pub(crate) fn call(
        &self,
        call: LoreCall,
        data_dir: &Path,
        stop: &dyn Fn() -> bool,
    ) -> Result<LoreOutcome, Error> {
        let workplace = LoreWorkplace { data_dir, stop, told: &|_| {} };
        ask(&LoreRequest::new(self.root().to_path_buf(), call), &workplace)
    }
}

pub(crate) fn ask(
    request: &LoreRequest,
    workplace: &LoreWorkplace<'_>,
) -> Result<LoreOutcome, Error> {
    let program = engine_shared::sidecar(HELPER_PROGRAM).map_err(|missing| {
        let detail = format!("{}: {}", missing.path.display(), missing.reason);
        refused(LoreRefusal::HelperNotInstalled, detail)
    })?;
    let private = workplace.data_dir.join(PRIVATE_DIRECTORY);
    std::fs::create_dir_all(&private).map_err(|error| Error::Repo {
        operation: PRIVATE_OPERATION,
        path: Some(private.clone()),
        detail: error.to_string(),
    })?;
    let deadline = match request.call {
        LoreCall::Create { .. }
        | LoreCall::Stage { .. }
        | LoreCall::Unstage { .. }
        | LoreCall::Discard { .. }
        | LoreCall::Commit { .. } => CHANGE_DEADLINE,
        _ => PROGRESS_DEADLINE,
    };
    let helper = LoreHelper {
        program: &program,
        private: &private,
        deadline,
        limit: CALL_LIMIT,
        grace: STOP_GRACE,
    };
    helper.follow(request, workplace.stop, workplace.told)
}

fn invalid(reason: &str) -> Error {
    Error::Validation { reason: reason.to_owned() }
}

fn inside(paths: impl IntoIterator<Item = String>) -> Vec<PathBuf> {
    paths
        .into_iter()
        .map(|path| match path.strip_prefix(LITERAL_PATH) {
            Some(path) => PathBuf::from(path),
            None if path == WHOLE_TREE => PathBuf::new(),
            None => PathBuf::from(path),
        })
        .collect()
}

fn read_author(author: &str) -> CommitIdentity {
    let parts = author.strip_suffix('>').and_then(|rest| rest.split_once('<'));
    let (name, email) = match parts.map(|(name, email)| (name.trim(), email.trim())) {
        Some((name, email)) if !name.is_empty() && !email.is_empty() => (name, email),
        _ => (author, author),
    };
    CommitIdentity { name: name.to_owned(), email: email.to_owned() }
}

fn written_author(author: Signature) -> String {
    let Signature { name, email, .. } = author;
    if email.is_empty() || name == email { name } else { format!("{name} <{email}>") }
}
