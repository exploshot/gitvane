use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, OnceLock};

use git2::{
    Config, ErrorClass, ErrorCode, ObjectType, OdbLookupFlags, Oid, Repository,
    RepositoryInitOptions, Tree, TreeWalkMode,
};
use shared_errors::Error;

use crate::GitEnvironmentPolicy;
use crate::credentials::{
    CredentialSource, MissingCredentialSource, RemoteIdentity, RemoteIntent, RepositoryCredentials,
};
use crate::external_filter::cancellation;
use crate::git_environment::optional_config;
use crate::lfs_fetch::free_bytes;
use crate::remotes::{PromisedObjects, fetch_promised_objects, promised_fetch_url};
use crate::repository::{git_err, open_repository_path};
use crate::status::SparsePatterns;

const OPERATION: &str = "promised_objects";
const PARTIAL_CLONE_KEY: &str = "extensions.partialclone";
const PROMISOR_PATTERN: &str = "^remote\\..*\\.promisor$";
const REMOTE_PREFIX: &str = "remote.";
const PROMISOR_SUFFIX: &str = ".promisor";
const ATTRIBUTES_FILE: &[u8] = b".gitattributes";
const OBJECTS_DIRECTORY: &str = "objects";
const PACK_DIRECTORY: &str = "pack";
const QUARANTINE_PREFIX: &str = "tmp_objdir-promisor-";
const PACK_EXTENSION: &str = "pack";
const INDEX_EXTENSION: &str = "idx";
const PROMISOR_EXTENSION: &str = "promisor";
const MAX_WANTED_OBJECTS: usize = 4096;
const NOT_REQUESTED: &str = "it was not requested, because this operation does not use the network";
const NOT_SENT: &str = "the remote did not send it";
const STATE_UNAVAILABLE: &str = "the state of the object request is unavailable";
const CREDENTIALS_ALREADY_SET: &str = "the credentials for missing objects are already set";
const UNNAMED_PACK: &str = "a fetched pack has no name";
const PATH_SEPARATOR: u8 = b'/';
const DISK_FULL: &str = "the disk is full";
const CANCELLED: &str = "the request for missing files was cancelled";

pub(crate) struct Demand<'a> {
    pub(crate) source: &'a dyn CredentialSource,
    pub(crate) intent: RemoteIntent,
    pub(crate) cancelled: &'a dyn Fn() -> bool,
}

impl Demand<'_> {
    pub(crate) fn check(&self) -> Result<(), Error> {
        if (self.cancelled)() {
            return Err(Error::Git { operation: OPERATION, detail: CANCELLED.to_owned() });
        }
        Ok(())
    }
}

static CREDENTIALS: OnceLock<Arc<dyn RepositoryCredentials>> = OnceLock::new();

thread_local! {
    static REFUSED: RefCell<Option<(String, Error)>> = const { RefCell::new(None) };
}

pub fn configure_promisor_credentials(
    credentials: Arc<dyn RepositoryCredentials>,
) -> Result<(), Error> {
    CREDENTIALS
        .set(credentials)
        .map_err(|_| Error::Validation { reason: CREDENTIALS_ALREADY_SET.to_owned() })
}

fn failed(error: git2::Error) -> Error {
    git_err(OPERATION, error)
}

fn file_error(path: &Path, error: std::io::Error) -> Error {
    Error::Repo { operation: OPERATION, path: Some(path.to_path_buf()), detail: error.to_string() }
}

fn missing(oid: Oid, remote: &str, detail: String) -> Error {
    Error::PartialCloneObjectMissing { oid: oid.to_string(), remote: remote.to_owned(), detail }
}

pub(crate) fn refused_object(error: &git2::Error) -> Option<Error> {
    if error.code() != ErrorCode::NotFound || error.class() != ErrorClass::Odb {
        return None;
    }
    REFUSED.with_borrow(|refused| {
        refused
            .as_ref()
            .filter(|(oid, _)| error.message().contains(oid.as_str()))
            .map(|(_, refusal)| refusal.clone())
    })
}

