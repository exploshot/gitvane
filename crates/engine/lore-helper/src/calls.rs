use std::path::{Path, PathBuf};
use std::sync::mpsc;

use engine_lore_wire::{LoreAction, LoreEntry, LoreOutcome, LoreWorkingTree, refused};
use lore::interface::{
    LoreEvent, LoreEventCallback, LoreFileAction, LoreGlobalArgs, LoreNodeType,
    LoreSharedStoreMode, LoreString,
};
use lore::repository::{LoreRepositoryCreateArgs, LoreVfsType};
use lore_base::error::LoreErrorCode;
use lore_revision::repository::{ImmutableStoreHold, try_hold_immutable_store};
use shared_errors::{Error, LoreRefusal, Result};

use crate::exchange::{Position, tell};
use crate::format::{control_directory, require_known};
use crate::paths::{named, require_files, require_no_link, require_taken};
use crate::scan::scanned;

pub(crate) const ON: u8 = 1;
pub(crate) const OFF: u8 = 0;
const DISCARD_GROUP: usize = 32;
const CASE_CHANGE_IS_AN_ERROR: u32 = 0;
const NO_TOKEN: u32 = 0;
pub(crate) const BUSY: i32 = LoreErrorCode::WouldBlock as i32;
const STOPPED: i32 = LoreErrorCode::Cancelled as i32;
const NOTHING_STAGED: i32 = LoreErrorCode::NothingStaged as i32;
const SUCCESS: i32 = LoreErrorCode::None as i32;

pub(crate) enum Seen {
    Committed { revision: String, number: u64 },
    At(Position),
    Changed(LoreEntry),
    Complained(String),
    LeftOut(String),
    Reset { path: String, moved_from: Option<String> },
    Written { path: String, is_new: bool },
    Synced { branch: String },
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

