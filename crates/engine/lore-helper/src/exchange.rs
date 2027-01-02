use std::collections::BTreeSet;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::Duration;

use engine_lore::MAX_HISTORY_REVISIONS;
use engine_lore_wire::{
    LoreAddress, LoreExchange, LoreOutcome, LoreProgress, LoreReply, LoreServer, refused,
};
use lore::interface::{LoreEvent, LoreGlobalArgs, LoreSharedStoreMode, LoreString};
use lore::repository::LoreVfsType;
use lore_base::runtime::LORE_CONTEXT;
use lore_credential::identity_from_token;
use lore_revision::event::LoreErrorDetail;
use lore_revision::interface::ExecutionContext;
use lore_revision::lore::RepositoryId;
use lore_revision::protocol::connect;
use lore_revision::relay::EventDispatcher;
use lore_revision::repository::status::LoreRepositoryStatusRevisionEventData;
use lore_transport::auth::oidc::discovery::discover;
use lore_transport::{Connection, EnvironmentConfig, ProtocolError};
use shared_errors::{Error, LoreRefusal, Result};
use tempfile::NamedTempFile;

use crate::calls::{OFF, ON, Seen, Session, failed, only_looking};
use crate::format::require_known;
use crate::paths::{
    require_free, require_known_links, require_no_git, require_no_git_inside, require_no_link,
};
use crate::scan::{located, scanned};

const REMEMBERED_REVISIONS: u32 = MAX_HISTORY_REVISIONS as u32;
const SIDE_LINE_REVISIONS: u32 = 64;
const CLONE_FOLDER: &str = "clone";
const PATH_SEPARATOR: char = '/';
const ROOT_LINE: &str = "/\n";
const ARRIVAL_INTERVAL: Duration = Duration::from_secs(1);
const OTHER_BRANCH: &str = "the revision of the server belongs to another branch";
const UNREADABLE_ON_SERVER: &str = "the newest revision of the server is unreadable";
const NAMELESS_TOKEN: &str = "the sign-in token names nobody";
const NO_WAITING_FOLDER: &str = "the folder for the unfinished clone does not lie beside the clone";

pub(crate) struct Position {
    id: String,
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
            id: at.branch.to_string(),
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

