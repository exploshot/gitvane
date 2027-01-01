use std::path::{Component, Path, PathBuf};
use std::sync::mpsc;

use engine_lore_wire::{LoreOutcome, refused};
use lore::interface::{
    LoreArray, LoreEvent, LoreEventCallback, LoreGlobalArgs, LoreSharedStoreMode, LoreString,
};
use lore::repository::{LoreRepositoryCreateArgs, LoreVfsType};
use lore_base::error::LoreErrorCode;
use shared_errors::{LoreRefusal, Result};

const ON: u8 = 1;
const CASE_CHANGE_IS_AN_ERROR: u32 = 0;
const NO_TOKEN: u32 = 0;
const BUSY: i32 = LoreErrorCode::WouldBlock as i32;
const STOPPED: i32 = LoreErrorCode::Cancelled as i32;
const NOTHING_STAGED: i32 = LoreErrorCode::NothingStaged as i32;
const SUCCESS: i32 = LoreErrorCode::None as i32;

enum Seen {
    Committed { revision: String, number: u64 },
    Complained(String),
}

pub struct Session {
    token: u32,
}

impl Session {
    pub fn start() -> Result<Self> {
        match lore::cancel::create() {
            NO_TOKEN => Err(refused(LoreRefusal::Failed, "the Lore library gives no cancel token")),
            token => Ok(Self { token }),
        }
    }

    pub fn token(&self) -> u32 {
        self.token
    }

    pub fn create(&self, root: &Path, name: String) -> Result<LoreOutcome> {
        let args = LoreRepositoryCreateArgs {
            repository_url: name.into(),
            description: LoreString::default(),
            id: LoreString::default(),
            vfs: LoreVfsType::None,
            use_shared_store: LoreSharedStoreMode::Disabled,
            shared_store_path: LoreString::default(),
        };
        self.run(root, String::new(), |globals, callback| {
            lore::repository::create(globals, args, callback)
        })?;
        Ok(LoreOutcome::Created)
    }

    pub fn stage(&self, root: &Path, paths: &[PathBuf]) -> Result<LoreOutcome> {
        let paths = paths.iter().map(|path| inside(root, path)).collect::<Result<Vec<_>>>()?;
        let args = lore::file::LoreFileStageArgs {
            paths: LoreArray::from_vec(paths),
            case_change: CASE_CHANGE_IS_AN_ERROR,
            scan: ON,
        };
        self.run(root, String::new(), |globals, callback| {
            lore::file::stage(globals, args, callback)
        })?;
        Ok(LoreOutcome::Staged)
    }

    pub fn commit(&self, root: &Path, message: String, author: String) -> Result<LoreOutcome> {
        let args = lore::revision::LoreRevisionCommitArgs {
            message: message.into(),
            ..Default::default()
        };
        let committed = self.run(root, author, |globals, callback| {
            lore::revision::commit(globals, args, callback)
        })?;
        committed
            .into_iter()
            .find_map(|seen| match seen {
                Seen::Committed { revision, number } => {
                    Some(LoreOutcome::Committed { revision, number })
                }
                Seen::Complained(_) => None,
            })
            .ok_or_else(|| refused(LoreRefusal::Failed, "the commit names no revision"))
    }

    fn run<Call: Future<Output = i32>>(
        &self,
        root: &Path,
        identity: String,
        call: impl FnOnce(LoreGlobalArgs, LoreEventCallback) -> Call,
    ) -> Result<Vec<Seen>> {
        let (sender, seen) = mpsc::channel();
        let callback: LoreEventCallback = Some(Box::new(move |event: &LoreEvent| {
            if let Some(event) = noted(event) {
                drop(sender.send(event));
            }
        }));
        let status = lore::runtime().block_on(call(self.globals(root, identity), callback));
        let seen: Vec<Seen> = seen.try_iter().collect();
        if status == SUCCESS {
            return Ok(seen);
        }
        let refusal = match status {
            BUSY => LoreRefusal::InUse,
            STOPPED => LoreRefusal::Stopped,
            NOTHING_STAGED => LoreRefusal::NothingStaged,
            _ => LoreRefusal::Failed,
        };
        let said: Vec<String> = seen
            .into_iter()
            .filter_map(|seen| match seen {
                Seen::Complained(message) => Some(message),
                Seen::Committed { .. } => None,
            })
            .collect();
        Err(refused(refusal, format!("Lore status {status}: {}", said.join("; "))))
    }

    fn globals(&self, root: &Path, identity: String) -> LoreGlobalArgs {
        LoreGlobalArgs {
            repository_path: root.into(),
            working_directory: root.into(),
            identity: identity.into(),
            offline: ON,
            no_gc: ON,
            sync_data: ON,
            no_block: ON,
            cancel_token: self.token,
            ..Default::default()
        }
    }
}

pub fn finish() {
    let outcome = lore::shutdown();
    if outcome != lore::ShutdownOutcome::Ended {
        eprintln!("the Lore library did not end: {outcome:?}");
    }
}

fn noted(event: &LoreEvent) -> Option<Seen> {
    match event {
        LoreEvent::RevisionCommitRevision(commit) => Some(Seen::Committed {
            revision: commit.revision.to_string(),
            number: commit.revision_number,
        }),
        LoreEvent::Complete(complete) if complete.status != SUCCESS => {
            Some(Seen::Complained(complete.error.message.to_string()))
        }
        _ => None,
    }
}

fn inside(root: &Path, path: &Path) -> Result<LoreString> {
    let plain = path.components().all(|part| matches!(part, Component::Normal(_)));
    if plain && path.components().next().is_some() && path.to_str().is_some() {
        return Ok(root.join(path).into());
    }
    Err(refused(LoreRefusal::Failed, format!("{path:?} is not a path inside the repository")))
}
