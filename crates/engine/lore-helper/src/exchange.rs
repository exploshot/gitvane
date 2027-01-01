use std::collections::BTreeSet;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};

use engine_lore_wire::{
    LoreAddress, LoreExchange, LoreOutcome, LoreProgress, LoreReply, LoreServer, refused,
};
use lore::interface::{LoreEvent, LoreGlobalArgs, LoreSharedStoreMode, LoreString};
use lore::repository::LoreVfsType;
use lore_base::runtime::LORE_CONTEXT;
use lore_revision::event::LoreErrorDetail;
use lore_revision::interface::ExecutionContext;
use lore_revision::relay::EventDispatcher;
use lore_revision::repository::status::LoreRepositoryStatusRevisionEventData;
use lore_transport::{EnvironmentConfig, ProtocolError};
use shared_errors::{Error, LoreRefusal, Result};

use crate::calls::{OFF, ON, Seen, Session, failed, only_looking};
use crate::format::require_known;
use crate::paths::{require_free, require_no_link};
use crate::scan::{located, scanned};

const CLONE_FOLDER_PREFIX: &str = ".gitvane-lore-";
const CLONE_FOLDER: &str = "clone";
const PATH_SEPARATOR: char = '/';

pub(crate) struct Position {
    branch: String,
    latest: String,
    number: u64,
    remote: Option<(String, u64)>,
    is_local_ahead: bool,
    is_remote_ahead: bool,
    answer: Option<LoreRefusal>,
}

impl Position {
    pub(crate) fn of(at: &LoreRepositoryStatusRevisionEventData) -> Self {
        let answer = if at.remote_unauthenticated != 0 {
            Some(LoreRefusal::NotSignedIn)
        } else if at.remote_available == 0 {
            Some(LoreRefusal::ServerUnreachable)
        } else if at.remote_authorized == 0 {
            Some(LoreRefusal::NotAllowed)
        } else {
            None
        };
        Self {
            branch: at.branch_name.to_string(),
            latest: at.revision_local.to_string(),
            number: at.revision_local_number,
            remote: (at.remote_branch_exist != 0)
                .then(|| (at.revision_remote.to_string(), at.revision_remote_number)),
            is_local_ahead: at.is_local_ahead != 0,
            is_remote_ahead: at.is_remote_ahead != 0,
            answer,
        }
    }

    pub(crate) fn into_branch(self) -> String {
        self.branch
    }

    fn checked(self, server: &LoreServer) -> Result<Self> {
        if let Some(refusal) = self.answer {
            return Err(refused(refusal, &server.url));
        }
        let is_compared = self.is_local_ahead || self.is_remote_ahead;
        match &self.remote {
            Some((remote, _)) if *remote != self.latest && !is_compared => {
                Err(refused(LoreRefusal::Failed, "the newest revision of the server is unreadable"))
            }
            _ => Ok(self),
        }
    }

    fn arriving(&self) -> Option<(String, u64)> {
        self.remote.clone().filter(|_| self.is_remote_ahead)
    }

    fn exchanged(self, moved: Option<(String, u64)>) -> LoreExchange {
        let Self { branch, latest, number, .. } = self;
        let (revision, number) = match moved {
            Some(moved) => moved,
            None => (latest.clone(), number),
        };
        LoreExchange { branch, before: latest, revision, number }
    }
}

impl Session {
    pub(crate) fn require_server(&self, root: &Path, server: &LoreServer) -> Result<()> {
        let Some(named) = engine_lore::configured_server(root)? else {
            return Err(refused(LoreRefusal::NoServer, root.display().to_string()));
        };
        let (named, asked) = (LoreAddress::parse(&named)?, server.checked()?);
        if named.url() != asked.url() {
            return Err(refused(LoreRefusal::HostNotConfirmed, named.host()));
        }
        self.require_hosts(root, server)
    }

    fn require_hosts(&self, root: &Path, server: &LoreServer) -> Result<()> {
        let address = server.checked()?;
        let execution =
            ExecutionContext::new_client(self.globals(root, String::new()), silent_dispatcher());
        let asking = LORE_CONTEXT.scope(Arc::new(execution), environment(address.url()));
        let environment = lore::runtime().block_on(asking).map_err(|error| {
            let detail = LoreErrorDetail::from_error(&error);
            failed(detail.error_code, &detail.message.to_string())
        })?;
        named_by(&environment)
            .into_iter()
            .filter(|(url, _)| !url.is_empty())
            .try_for_each(|(url, signs_in)| server.require_named(url, signs_in))
    }

    pub(crate) fn fetch(&self, root: &Path, server: &LoreServer) -> Result<LoreOutcome> {
        let fetched = self.write(root, async || {
            let at = self.position(root, server).await?;
            if let Some((revision, _)) = &at.remote {
                self.prefetch(root, server, revision).await?;
            }
            let arriving = at.arriving();
            Ok(at.exchanged(arriving))
        });
        fetched.map(LoreOutcome::Exchanged)
    }

