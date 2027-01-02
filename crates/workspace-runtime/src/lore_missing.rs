use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};
use std::time::Duration;

use engine_lore::Checkpoint;
use engine_lore_wire::{LoreCall, LoreOutcome, LoreRequest, LoreServer, refused};
use shared_errors::{Error, LoreRefusal};
use shared_types::{DiffFileStats, DiffTarget, GraphPage};

use crate::lore::{LoreRepository, REVISION_ID_LENGTH, position_of};
use crate::lore_write::{LoreWorkplace, UNEXPECTED_ANSWER, ask};
use crate::reads::{ReadOperation, ReadResult};

pub type LoreServers = Arc<dyn Fn(&LoreRepository) -> Result<LoreServer, Error> + Send + Sync>;

const TURN_INTERVAL: Duration = Duration::from_millis(20);
const TURN_LOST: &str = "an earlier load from the Lore server broke off";

static LOADING: Mutex<()> = Mutex::new(());

impl LoreRepository {
    pub fn read_or_load(
        &self,
        operation: &ReadOperation,
        data_dir: &Path,
        servers: Option<&LoreServers>,
        checkpoint: Checkpoint<'_>,
    ) -> Result<ReadResult, Error> {
        let read = || self.read_working(operation, data_dir, checkpoint);
        let found = read();
        let Some(servers) = servers else { return found };
        if self.missing(operation, &found, checkpoint)?.is_none() {
            return found;
        }
        let turn = turn(checkpoint)?;
        let found = read();
        let Some(call) = self.missing(operation, &found, checkpoint)? else { return found };
        match self.load(call, data_dir, servers, checkpoint) {
            Err(error) if is_absent(&error) && found.is_ok() => return found,
            loaded => loaded?,
        }
        drop(turn);
        read()
    }

    fn missing(
        &self,
        operation: &ReadOperation,
        found: &Result<ReadResult, Error>,
        checkpoint: Checkpoint<'_>,
    ) -> Result<Option<LoreCall>, Error> {
        if let ReadOperation::GraphPage { request } = operation {
            return match found {
                Ok(ReadResult::GraphPage(page)) if request.cursor.is_some() => {
                    self.missing_history(page, checkpoint)
                }
                _ => Ok(None),
            };
        }
        let is_missing = match found {
            Ok(ReadResult::Diff(files) | ReadResult::DiffPath(files)) => files
                .iter()
                .filter_map(|file| file.context_unavailable_reason.as_deref())
                .any(absent),
            Ok(ReadResult::DiffStats(stats)) => stats.iter().any(
                |file| matches!(file, DiffFileStats::Unavailable { reason, .. } if absent(reason)),
            ),
            Err(error) => is_absent(error),
            Ok(_) => false,
        };
        let Some(named) = shown_revision(operation).filter(|_| is_missing) else {
            return Ok(None);
        };
        let revision = match named.len() == REVISION_ID_LENGTH {
            true => named.to_ascii_lowercase(),
            false => self.commit(named, checkpoint)?.sha,
        };
        let paths = match operation {
            ReadOperation::FileAtRevision { path, .. } => {
                return Ok(Some(LoreCall::LoadFile { revision, path: path.clone() }));
            }
            ReadOperation::DiffFiles { .. } => Some(Vec::new()),
            ReadOperation::DiffFile { path, .. } | ReadOperation::DiffPath { path, .. } => {
                Some(vec![path.clone()])
            }
            ReadOperation::DiffStats { paths, .. } => {
                Some(paths.clone()).filter(|paths| !paths.is_empty())
            }
            _ => None,
        };
        Ok(Some(LoreCall::LoadChanges { revision, paths }))
    }

    fn missing_history(
        &self,
        page: &GraphPage,
        checkpoint: Checkpoint<'_>,
    ) -> Result<Option<LoreCall>, Error> {
        let next = page.next_cursor.as_ref().map(position_of).transpose()?;
        let awaited = next.into_iter().flat_map(|(_, lanes)| lanes).flatten();
        let ends = page.nodes.iter().filter(|node| node.parents.is_empty());
        let named = ends.map(|node| node.sha.clone()).chain(awaited);
        let revisions = engine_lore::absent_revisions(self.root(), named, checkpoint)?;
        Ok((!revisions.is_empty()).then_some(LoreCall::LoadHistory { revisions }))
    }

    fn load(
        &self,
        call: LoreCall,
        data_dir: &Path,
        servers: &LoreServers,
        checkpoint: Checkpoint<'_>,
    ) -> Result<(), Error> {
        let server = servers(self)?;
        let url = server.url.clone();
        let stop = || checkpoint().is_err();
        let workplace = LoreWorkplace { data_dir, stop: &stop, told: &|_| {} };
        let request = LoreRequest::reaching(self.root().to_path_buf(), call, server);
        let answer = ask(&request, &workplace);
        checkpoint()?;
        match answer {
            Ok(LoreOutcome::Loaded) => Ok(()),
            Ok(_) => Err(refused(LoreRefusal::Failed, UNEXPECTED_ANSWER)),
            Err(Error::Lore {
                refusal: LoreRefusal::ServerUnreachable | LoreRefusal::Stopped,
                detail,
            }) => Err(refused(LoreRefusal::NotOnThisComputer, format!("{url}: {detail}"))),
            Err(error) => Err(error),
        }
    }
}

fn turn(checkpoint: Checkpoint<'_>) -> Result<MutexGuard<'static, ()>, Error> {
    loop {
        checkpoint()?;
        match LOADING.try_lock() {
            Ok(turn) => return Ok(turn),
            Err(TryLockError::WouldBlock) => std::thread::sleep(TURN_INTERVAL),
            Err(TryLockError::Poisoned(_)) => {
                return Err(refused(LoreRefusal::Failed, TURN_LOST));
            }
        }
    }
}

fn is_absent(error: &Error) -> bool {
    matches!(error, Error::Lore { refusal: LoreRefusal::NotOnThisComputer, .. })
}

fn absent(reason: &str) -> bool {
    reason.starts_with(&LoreRefusal::NotOnThisComputer.to_string())
}

fn shown_revision(operation: &ReadOperation) -> Option<&str> {
    let target = match operation {
        ReadOperation::FileAtRevision { revision, .. } => return Some(revision),
        ReadOperation::Diff { target }
        | ReadOperation::DiffFiles { target, .. }
        | ReadOperation::DiffFile { target, .. }
        | ReadOperation::DiffPath { target, .. }
        | ReadOperation::DiffStats { target, .. } => target,
        _ => return None,
    };
    match target {
        DiffTarget::EmptyTreeToTree { new_sha } | DiffTarget::TreeToTree { new_sha, .. } => {
            Some(new_sha)
        }
        _ => None,
    }
}