pub(crate) fn object_lookup_error(
    repo: &Repository,
    oid: Oid,
    operation: &'static str,
    error: git2::Error,
) -> Result<Error, Error> {
    if let Some(refusal) = refused_object(&error) {
        return Ok(refusal);
    }
    if error.code() == ErrorCode::NotFound
        && let Some(remote) = promisor_remote(repo)?
    {
        return Ok(missing(oid, &remote, NOT_REQUESTED.to_owned()));
    }
    Ok(git_err(operation, error))
}

pub(crate) fn promisor_remote(repo: &Repository) -> Result<Option<String>, Error> {
    let config = repo.config().map_err(failed)?;
    match optional_config(config.get_string(PARTIAL_CLONE_KEY), OPERATION)? {
        Some(name) if !name.is_empty() => Ok(Some(name)),
        _ => flagged_remote(&config),
    }
}

fn flagged_remote(config: &Config) -> Result<Option<String>, Error> {
    let mut entries = config.entries(Some(PROMISOR_PATTERN)).map_err(failed)?;
    while let Some(entry) = entries.next() {
        let key = entry.map_err(failed)?.name().map_err(failed)?.to_owned();
        if optional_config(config.get_bool(&key), OPERATION)? == Some(true)
            && let Some(name) =
                key.strip_prefix(REMOTE_PREFIX).and_then(|name| name.strip_suffix(PROMISOR_SUFFIX))
        {
            return Ok(Some(name.to_owned()));
        }
    }
    Ok(None)
}

struct TreeContents {
    fetched: usize,
    blobs: BTreeMap<Oid, Vec<u8>>,
}

type Describe = fn(Error, &BTreeMap<Oid, Vec<u8>>) -> Error;

fn named(error: Error, paths: &BTreeMap<Oid, Vec<u8>>) -> Error {
    let Error::PartialCloneObjectMissing { oid, remote, detail } = error else {
        return error;
    };
    match paths.iter().find(|(wanted, _)| wanted.to_string() == oid) {
        Some((_, path)) if !path.is_empty() => Error::PushContentMissing {
            path: crate::path_identity::encode(path),
            reason: format!("{remote}: {detail}"),
        },
        _ => Error::PartialCloneObjectMissing { oid, remote, detail },
    }
}

#[derive(Clone)]
pub(crate) struct Promisor {
    git_directory: PathBuf,
    remote_name: String,
    environment: GitEnvironmentPolicy,
}

pub(crate) fn attach(repo: &Repository, environment: GitEnvironmentPolicy) -> Result<(), Error> {
    attached(repo, environment).map(|_| ())
}

pub(crate) fn configured(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
) -> Result<Option<Promisor>, Error> {
    let git_directory = repo.path().to_path_buf();
    Ok(promisor_remote(repo)?.map(|remote_name| Promisor {
        git_directory,
        remote_name,
        environment,
    }))
}

pub(crate) fn complete_trees(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
    roots: BTreeSet<Oid>,
) -> Result<(), Error> {
    let Some(promisor) = configured(repo, environment)? else {
        return Ok(());
    };
    promisor.walk_trees(repo, roots, true, None).map(|_| ())
}

pub(crate) struct PushContents<'a> {
    pub(crate) url: &'a str,
    pub(crate) source: &'a dyn CredentialSource,
    pub(crate) advertised: Vec<Oid>,
    pub(crate) pushed: Oid,
}

pub(crate) fn fetch_for_push(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
    push: PushContents<'_>,
) -> Result<(), Error> {
    let Some(promisor) = configured(repo, environment)? else {
        return Ok(());
    };
    let fetch_url = promised_fetch_url(repo, &promisor.remote_name, environment)?;
    let same_host = matches!(
        (RemoteIdentity::parse(&fetch_url), RemoteIdentity::parse(push.url)),
        (Ok(fetched), Ok(pushed)) if fetched == pushed
    );
    let normal;
    let (source, intent) = if same_host {
        (push.source, RemoteIntent::Push)
    } else {
        normal = promisor.configured_source()?;
        (normal.as_ref(), RemoteIntent::Fetch)
    };
    let cancelled = || cancellation().is_err();
    let demand = Demand { source, intent, cancelled: &cancelled };
    promisor.fetch_pushed(repo, push.advertised, push.pushed, &demand)
}