    pub(crate) fn pull(&self, root: &Path, server: &LoreServer) -> Result<LoreOutcome> {
        let pulled = self.write(root, async || {
            let at = self.position(root, server).await?;
            let Some(arriving) = at.arriving() else { return Ok(at.exchanged(None)) };
            if at.is_local_ahead {
                return Err(refused(LoreRefusal::Diverged, at.branch));
            }
            let changed = self
                .called(root, String::new(), |globals, callback| {
                    scanned(root, only_looking(globals), callback, true)
                })
                .await?;
            require_nothing_staged(&changed)?;
            let (revision, _) = &arriving;
            self.prefetch(root, server, revision).await?;
            let planned = self.sync(root, server, revision, ON).await?;
            require_out_of_the_way(&changed, &planned)?;
            require_no_link(root, written(&planned).map(|(path, _)| path))?;
            let added = written(&planned).filter(|(_, is_new)| *is_new).map(|(path, _)| path);
            require_free(root, added)?;
            self.sync(root, server, revision, OFF).await?;
            Ok(at.exchanged(Some(arriving)))
        });
        pulled.map(LoreOutcome::Exchanged)
    }

    pub(crate) fn push(&self, root: &Path, server: &LoreServer) -> Result<LoreOutcome> {
        let pushed = self.write(root, async || {
            let at = self.position(root, server).await?;
            if at.is_local_ahead && at.is_remote_ahead {
                return Err(refused(LoreRefusal::Diverged, at.branch));
            }
            if at.remote.is_some() && !at.is_local_ahead {
                return Ok(at.exchanged(None));
            }
            let args = lore::branch::LoreBranchPushArgs {
                branch: LoreString::default(),
                fast_forward_merge: OFF,
            };
            self.called(root, String::new(), |globals, callback| {
                lore::branch::push(connected(globals, server), args, callback)
            })
            .await?;
            let after = self
                .position(root, server)
                .await
                .map_err(|error| refused(LoreRefusal::OutcomeUnknown, error.to_string()))?;
            let arrived = after.remote.clone().filter(|_| !after.is_local_ahead);
            let arrived = arrived.ok_or_else(|| {
                refused(LoreRefusal::OutcomeUnknown, "the server does not show the pushed revision")
            })?;
            let before = at.remote.iter().map(|(revision, _)| revision.as_str()).collect();
            Ok(LoreExchange { before, ..at.exchanged(Some(arrived)) })
        });
        pushed.map(LoreOutcome::Exchanged)
    }

    pub(crate) fn clone_into(
        &self,
        root: &Path,
        repository: &str,
        server: &LoreServer,
    ) -> Result<LoreOutcome> {
        let taken = || refused(LoreRefusal::FolderTaken, root.display().to_string());
        let parent = root.parent().ok_or_else(taken)?;
        require_empty(root)?;
        self.require_hosts(parent, server)?;
        let address = server.checked()?;
        let args = lore::repository::LoreRepositoryCloneArgs {
            repository_url: format!("{}{PATH_SEPARATOR}{repository}", address.url()).into(),
            vfs: LoreVfsType::None,
            use_shared_store: LoreSharedStoreMode::Disabled,
            ..Default::default()
        };
        let waiting = tempfile::Builder::new()
            .prefix(CLONE_FOLDER_PREFIX)
            .tempdir_in(parent)
            .map_err(unwritten)?;
        let folder = waiting.path().join(CLONE_FOLDER);
        self.run(&folder, String::new(), |globals, callback| {
            lore::repository::clone(connected(globals, server), args, callback)
        })?;
        lore::runtime().block_on(self.settled(&folder))?;
        require_known(&folder)?;
        let cloned = self.run(&folder, String::new(), |globals, callback| {
            located(only_looking(globals), callback)
        })?;
        let at = found(cloned)?;
        std::fs::rename(&folder, root).map_err(|error| match error.kind() {
            ErrorKind::DirectoryNotEmpty | ErrorKind::AlreadyExists => taken(),
            _ => unwritten(error),
        })?;
        self.run(root, String::new(), |globals, callback| {
            let args = lore::repository::LoreRepositoryUpdatePathArgs {};
            lore::repository::repository_update_path(globals, args, callback)
        })?;
        lore::runtime().block_on(self.settled(root))?;
        Ok(LoreOutcome::Exchanged(at.exchanged(None)))
    }

    async fn position(&self, root: &Path, server: &LoreServer) -> Result<Position> {
        let seen = self
            .called(root, String::new(), |globals, callback| {
                let globals = LoreGlobalArgs { dry_run: ON, ..connected(globals, server) };
                located(globals, callback)
            })
            .await?;
        found(seen)?.checked(server)
    }

    async fn prefetch(&self, root: &Path, server: &LoreServer, revision: &str) -> Result<()> {
        let args = lore::repository::LoreRepositoryPrefetchArgs {
            repository_url: LoreString::default(),
            revision: revision.into(),
            prefetch: LoreString::default(),
            all: ON,
            shared_store_path: LoreString::default(),
        };
        let fetched = self.called(root, String::new(), |globals, callback| {
            lore::repository::prefetch(connected(globals, server), args, callback)
        });
        fetched.await.map(drop)
    }

