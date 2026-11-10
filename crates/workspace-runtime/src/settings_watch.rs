use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::Instant;

use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use shared_errors::{Error, Result};
use shared_types::settings_schema::SettingScope;
use shared_types::{AppSettings, RepositorySettings};
use store::{SETTINGS_FILE_NAME, SqlStore};

use crate::repository_watch::{CoalescePolicy, io_error, next_wait_or_flush, watch_error};
use crate::{operational_settings, repository_settings};

const STATE_POISONED: &str = "settings watch state lock poisoned";
const WORKER_PANICKED: &str = "settings watch worker panicked";
const NO_PARENT_DIRECTORY: &str = "settings file has no parent directory";

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EffectiveSettings {
    pub app: AppSettings,
    pub repository: RepositorySettings,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingsEvent {
    Changed(SettingScope),
    Invalid { path: PathBuf, line: Option<u32>, reason: String },
}

type Shared = Arc<Mutex<EffectiveSettings>>;

struct Sources {
    store: Arc<SqlStore>,
    common: Option<PathBuf>,
    global: PathBuf,
    repository: Option<PathBuf>,
}

pub fn effective(store: &SqlStore, common: Option<&Path>) -> Result<EffectiveSettings> {
    let app = operational_settings::app_settings(store)?;
    let repository = match common {
        Some(common) => repository_settings::read(store, common)?,
        None => RepositorySettings::default(),
    };
    Ok(EffectiveSettings { app, repository })
}

fn invalid(path: &Path, error: Error) -> SettingsEvent {
    match error {
        Error::SettingsFile { path, line, reason } => SettingsEvent::Invalid { path, line, reason },
        other => SettingsEvent::Invalid {
            path: path.to_path_buf(),
            line: None,
            reason: other.to_string(),
        },
    }
}

fn lock(state: &Shared) -> Result<MutexGuard<'_, EffectiveSettings>> {
    state.lock().map_err(|_| Error::Ipc { detail: STATE_POISONED.to_owned() })
}

impl Sources {
    fn reload(&self, state: &Shared) -> Vec<SettingsEvent> {
        let mut current = match lock(state) {
            Ok(current) => current,
            Err(error) => return vec![invalid(&self.global, error)],
        };
        let mut events = Vec::new();
        match operational_settings::app_settings(&self.store) {
            Ok(app) if app != current.app => {
                current.app = app;
                events.push(SettingsEvent::Changed(SettingScope::Global));
            }
            Ok(_) => {}
            Err(error) => events.push(invalid(&self.global, error)),
        }
        let (Some(common), Some(path)) = (&self.common, &self.repository) else { return events };
        match repository_settings::read(&self.store, common) {
            Ok(repository) if repository != current.repository => {
                current.repository = repository;
                events.push(SettingsEvent::Changed(SettingScope::Repository));
            }
            Ok(_) => {}
            Err(error) => events.push(invalid(path, error)),
        }
        events
    }

    fn concerns(event: &Event) -> bool {
        event
            .paths
            .iter()
            .any(|path| path.file_name().is_some_and(|name| name == SETTINGS_FILE_NAME))
    }
}

fn work(
    receiver: Receiver<notify::Result<Event>>,
    sources: Sources,
    state: Shared,
    emit: impl Fn(SettingsEvent),
) {
    let policy = CoalescePolicy::LOCAL;
    while let Ok(first) = receiver.recv() {
        match first {
            Ok(event) if Sources::concerns(&event) => {}
            Ok(_) => continue,
            Err(error) => {
                emit(invalid(&sources.global, watch_error(error)));
                continue;
            }
        }
        let started = Instant::now();
        while let Some(wait) =
            next_wait_or_flush(started.elapsed(), policy.settle, policy.max_window)
        {
            match receiver.recv_timeout(wait) {
                Ok(_) => {}
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
        sources.reload(&state).into_iter().for_each(&emit);
    }
}

pub struct SettingsWatch {
    state: Shared,
    worker: JoinHandle<()>,
    watcher: RecommendedWatcher,
}

impl SettingsWatch {
    pub fn start(
        store: Arc<SqlStore>,
        common: Option<PathBuf>,
        emit: impl Fn(SettingsEvent) + Send + 'static,
    ) -> Result<Self> {
        let state = Arc::new(Mutex::new(effective(&store, common.as_deref())?));
        let global = store::global_settings_path(&store)?;
        let repository = match &common {
            Some(common) => Some(store::repository_settings_path(
                &store,
                repository_settings::identity(common)?,
            )?),
            None => None,
        };
        let (sender, receiver) = mpsc::channel();
        let mut watcher = notify::recommended_watcher(move |event| {
            sender.send(event).ok();
        })
        .map_err(watch_error)?;
        for path in std::iter::once(&global).chain(repository.as_ref()) {
            let directory = path
                .parent()
                .ok_or_else(|| Error::Ipc { detail: NO_PARENT_DIRECTORY.to_owned() })?;
            std::fs::create_dir_all(directory).map_err(io_error)?;
            watcher.watch(directory, RecursiveMode::NonRecursive).map_err(watch_error)?;
        }
        let sources = Sources { store, common, global, repository };
        let worker_state = Arc::clone(&state);
        let worker = std::thread::spawn(move || work(receiver, sources, worker_state, emit));
        Ok(Self { state, worker, watcher })
    }

    pub fn current(&self) -> Result<MutexGuard<'_, EffectiveSettings>> {
        lock(&self.state)
    }

    pub fn stop(self) -> Result<()> {
        drop(self.watcher);
        self.worker.join().map_err(|_| Error::Ipc { detail: WORKER_PANICKED.to_owned() })
    }
}