    fn checked(mut self, root: &Path, server: &LoreServer) -> Result<Self> {
        if let Some(refusal) = self.answer {
            return Err(refused(refusal, &server.url));
        }
        let is_compared = self.is_local_ahead || self.is_remote_ahead;
        if let Some((remote, _)) = &self.remote
            && *remote != self.latest
            && !is_compared
        {
            if !holds(root, remote)? {
                let detail = format!("{UNREADABLE_ON_SERVER}: {remote}");
                return Err(refused(LoreRefusal::Failed, detail));
            }
            self.is_local_ahead = true;
        }
        Ok(self)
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
    pub(crate) fn require_server(
        &self,
        root: &Path,
        server: &LoreServer,
    ) -> Result<Arc<Connection>> {
        let Some(url) = engine_lore::configured_server(root)? else {
            return Err(refused(LoreRefusal::NoServer, root.display().to_string()));
        };
        let (named, asked) = (LoreAddress::parse(&url)?, server.checked()?);
        if named.url() != asked.url() {
            return Err(refused(LoreRefusal::HostNotConfirmed, named.host()));
        }
        let author = engine_lore::configured_author(root)?.filter(|_| server.token.is_none());
        self.reach(root, &url, author.into_iter().collect(), server)
    }

    fn reach(
        &self,
        root: &Path,
        url: &str,
        identity: String,
        server: &LoreServer,
    ) -> Result<Arc<Connection>> {
        let globals = connected(self.globals(root, identity), server);
        let identity = globals.identity.to_string();
        if server.token.is_some() && identity.is_empty() {
            return Err(refused(LoreRefusal::NotSignedIn, NAMELESS_TOKEN));
        }
        let execution = ExecutionContext::new_client(globals, silent_dispatcher());
        let reaching = LORE_CONTEXT.scope(Arc::new(execution), async {
            require_hosts(&environment(url).await.map_err(unreached)?, server).await?;
            let connection =
                connect(url, &identity, RepositoryId::default()).await.map_err(unreached)?;
            require_hosts(&connection.environment, server).await?;
            Ok::<_, Error>(connection)
        });
        lore::runtime().block_on(reaching)
    }

    pub(crate) fn fetch(&self, root: &Path, server: &LoreServer) -> Result<LoreOutcome> {
        let fetched = self.write(root, async || {
            let at = self.position(root, server).await?;
            if let Some((revision, _)) = &at.remote {
                self.prefetch(root, server, revision, None).await?;
                self.remember(root, server, revision).await?;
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
            self.prefetch(root, server, revision, None).await?;
            self.remember(root, server, revision).await?;
            self.settled(root).await?;
            let links = |revision| engine_lore::links(root, revision, &|| Ok(()));
            require_known_links(&links(None)?, &links(Some(revision.as_str()))?)?;
            let planned = self.sync(root, server, revision, ON).await?;
            require_branch(&planned, &at.id)?;
            require_no_git(written(&planned).map(|(path, _)| path))?;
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
        waiting: &Path,
        server: &LoreServer,
    ) -> Result<LoreOutcome> {
        let taken = || refused(LoreRefusal::FolderTaken, root.display().to_string());
        let parent = root.parent().ok_or_else(taken)?;
        require_empty(root)?;
        let folder = waiting.join(CLONE_FOLDER);
        if waiting.parent() != Some(parent) || folder.exists() {
            return Err(refused(LoreRefusal::Failed, NO_WAITING_FOLDER));
        }
        let address = server.checked()?;
        let connection = self.reach(parent, address.url(), String::new(), server)?;
        let args = lore::repository::LoreRepositoryCloneArgs {
            repository_url: format!("{}{PATH_SEPARATOR}{repository}", address.url()).into(),
            vfs: LoreVfsType::None,
            use_shared_store: LoreSharedStoreMode::Disabled,
            ..Default::default()
        };
        self.run(&folder, String::new(), |globals, callback| {
            lore::repository::clone(connected(globals, server), args, callback)
        })?;
        require_known(&folder)?;
        let cloned = self.run(&folder, String::new(), |globals, callback| {
            located(only_looking(globals), callback)
        })?;
        let at = found(cloned)?;
        lore::runtime().block_on(async {
            self.remember(&folder, server, &at.latest).await?;
            self.settled(&folder).await
        })?;
        drop(connection);
        require_no_git_inside(&folder)?;
        std::fs::rename(&folder, root).map_err(|error| match error.kind() {
            ErrorKind::DirectoryNotEmpty | ErrorKind::AlreadyExists | ErrorKind::NotADirectory => {
                taken()
            }
            _ => unwritten(error),
        })?;
        let lasting = Self::without_cancel();
        lasting
            .run(root, String::new(), |globals, callback| {
                let args = lore::repository::LoreRepositoryUpdatePathArgs {};
                lore::repository::repository_update_path(globals, args, callback)
            })
            .and_then(|_| lore::runtime().block_on(lasting.settled(root)))
            .map_err(|error| refused(LoreRefusal::OutcomeUnknown, error.to_string()))?;
        Ok(LoreOutcome::Exchanged(at.exchanged(None)))
    }

    pub(crate) fn load_history(
        &self,
        root: &Path,
        server: &LoreServer,
        revisions: &[String],
    ) -> Result<LoreOutcome> {
        self.write(root, async || {
            for revision in revisions {
                let absent = engine_lore::absent_revisions(root, [revision.clone()], &|| Ok(()))?;
                if !absent.is_empty() {
                    self.remember(root, server, revision).await?;
                }
            }
            Ok(LoreOutcome::Loaded)
        })
    }

    pub(crate) fn load_changes(
        &self,
        root: &Path,
        server: &LoreServer,
        revision: &str,
        paths: Option<&[String]>,
    ) -> Result<LoreOutcome> {
        self.write(root, async || {
            self.load_files(root, server, revision, &[]).await?;
            let shown = engine_lore::revision(root, revision, &|| Ok(()))?;
            let before = shown.parents.first();
            if let Some(before) = before {
                self.load_files(root, server, before, &[]).await?;
            }
            let files = engine_lore::absent_files(root, revision, paths, &|| Ok(()))?;
            if files.is_empty() {
                return Ok(LoreOutcome::Loaded);
            }
            let new: Vec<_> = files.iter().map(|file| file.path.as_str()).collect();
            self.load_files(root, server, revision, &new).await?;
            if let Some(before) = before {
                let old = files.iter().map(|file| match &file.moved_from {
                    Some(from) => from.as_str(),
                    None => file.path.as_str(),
                });
                self.load_files(root, server, before, &old.collect::<Vec<_>>()).await?;
            }
            Ok(LoreOutcome::Loaded)
        })
    }

    pub(crate) fn load_file(
        &self,
        root: &Path,
        server: &LoreServer,
        revision: &str,
        path: &str,
    ) -> Result<LoreOutcome> {
        self.write(root, async || {
            self.load_files(root, server, revision, &[]).await?;
            match engine_lore::file_at(root, revision, path, &|| Ok(())) {
                Err(Error::Lore { refusal: LoreRefusal::NotOnThisComputer, .. }) => {
                    self.load_files(root, server, revision, &[path]).await?;
                }
                found => drop(found?),
            }
            Ok(LoreOutcome::Loaded)
        })
    }

    async fn load_files(
        &self,
        root: &Path,
        server: &LoreServer,
        revision: &str,
        files: &[&str],
    ) -> Result<()> {
        let list = listed(files)?;
        self.prefetch(root, server, revision, Some(list.path())).await?;
        self.settled(root).await
    }

    async fn position(&self, root: &Path, server: &LoreServer) -> Result<Position> {
        let seen = self
            .called(root, String::new(), |globals, callback| {
                let globals = LoreGlobalArgs { dry_run: ON, ..connected(globals, server) };
                located(globals, callback)
            })
            .await?;
        found(seen)?.checked(root, server)
    }

    async fn prefetch(
        &self,
        root: &Path,
        server: &LoreServer,
        revision: &str,
        only: Option<&Path>,
    ) -> Result<()> {
        let args = lore::repository::LoreRepositoryPrefetchArgs {
            repository_url: LoreString::default(),
            revision: revision.into(),
            prefetch: only.map_or_default(LoreString::from),
            all: u8::from(only.is_none()),
            shared_store_path: LoreString::default(),
        };
        let fetched = self.called(root, String::new(), |globals, callback| {
            let globals = LoreGlobalArgs { cache: ON, ..connected(globals, server) };
            lore::repository::prefetch(globals, args, callback)
        });
        fetched.await.map(drop)
    }

    async fn remember(&self, root: &Path, server: &LoreServer, revision: &str) -> Result<()> {
        self.remember_line(root, server, revision, REMEMBERED_REVISIONS).await?;
        let (mut asked, mut length) = (BTreeSet::new(), SIDE_LINE_REVISIONS);
        loop {
            self.settled(root).await?;
            let mut missing = missing_lines(root, revision)?;
            missing.retain(|side| asked.insert(side.clone()));
            if missing.is_empty() {
                return Ok(());
            }
            for side in &missing {
                self.remember_line(root, server, side, length).await?;
            }
            length = length.saturating_mul(2).min(REMEMBERED_REVISIONS);
        }
    }

    async fn remember_line(
        &self,
        root: &Path,
        server: &LoreServer,
        revision: &str,
        length: u32,
    ) -> Result<()> {
        let args = lore::revision::LoreRevisionHistoryArgs {
            revision: revision.into(),
            length,
            ..Default::default()
        };
        let listed = self.called(root, String::new(), |globals, callback| {
            lore::revision::history(connected(globals, server), args, callback)
        });
        listed.await.map(drop)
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

fn unreached(error: ProtocolError) -> Error {
    let detail = LoreErrorDetail::from_error(&error);
    failed(detail.error_code, detail.message.as_ref())
}

async fn require_hosts(environment: &EnvironmentConfig, server: &LoreServer) -> Result<()> {
    named_by(environment)
        .into_iter()
        .filter(|(url, _)| !url.is_empty())
        .try_for_each(|(url, signs_in)| server.require_named(url, signs_in))?;
    let Some(oidc) = environment.oidc.as_ref().filter(|_| server.token.is_some()) else {
        return Ok(());
    };
    let issuer = match &oidc.token_exchange_issuer {
        Some(issuer) => issuer,
        None => &oidc.issuer,
    };
    let document = discover(issuer).await.map_err(|error| unreached(error.into()))?;
    server.require_named(&document.token_endpoint, true)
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
    let globals = LoreGlobalArgs { offline: OFF, ..globals };
    let Some(token) = &server.token else { return globals };
    let token = token.expose();
    LoreGlobalArgs {
        identity: identity_from_token(token).into(),
        identity_token: token.into(),
        ..globals
    }
}

fn found(seen: Vec<Seen>) -> Result<Position> {
    seen.into_iter()
        .find_map(|seen| match seen {
            Seen::At(position) => Some(position),
            _ => None,
        })
        .ok_or_else(|| refused(LoreRefusal::Failed, "the repository names no position"))
}

fn listed(files: &[&str]) -> Result<NamedTempFile> {
    let mut lines = String::from(ROOT_LINE);
    for file in files.iter().filter(|file| !file.contains(char::is_control)) {
        lines.push_str(file);
        lines.push('\n');
    }
    let mut list = NamedTempFile::new().map_err(unwritten)?;
    list.write_all(lines.as_bytes()).and_then(|()| list.flush()).map_err(unwritten)?;
    Ok(list)
}

fn missing_lines(root: &Path, revision: &str) -> Result<Vec<String>> {
    let from = [revision.to_owned()];
    let known = match engine_lore::history(root, Some(&from), MAX_HISTORY_REVISIONS, &|| Ok(())) {
        Err(Error::Lore { refusal: LoreRefusal::TooLarge, .. }) => return Ok(Vec::new()),
        known => known?,
    };
    let unread = known.revisions.into_iter().filter(|one| one.damage.is_some()).map(|one| one.id);
    engine_lore::absent_revisions(root, known.awaited.into_iter().chain(unread), &|| Ok(()))
}

fn holds(root: &Path, revision: &str) -> Result<bool> {
    let known = engine_lore::history(root, None, MAX_HISTORY_REVISIONS, &|| Ok(()))?;
    Ok(known.revisions.iter().any(|known| known.id == revision))
}

fn require_empty(root: &Path) -> Result<()> {
    match std::fs::read_dir(root).map(|mut entries| entries.next().is_none()) {
        Ok(true) => Ok(()),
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

fn require_branch(planned: &[Seen], branch: &str) -> Result<()> {
    let is_other = |seen: &Seen| matches!(seen, Seen::Synced { branch: other } if other != branch);
    if planned.iter().any(is_other) {
        return Err(refused(LoreRefusal::Failed, OTHER_BRANCH));
    }
    Ok(())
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
    let (done, total, steps) = match event {
        LoreEvent::RevisionSyncProgress(sync) => {
            let files = sync.file_update + sync.file_delete;
            (sync.bytes_update, sync.bytes_update_total, files as u64)
        }
        LoreEvent::BranchPushFragmentProgress(push) => {
            (push.bytes_transferred, push.bytes_total, push.complete)
        }
        LoreEvent::RepositoryCloneProgress(clone) => {
            let count = &clone.count;
            (count.bytes_transferred, count.bytes_total, count.file_count + count.file_complete)
        }
        LoreEvent::RepositoryPrefetchProgress(fetch) => {
            (fetch.count.bytes_fetched, 0, fetch.count.files)
        }
        LoreEvent::RevisionHistoryEntry(entry) => (0, 0, entry.revision_number),
        _ => return,
    };
    say(LoreProgress { done, total, steps });
}

pub fn tell_what_arrives() {
    let mut told = 0;
    loop {
        std::thread::sleep(ARRIVAL_INTERVAL);
        let arrived = lore_storage::remote_fetch_bytes();
        if arrived != told {
            told = arrived;
            say(LoreProgress { done: 0, total: 0, steps: arrived });
        }
    }
}

fn say(progress: LoreProgress) {
    if let Ok(line) = LoreReply::Working(progress).line() {
        let mut output = std::io::stdout().lock();
        drop(output.write_all(&line).and_then(|()| output.flush()));
    }
}