    async fn sync(
        &self,
        root: &Path,
        server: &LoreServer,
        revision: &str,
        dry_run: u8,
    ) -> Result<Vec<Seen>> {
        let args = lore::revision::LoreRevisionSyncArgs {
            revision: revision.into(),
            ..Default::default()
        };
        self.called(root, String::new(), |globals, callback| {
            let globals = LoreGlobalArgs { dry_run, ..connected(globals, server) };
            lore::revision::sync(globals, args, callback)
        })
        .await
    }
}

fn silent_dispatcher() -> EventDispatcher {
    EventDispatcher::new(None)
}

async fn environment(url: &str) -> std::result::Result<EnvironmentConfig, ProtocolError> {
    let (address, protocol) = lore_transport::parse(url)?;
    protocol.environment(Weak::new(), address.as_str()).await?.get().await
}

fn named_by(environment: &EnvironmentConfig) -> Vec<(&str, bool)> {
    let mut named = Vec::new();
    if let Some(endpoint) = &environment.endpoint {
        let content = [
            &endpoint.repository_url,
            &endpoint.storage_url,
            &endpoint.revision_url,
            &endpoint.lock_url,
            &endpoint.notification_url,
        ];
        named.extend(content.into_iter().flatten().map(|url| (url.as_str(), false)));
        let sign_in = [&endpoint.auth_url, &endpoint.user_url];
        named.extend(sign_in.into_iter().flatten().map(|url| (url.as_str(), true)));
    }
    if let Some(oidc) = &environment.oidc {
        named.push((oidc.issuer.as_str(), true));
        named.extend(oidc.token_exchange_issuer.iter().map(|url| (url.as_str(), true)));
    }
    named
}

fn connected(globals: LoreGlobalArgs, server: &LoreServer) -> LoreGlobalArgs {
    let token = server.token.as_ref().map(|token| token.expose().to_owned());
    LoreGlobalArgs { offline: OFF, identity_token: token.into(), ..globals }
}

fn found(seen: Vec<Seen>) -> Result<Position> {
    seen.into_iter()
        .find_map(|seen| match seen {
            Seen::At(position) => Some(position),
            _ => None,
        })
        .ok_or_else(|| refused(LoreRefusal::Failed, "the repository names no position"))
}

fn require_empty(root: &Path) -> Result<()> {
    match std::fs::read_dir(root) {
        Ok(mut entries) if entries.next().is_none() => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(()),
        _ => Err(refused(LoreRefusal::FolderTaken, root.display().to_string())),
    }
}

fn require_nothing_staged(changed: &[Seen]) -> Result<()> {
    let staged = changed.iter().find_map(|seen| match seen {
        Seen::Changed(entry) if entry.staged => Some(&entry.path),
        _ => None,
    });
    match staged {
        Some(path) => Err(refused(LoreRefusal::StagedInTheWay, path)),
        None => Ok(()),
    }
}

fn written(planned: &[Seen]) -> impl Iterator<Item = (&Path, bool)> {
    planned.iter().filter_map(|seen| match seen {
        Seen::Written { path, is_new } => Some((Path::new(path), *is_new)),
        _ => None,
    })
}

fn require_out_of_the_way(changed: &[Seen], planned: &[Seen]) -> Result<()> {
    let files: BTreeSet<PathBuf> = written(planned).map(|(path, _)| folded(path)).collect();
    let folders: BTreeSet<&Path> = files.iter().flat_map(|path| path.ancestors().skip(1)).collect();
    let in_the_way = |path: &&String| {
        let path = folded(Path::new(path));
        folders.contains(path.as_path()) || path.ancestors().any(|part| files.contains(part))
    };
    let mine = changed.iter().filter_map(|seen| match seen {
        Seen::Changed(entry) if !entry.folder => Some(entry),
        _ => None,
    });
    let mut mine = mine.flat_map(|entry| std::iter::once(&entry.path).chain(&entry.moved_from));
    match mine.find(in_the_way) {
        Some(path) => Err(refused(LoreRefusal::LocalChangeInTheWay, path)),
        None => Ok(()),
    }
}

fn folded(path: &Path) -> PathBuf {
    path.to_string_lossy().to_lowercase().into()
}

fn unwritten(error: std::io::Error) -> Error {
    refused(LoreRefusal::Failed, error.to_string())
}

pub(crate) fn tell(event: &LoreEvent) {
    let (done, total) = match event {
        LoreEvent::RevisionSyncProgress(sync) => (sync.bytes_update, sync.bytes_update_total),
        LoreEvent::BranchPushFragmentProgress(push) => (push.bytes_transferred, push.bytes_total),
        LoreEvent::RepositoryCloneProgress(clone) => {
            (clone.count.bytes_transferred, clone.count.bytes_total)
        }
        LoreEvent::RepositoryPrefetchProgress(fetch) => (fetch.count.bytes_fetched, 0),
        _ => return,
    };
    if let Ok(line) = LoreReply::Working(LoreProgress { done, total }).line() {
        let mut output = std::io::stdout().lock();
        drop(output.write_all(&line).and_then(|()| output.flush()));
    }
}