    pub(crate) fn without_cancel() -> Self {
        Self { token: NO_TOKEN }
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
            scanned(root, only_looking(globals), callback, true)
        })?;
        let mut tree = LoreWorkingTree { branch: None, entries: Vec::new() };
        for seen in seen {
            match seen {
                Seen::At(position) => tree.branch = Some(position.into_branch()),
                Seen::Changed(entry) => tree.entries.push(entry),
                Seen::Committed { .. }
                | Seen::Complained(_)
                | Seen::LeftOut(_)
                | Seen::Reset { .. }
                | Seen::Written { .. }
                | Seen::Synced { .. } => {}
            }
        }
        Ok(LoreOutcome::Status(tree))
    }

    pub fn unstage(&self, root: &Path, paths: &[PathBuf]) -> Result<LoreOutcome> {
        let args = lore::file::LoreFileUnstageArgs { paths: named(root, paths)? };
        self.change(root, paths, async || {
            require_no_link(root, paths.iter().filter_map(|path| path.parent()))?;
            self.called(root, String::new(), |globals, callback| {
                lore::file::unstage(globals, args, callback)
            })
            .await
        })
    }

    pub fn discard(&self, root: &Path, paths: &[PathBuf]) -> Result<LoreOutcome> {
        named(root, paths)?;
        self.change(root, paths, async || {
            require_files(root, paths)?;
            let planned = self.reset(root, paths, ON).await?;
            require_taken(root, paths, &left_out(&planned))?;
            let moves =
                planned.iter().any(|seen| matches!(seen, Seen::Reset { moved_from: Some(_), .. }));
            require_no_link(root, touched(&planned))?;
            if moves {
                let listed = self
                    .called(root, String::new(), |globals, callback| {
                        scanned(root, only_looking(globals), callback, true)
                    })
                    .await?;
                require_no_link(root, unstaged_moves(&listed))?;
            }
            let size = if moves { paths.len().max(1) } else { DISCARD_GROUP };
            let mut done = Vec::new();
            for group in paths.chunks(size) {
                let first = done.is_empty();
                require_files(root, group)
                    .map_err(|error| if first { error } else { unfinished(error) })?;
                done.push(self.reset(root, group, OFF).await.map_err(|error| match error {
                    Error::Lore { refusal: LoreRefusal::InUse, .. } if first => error,
                    _ => unfinished(error),
                })?);
            }
            Ok(done.into_iter().flatten().collect())
        })
    }

    async fn reset(&self, root: &Path, paths: &[PathBuf], dry_run: u8) -> Result<Vec<Seen>> {
        let args = lore::file::LoreFileResetArgs {
            paths: named(root, paths)?,
            revision: LoreString::default(),
            purge: ON,
        };
        self.called(root, String::new(), |globals, callback| {
            lore::file::reset(LoreGlobalArgs { dry_run, ..globals }, args, callback)
        })
        .await
    }

    pub fn stage(&self, root: &Path, paths: &[PathBuf]) -> Result<LoreOutcome> {
        let args = lore::file::LoreFileStageArgs {
            paths: named(root, paths)?,
            case_change: CASE_CHANGE_IS_AN_ERROR,
            scan: ON,
        };
        self.change(root, paths, async || {
            require_no_link(root, paths.iter().map(PathBuf::as_path))?;
            self.called(root, String::new(), |globals, callback| {
                lore::file::stage(globals, args, callback)
            })
            .await
        })
    }

    pub fn commit(&self, root: &Path, message: String, author: String) -> Result<LoreOutcome> {
        let args = lore::revision::LoreRevisionCommitArgs {
            message: message.into(),
            ..Default::default()
        };
        let committed = self.write(root, async || {
            let staged = self
                .called(root, String::new(), |globals, callback| {
                    scanned(root, only_looking(globals), callback, false)
                })
                .await?;
            require_no_link(root, read_by_a_commit(&staged))?;
            self.called(root, author, |globals, callback| {
                lore::revision::commit(globals, args, callback)
            })
            .await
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

    fn change(
        &self,
        root: &Path,
        paths: &[PathBuf],
        work: impl AsyncFnOnce() -> Result<Vec<Seen>>,
    ) -> Result<LoreOutcome> {
        require_taken(root, paths, &left_out(&self.write(root, work)?))?;
        Ok(LoreOutcome::Changed)
    }

    pub(crate) fn run<Call: Future<Output = i32>>(
        &self,
        root: &Path,
        identity: String,
        call: impl FnOnce(LoreGlobalArgs, LoreEventCallback) -> Call,
    ) -> Result<Vec<Seen>> {
        lore::runtime().block_on(self.called(root, identity, call))
    }

    pub(crate) fn write<Outcome>(
        &self,
        root: &Path,
        work: impl AsyncFnOnce() -> Result<Outcome>,
    ) -> Result<Outcome> {
        let control = control_directory(root)?;
        lore::runtime().block_on(async {
            let hold = try_hold_immutable_store(&control).await;
            match hold {
                ImmutableStoreHold::Held(_) => {}
                ImmutableStoreHold::Busy => {
                    return Err(refused(LoreRefusal::InUse, control.display().to_string()));
                }
                ImmutableStoreHold::Nothing => {
                    return Err(refused(LoreRefusal::Unreadable, "its store cannot be locked"));
                }
            }
            require_known(root)?;
            let outcome = work().await;
            drop(hold);
            outcome
        })
    }

    pub(crate) async fn called<Call: Future<Output = i32>>(
        &self,
        root: &Path,
        identity: String,
        call: impl FnOnce(LoreGlobalArgs, LoreEventCallback) -> Call,
    ) -> Result<Vec<Seen>> {
        self.settled(root).await?;
        let (sender, seen) = mpsc::channel();
        let callback: LoreEventCallback = Some(Box::new(move |event: &LoreEvent| {
            tell(event);
            if let Some(event) = noted(event) {
                drop(sender.send(event));
            }
        }));
        let status = call(self.globals(root, identity), callback).await;
        let seen: Vec<Seen> = seen.try_iter().collect();
        if status == SUCCESS {
            return Ok(seen);
        }
        let said: Vec<String> = seen
            .into_iter()
            .filter_map(|seen| match seen {
                Seen::Complained(message) => Some(message),
                _ => None,
            })
            .collect();
        Err(failed(status, &said.join("; ")))
    }

    pub(crate) async fn settled(&self, root: &Path) -> Result<()> {
        let globals = self.globals(root, String::new());
        let args = lore::repository::LoreRepositoryFlushArgs {};
        match lore::repository::flush(globals, args, None).await {
            SUCCESS => Ok(()),
            status => Err(failed(status, "the call before it did not end")),
        }
    }

    pub(crate) fn globals(&self, root: &Path, identity: String) -> LoreGlobalArgs {
        LoreGlobalArgs {
            repository_path: root.into(),
            working_directory: root.into(),
            identity: identity.into(),
            offline: ON,
            no_gc: ON,
            no_background_flush: ON,
            sync_data: ON,
            no_block: ON,
            cancel_token: self.token,
            ..Default::default()
        }
    }
}

pub(crate) fn failed(status: i32, said: &str) -> Error {
    let refusal = match status {
        BUSY => LoreRefusal::InUse,
        STOPPED => LoreRefusal::Stopped,
        NOTHING_STAGED => LoreRefusal::NothingStaged,
        status => match LoreErrorCode::from_ffi_code(status) {
            LoreErrorCode::NotAuthenticated | LoreErrorCode::TokenNotFound => {
                LoreRefusal::NotSignedIn
            }
            LoreErrorCode::NotAuthorized => LoreRefusal::NotAllowed,
            LoreErrorCode::Disconnected
            | LoreErrorCode::NotConnected
            | LoreErrorCode::ServiceUnavailable
            | LoreErrorCode::Maintenance
            | LoreErrorCode::SlowDown => LoreRefusal::ServerUnreachable,
            LoreErrorCode::NoRemote => LoreRefusal::NoServer,
            LoreErrorCode::BranchAdvanced | LoreErrorCode::Divergent => LoreRefusal::Diverged,
            LoreErrorCode::LocalModifications => LoreRefusal::LocalChangeInTheWay,
            _ => LoreRefusal::Failed,
        },
    };
    refused(refusal, format!("Lore status {status}: {said}"))
}

fn unfinished(error: Error) -> Error {
    refused(LoreRefusal::DiscardUnfinished, error.to_string())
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
        LoreEvent::RepositoryStatusRevision(at) => Some(Seen::At(Position::of(at))),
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
        LoreEvent::FileResetFile(file) => Some(Seen::Reset {
            path: file.path.to_string(),
            moved_from: (!file.from_path.is_empty()).then(|| file.from_path.to_string()),
        }),
        LoreEvent::RevisionSyncFile(file) => Some(Seen::Written {
            path: file.path.to_string(),
            is_new: matches!(
                file.action,
                LoreFileAction::Add | LoreFileAction::Copy | LoreFileAction::Move
            ),
        }),
        LoreEvent::RevisionSyncRevision(at) => Some(Seen::Synced { branch: at.branch.to_string() }),
        LoreEvent::PathIgnore(ignored) => Some(Seen::LeftOut(ignored.path.to_string())),
        LoreEvent::Complete(complete) if complete.status != SUCCESS => {
            Some(Seen::Complained(complete.error.message.to_string()))
        }
        _ => None,
    }
}

pub(crate) fn only_looking(globals: LoreGlobalArgs) -> LoreGlobalArgs {
    LoreGlobalArgs { dry_run: ON, local: ON, ..globals }
}

fn read_by_a_commit(seen: &[Seen]) -> impl Iterator<Item = &Path> {
    seen.iter().filter_map(|seen| match seen {
        Seen::Changed(entry) if entry.staged && entry.action != LoreAction::Deleted => {
            Some(Path::new(&entry.path))
        }
        _ => None,
    })
}

fn left_out(seen: &[Seen]) -> Vec<&str> {
    seen.iter()
        .filter_map(|seen| match seen {
            Seen::LeftOut(path) => Some(path.as_str()),
            _ => None,
        })
        .collect()
}

fn unstaged_moves(seen: &[Seen]) -> impl Iterator<Item = &Path> {
    seen.iter()
        .filter_map(|seen| match seen {
            Seen::Changed(entry) if !entry.staged => {
                let from = entry.moved_from.as_ref()?;
                Some([&entry.path, from])
            }
            _ => None,
        })
        .flatten()
        .map(Path::new)
}

fn touched(seen: &[Seen]) -> impl Iterator<Item = &Path> {
    seen.iter()
        .filter_map(|seen| match seen {
            Seen::Reset { path, moved_from } => Some(std::iter::once(path).chain(moved_from)),
            _ => None,
        })
        .flatten()
        .map(Path::new)
}
