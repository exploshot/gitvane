use std::path::{Component, Path, PathBuf};
use std::sync::mpsc;

use engine_lore_wire::{LoreAction, LoreEntry, LoreOutcome, LoreWorkingTree, refused};
use lore::interface::{
    LoreArray, LoreEvent, LoreEventCallback, LoreFileAction, LoreGlobalArgs, LoreNodeType,
    LoreSharedStoreMode, LoreString,
};
use lore::repository::{LoreRepositoryCreateArgs, LoreVfsType};
use lore_base::error::LoreErrorCode;
use shared_errors::{LoreRefusal, Result};

use crate::scan::scanned;

const ON: u8 = 1;
const CASE_CHANGE_IS_AN_ERROR: u32 = 0;
const NO_TOKEN: u32 = 0;
pub(crate) const BUSY: i32 = LoreErrorCode::WouldBlock as i32;
const STOPPED: i32 = LoreErrorCode::Cancelled as i32;
const NOTHING_STAGED: i32 = LoreErrorCode::NothingStaged as i32;
const SUCCESS: i32 = LoreErrorCode::None as i32;

enum Seen {
    Committed { revision: String, number: u64 },
    At { branch: String, staged_revision: Option<String> },
    Changed(LoreEntry),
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

    pub fn status(&self, root: &Path) -> Result<LoreOutcome> {
        let seen = self.run(root, String::new(), |globals, callback| {
            let only_looking = LoreGlobalArgs { dry_run: ON, local: ON, ..globals };
            scanned(root, only_looking, callback)
        })?;
        let mut tree = LoreWorkingTree { branch: None, staged_revision: None, entries: Vec::new() };
        for seen in seen {
            match seen {
                Seen::At { branch, staged_revision } => {
                    tree.branch = Some(branch);
                    tree.staged_revision = staged_revision;
                }
                Seen::Changed(entry) => tree.entries.push(entry),
                Seen::Committed { .. } | Seen::Complained(_) => {}
            }
        }
        Ok(LoreOutcome::Status(tree))
    }

    pub fn unstage(&self, root: &Path, paths: &[PathBuf]) -> Result<LoreOutcome> {
        let args = lore::file::LoreFileUnstageArgs { paths: all_inside(root, paths)? };
        self.run(root, String::new(), |globals, callback| {
            lore::file::unstage(globals, args, callback)
        })?;
        Ok(LoreOutcome::Changed)
    }

    pub fn discard(&self, root: &Path, paths: &[PathBuf]) -> Result<LoreOutcome> {
        if let Some(folder) = paths.iter().find(|path| is_folder(&root.join(path))) {
            return Err(refused(LoreRefusal::Failed, format!("{folder:?} is a folder")));
        }
        let args = lore::file::LoreFileResetArgs {
            paths: all_inside(root, paths)?,
            revision: LoreString::default(),
            purge: ON,
        };
        self.run(root, String::new(), |globals, callback| {
            lore::file::reset(globals, args, callback)
        })?;
        Ok(LoreOutcome::Changed)
    }

    pub fn stage(&self, root: &Path, paths: &[PathBuf]) -> Result<LoreOutcome> {
        let args = lore::file::LoreFileStageArgs {
            paths: all_inside(root, paths)?,
            case_change: CASE_CHANGE_IS_AN_ERROR,
            scan: ON,
        };
        self.run(root, String::new(), |globals, callback| {
            lore::file::stage(globals, args, callback)
        })?;
        Ok(LoreOutcome::Changed)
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
                _ => None,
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
                _ => None,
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
        LoreEvent::RepositoryStatusRevision(at) => Some(Seen::At {
            branch: at.branch_name.to_string(),
            staged_revision: (!at.revision_staged.is_zero())
                .then(|| at.revision_staged.to_string()),
        }),
        LoreEvent::RepositoryStatusFile(file) => Some(Seen::Changed(LoreEntry {
            path: file.path.to_string(),
            moved_from: (!file.from_path.is_empty()).then(|| file.from_path.to_string()),
            action: match file.action {
                LoreFileAction::Keep => LoreAction::Modified,
                LoreFileAction::Delete => LoreAction::Deleted,
                LoreFileAction::Move => LoreAction::Moved,
                LoreFileAction::Add | LoreFileAction::Copy => LoreAction::Added,
            },
            folder: file.r#type == LoreNodeType::Directory,
            staged: file.flag_staged != 0,
            conflicted: file.flag_conflict_unresolved != 0,
            size: file.size,
        })),
        LoreEvent::Complete(complete) if complete.status != SUCCESS => {
            Some(Seen::Complained(complete.error.message.to_string()))
        }
        _ => None,
    }
}

fn is_folder(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|found| found.is_dir())
}

fn all_inside(root: &Path, paths: &[PathBuf]) -> Result<LoreArray<LoreString>> {
    let paths = paths.iter().map(|path| inside(root, path)).collect::<Result<Vec<_>>>()?;
    Ok(LoreArray::from_vec(paths))
}

fn inside(root: &Path, path: &Path) -> Result<LoreString> {
    let plain = path.components().all(|part| matches!(part, Component::Normal(_)));
    if plain && path.to_str().is_some() {
        let whole = path.as_os_str().is_empty();
        return Ok(if whole { root.into() } else { root.join(path).into() });
    }
    Err(refused(LoreRefusal::Failed, format!("{path:?} is not a path inside the repository")))
}