pub(crate) fn is_partial(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
) -> Result<bool, Error> {
    Ok(configured(repo, environment)?.is_some())
}

pub(crate) fn fetch_listed(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
    wanted: BTreeSet<Oid>,
) -> Result<(), Error> {
    let Some(promisor) = configured(repo, environment)? else {
        return Ok(());
    };
    promisor.fetch_absent(repo, wanted, None).map(|_| ())
}

fn attached(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
) -> Result<Option<Promisor>, Error> {
    let Some(supplier) = configured(repo, environment)? else {
        return Ok(None);
    };
    let promisor = supplier.clone();
    let refusals = Mutex::new(HashMap::new());
    repo.odb()
        .and_then(|odb| odb.set_missing_object_callback(move |oid| supplier.supply(&refusals, oid)))
        .map_err(failed)?;
    Ok(Some(promisor))
}

pub(crate) fn prepare_checkout(
    repo: &Repository,
    environment: GitEnvironmentPolicy,
    tree: &Tree<'_>,
) -> Result<(), Error> {
    let Some(promisor) = attached(repo, environment)? else {
        return Ok(());
    };
    let index = repo.index().map_err(failed)?;
    let sparse = SparsePatterns::read(repo, &index)?;
    let mut wanted = BTreeSet::new();
    tree.walk(TreeWalkMode::PreOrder, |root, entry| {
        if entry.kind() == Some(ObjectType::Blob) {
            let path = [root.as_bytes(), entry.name_bytes()].concat();
            if entry.name_bytes() == ATTRIBUTES_FILE
                || !sparse.is_configured()
                || sparse.contains(&path)
            {
                wanted.insert(entry.id());
            }
        }
        0
    })
    .map_err(failed)?;
    promisor.fetch_absent(repo, wanted, None).map(|_| ())
}

impl Promisor {
    fn supply(&self, refusals: &Mutex<HashMap<Oid, Error>>, oid: Oid) -> bool {
        let outcome = match refusals.lock() {
            Ok(mut refusals) => match refusals.get(&oid) {
                Some(refusal) => Err(refusal.clone()),
                None => self.fetch(&[oid], None).inspect_err(|refusal| {
                    refusals.insert(oid, refusal.clone());
                }),
            },
            Err(_) => Err(missing(oid, &self.remote_name, STATE_UNAVAILABLE.to_owned())),
        };
        match outcome {
            Ok(()) => true,
            Err(refusal) => {
                REFUSED.set(Some((oid.to_string(), refusal)));
                false
            }
        }
    }

    pub(crate) fn walk_trees(
        &self,
        repo: &Repository,
        roots: BTreeSet<Oid>,
        with_blobs: bool,
        demand: Option<&Demand<'_>>,
    ) -> Result<usize, Error> {
        let mut found =
            self.read_trees(repo, roots, &mut BTreeSet::new(), demand, |error, _| error)?;
        if with_blobs {
            let blobs = found.blobs.into_keys().collect();
            found.fetched += self.fetch_absent(repo, blobs, demand)?;
        }
        Ok(found.fetched)
    }

    fn read_trees(
        &self,
        repo: &Repository,
        roots: BTreeSet<Oid>,
        seen: &mut BTreeSet<Oid>,
        demand: Option<&Demand<'_>>,
        describe: Describe,
    ) -> Result<TreeContents, Error> {
        let mut found = TreeContents { fetched: 0, blobs: BTreeMap::new() };
        let mut level: BTreeMap<Oid, Vec<u8>> = roots
            .into_iter()
            .filter(|oid| seen.insert(*oid))
            .map(|oid| (oid, Vec::new()))
            .collect();
        while !level.is_empty() {
            let wanted = level.keys().copied().collect();
            found.fetched +=
                self.fetch_absent(repo, wanted, demand).map_err(|error| describe(error, &level))?;
            let mut below = BTreeMap::new();
            for (oid, folder) in level {
                for entry in repo.find_tree(oid).map_err(failed)?.iter() {
                    let kind = entry.kind();
                    if !matches!(kind, Some(ObjectType::Tree | ObjectType::Blob))
                        || !seen.insert(entry.id())
                    {
                        continue;
                    }
                    let mut path = folder.clone();
                    if !path.is_empty() {
                        path.push(PATH_SEPARATOR);
                    }
                    path.extend_from_slice(entry.name_bytes());
                    if kind == Some(ObjectType::Tree) {
                        below.insert(entry.id(), path);
                    } else {
                        found.blobs.insert(entry.id(), path);
                    }
                }
            }
            level = below;
        }
        Ok(found)
    }

    fn fetch_pushed(
        &self,
        repo: &Repository,
        advertised: Vec<Oid>,
        pushed: Oid,
        demand: &Demand<'_>,
    ) -> Result<(), Error> {
        let mut walk = repo.revwalk().map_err(failed)?;
        let mut held_roots = BTreeSet::new();
        for tip in advertised {
            match repo.find_object(tip, None).and_then(|object| object.peel_to_commit()) {
                Ok(commit) => {
                    held_roots.insert(commit.tree_id());
                    walk.hide(commit.id()).map_err(failed)?;
                }
                Err(error)
                    if matches!(
                        error.code(),
                        ErrorCode::NotFound | ErrorCode::InvalidSpec | ErrorCode::Peel
                    ) => {}
                Err(error) => return Err(failed(error)),
            }
        }
        let mut object = repo.find_object(pushed, None).map_err(failed)?;
        while let Some(tag) = object.as_tag() {
            object = tag.target().map_err(failed)?;
        }
        let mut new_roots = BTreeSet::new();
        let mut lone = BTreeSet::new();
        match object.kind() {
            Some(ObjectType::Commit) => {
                walk.push(object.id()).map_err(failed)?;
                for oid in walk {
                    let commit = repo.find_commit(oid.map_err(failed)?).map_err(failed)?;
                    new_roots.insert(commit.tree_id());
                }
            }
            Some(ObjectType::Tree) => {
                new_roots.insert(object.id());
            }
            Some(ObjectType::Blob) => {
                lone.insert(object.id());
            }
            _ => {}
        }
        let mut seen = BTreeSet::new();
        self.read_trees(repo, held_roots, &mut seen, Some(demand), named)?;
        if object.kind() == Some(ObjectType::Tree) {
            seen.clear();
        }
        let blobs = self.read_trees(repo, new_roots, &mut seen, Some(demand), named)?.blobs;
        lone.extend(blobs.keys().copied());
        self.fetch_absent(repo, lone, Some(demand))
            .map(|_| ())
            .map_err(|error| named(error, &blobs))
    }

    pub(crate) fn fetch_absent(
        &self,
        repo: &Repository,
        wanted: BTreeSet<Oid>,
        demand: Option<&Demand<'_>>,
    ) -> Result<usize, Error> {
        let odb = repo.odb().map_err(failed)?;
        odb.refresh().map_err(failed)?;
        let empty_tree =
            Oid::hash_object_ext(ObjectType::Tree, &[], repo.object_format()).map_err(failed)?;
        let absent: Vec<Oid> = wanted
            .into_iter()
            .filter(|oid| *oid != empty_tree && !odb.exists_ext(*oid, OdbLookupFlags::NO_REFRESH))
            .collect();
        for batch in absent.chunks(MAX_WANTED_OBJECTS) {
            self.fetch(batch, demand)?;
        }
        odb.refresh().map_err(failed)?;
        Ok(absent.len())
    }

    fn fetch(&self, wanted: &[Oid], demand: Option<&Demand<'_>>) -> Result<(), Error> {
        let Some(first) = wanted.first() else {
            return Ok(());
        };
        let check = || match demand {
            Some(demand) => demand.check(),
            None => cancellation(),
        };
        check()?;
        REFUSED.set(None);
        let fetched = match demand {
            Some(demand) => self.fetch_pack(wanted, demand),
            None => {
                let source = self.configured_source()?;
                let demand = Demand {
                    source: source.as_ref(),
                    intent: RemoteIntent::Fetch,
                    cancelled: &|| cancellation().is_err(),
                };
                self.fetch_pack(wanted, &demand)
            }
        };
        let absent = fetched.map_err(|error| match check() {
            Ok(()) => missing(*first, &self.remote_name, error.to_string()),
            Err(cancelled) => cancelled,
        })?;
        match absent {
            Some(oid) => Err(missing(oid, &self.remote_name, NOT_SENT.to_owned())),
            None => Ok(()),
        }
    }

    fn configured_source(&self) -> Result<Arc<dyn CredentialSource>, Error> {
        let repo = open_repository_path(&self.git_directory)?;
        Ok(match CREDENTIALS.get() {
            Some(credentials) => {
                credentials.for_repository(repo.path(), Arc::new(AtomicBool::new(false)))
            }
            None => Arc::new(MissingCredentialSource),
        })
    }

    fn fetch_pack(&self, wanted: &[Oid], demand: &Demand<'_>) -> Result<Option<Oid>, Error> {
        let repo = open_repository_path(&self.git_directory)?;
        crate::caller_config::apply(&repo, self.environment)?;
        let objects = repo.commondir().join(OBJECTS_DIRECTORY);
        let directory = tempfile::Builder::new()
            .prefix(QUARANTINE_PREFIX)
            .tempdir_in(&objects)
            .map_err(|error| file_error(&objects, error))?;
        let mut options = RepositoryInitOptions::new();
        options.bare(true).external_template(false).object_format(repo.object_format());
        let quarantine = Repository::init_opts(directory.path(), &options).map_err(failed)?;
        let config = repo.config().map_err(failed)?;
        quarantine.set_config(&config).map_err(failed)?;
        if free_bytes(&objects)? == 0 {
            return Err(disk_full());
        }
        let no_room = || !matches!(free_bytes(&objects), Ok(free) if free > 0);
        let packs = directory.path().join(OBJECTS_DIRECTORY).join(PACK_DIRECTORY);
        let fetched = fetch_promised_objects(
            &PromisedObjects {
                repo: &repo,
                quarantine: &quarantine,
                packs: &packs,
                remote_name: &self.remote_name,
                environment: self.environment,
                wanted,
            },
            demand.source,
            demand.intent,
            &|| (demand.cancelled)() || no_room(),
        );
        if fetched.is_err() && no_room() {
            return Err(disk_full());
        }
        fetched?;
        let odb = quarantine.odb().map_err(failed)?;
        odb.refresh().map_err(failed)?;
        if let Some(absent) = wanted.iter().find(|oid| !odb.exists(**oid)) {
            return Ok(Some(*absent));
        }
        keep_packs(&packs, &objects.join(PACK_DIRECTORY))?;
        Ok(None)
    }
}

fn disk_full() -> Error {
    Error::Validation { reason: DISK_FULL.to_owned() }
}

fn keep_packs(fetched: &Path, kept: &Path) -> Result<(), Error> {
    fs::create_dir_all(kept).map_err(|error| file_error(kept, error))?;
    for entry in fs::read_dir(fetched).map_err(|error| file_error(fetched, error))? {
        let pack = entry.map_err(|error| file_error(fetched, error))?.path();
        if pack.extension() != Some(OsStr::new(PACK_EXTENSION)) {
            continue;
        }
        let name = pack
            .file_name()
            .ok_or_else(|| Error::Validation { reason: UNNAMED_PACK.to_owned() })?;
        let target = kept.join(name);
        let promise = target.with_extension(PROMISOR_EXTENSION);
        if !promise.try_exists().map_err(|error| file_error(&promise, error))? {
            fs::write(&promise, []).map_err(|error| file_error(&promise, error))?;
        }
        for extension in [PACK_EXTENSION, INDEX_EXTENSION] {
            let target = target.with_extension(extension);
            fs::rename(pack.with_extension(extension), &target)
                .map_err(|error| file_error(&target, error))?;
        }
    }
    Ok(())
}
