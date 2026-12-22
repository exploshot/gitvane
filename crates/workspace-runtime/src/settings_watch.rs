use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread::JoinHandle;
use std::time::Instant;

use notify::{Event, RecommendedWatcher, RecursiveMode, Watcher};
use shared_errors::{Error, Result};
use shared_types::settings_schema::SettingScope;
use shared_types::{AppSettings, RepositorySettings};
use store::{SETTINGS_FILE_NAME, SqlStore};

use crate::repository_watch::{CoalescePolicy, io_error, next_wait_or_flush, watch_error};
use crate::{operational_settings, repository_settings};

const WORKER_PANICKED: &str = "settings watch worker panicked";
const EVENT_DELIVERY_FAILED: &str = "settings watch event delivery failed";
const NO_PARENT_DIRECTORY: &str = "settings file has no parent directory";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Sourced<T> {
    pub value: T,
    pub source: SettingScope,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EffectiveSettings {
    pub app: AppSettings,
    pub structural_merge: Sourced<bool>,
    pub os_sandbox_agents: Sourced<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SettingsEvent {
    Changed(SettingScope),
    Invalid { path: PathBuf, line: Option<u32>, reason: String },
}

#[derive(Debug, Clone, PartialEq)]
enum Seen<T> {
    Valid(T),
    Invalid(SettingsEvent),
}

struct Watched {
    common: PathBuf,
    file: PathBuf,
}

fn sourced(override_value: Option<bool>, default: bool) -> Sourced<bool> {
    match override_value {
        Some(value) => Sourced { value, source: SettingScope::Repository },
        None => Sourced { value: default, source: SettingScope::Global },
    }
}

pub fn effective(store: &SqlStore, common: Option<&Path>) -> Result<EffectiveSettings> {
    let app = operational_settings::app_settings(store)?;
    let repository = match common {
        Some(common) => repository_settings::read(store, common)?,
        None => RepositorySettings::default(),
    };
    let defaults = RepositorySettings::default();
    Ok(EffectiveSettings {
        app,
        structural_merge: sourced(repository.structural_merge_enabled, defaults.structural_merge()),
        os_sandbox_agents: sourced(
            repository.os_sandbox_agents_enabled,
            defaults.os_sandbox_agents(),
        ),
    })
}

fn outcome<T>(path: &Path, result: Result<T>) -> Seen<T> {
    match result {
        Ok(value) => Seen::Valid(value),
        Err(Error::SettingsFile { path, line, reason }) => {
            Seen::Invalid(SettingsEvent::Invalid { path, line, reason })
        }
        Err(other) => Seen::Invalid(SettingsEvent::Invalid {
            path: path.to_path_buf(),
            line: None,
            reason: other.to_string(),
        }),
    }
}

fn track<T: PartialEq>(
    last: &mut Seen<T>,
    scope: SettingScope,
    next: Seen<T>,
    emit: &impl Fn(SettingsEvent),
) {
    if *last == next {
        return;
    }
    emit(match &next {
        Seen::Valid(_) => SettingsEvent::Changed(scope),
        Seen::Invalid(event) => event.clone(),
    });
    *last = next;
}

fn concerns(event: &Event) -> bool {
    event.paths.iter().any(|path| path.file_name().is_some_and(|name| name == SETTINGS_FILE_NAME))
}

fn absorb(item: notify::Result<Event>, errors: &mut Vec<notify::Error>) -> bool {
    match item {
        Ok(event) => concerns(&event),
        Err(error) => {
            errors.push(error);
            true
        }
    }
}

fn work(
    receiver: Receiver<notify::Result<Event>>,
    store: Arc<SqlStore>,
    global: PathBuf,
    watched: Option<Watched>,
    mut app: Seen<AppSettings>,
    mut repository: Seen<RepositorySettings>,
    emit: impl Fn(SettingsEvent),
) {
    let policy = CoalescePolicy::LOCAL;
    let mut errors = Vec::new();
    while let Ok(first) = receiver.recv() {
        if !absorb(first, &mut errors) {
            continue;
        }
        let started = Instant::now();
        while let Some(wait) =
            next_wait_or_flush(started.elapsed(), policy.settle, policy.max_window)
        {
            match receiver.recv_timeout(wait) {
                Ok(item) => {
                    absorb(item, &mut errors);
                }
                Err(RecvTimeoutError::Timeout) => break,
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
        for error in errors.drain(..) {
            emit(SettingsEvent::Invalid {
                path: global.clone(),
                line: None,
                reason: watch_error(error).to_string(),
            });
        }
        track(
            &mut app,
            SettingScope::Global,
            outcome(&global, operational_settings::app_settings(&store)),
            &emit,
        );
        if let Some(watched) = &watched {
            track(
                &mut repository,
                SettingScope::Repository,
                outcome(&watched.file, repository_settings::read(&store, &watched.common)),
                &emit,
            );
        }
    }
}

pub struct SettingsWatch {
    worker: JoinHandle<()>,
    delivery_failed: Arc<AtomicBool>,
    watcher: RecommendedWatcher,
}

impl SettingsWatch {
    pub fn start(
        store: Arc<SqlStore>,
        common: Option<PathBuf>,
        emit: impl Fn(SettingsEvent) + Send + 'static,
    ) -> Result<Self> {
        let global = store::global_settings_path(&store)?;
        let watched = match common {
            Some(common) => {
                let file = store::repository_settings_path(
                    &store,
                    repository_settings::identity(&common)?,
                )?;
                Some(Watched { common, file })
            }
            None => None,
        };
        let (sender, receiver) = mpsc::channel();
        let delivery_failed = Arc::new(AtomicBool::new(false));
        let callback_failed = Arc::clone(&delivery_failed);
        let mut watcher = notify::recommended_watcher(move |event| {
            if sender.send(event).is_err() {
                callback_failed.store(true, Ordering::SeqCst);
            }
        })
        .map_err(watch_error)?;
        for path in std::iter::once(&global).chain(watched.as_ref().map(|watched| &watched.file)) {
            let directory = path
                .parent()
                .ok_or_else(|| Error::Ipc { detail: NO_PARENT_DIRECTORY.to_owned() })?;
            std::fs::create_dir_all(directory).map_err(io_error)?;
            watcher.watch(directory, RecursiveMode::NonRecursive).map_err(watch_error)?;
        }
        let app = outcome(&global, operational_settings::app_settings(&store));
        let repository = match &watched {
            Some(watched) => {
                outcome(&watched.file, repository_settings::read(&store, &watched.common))
            }
            None => Seen::Valid(RepositorySettings::default()),
        };
        let worker = std::thread::spawn(move || {
            work(receiver, store, global, watched, app, repository, emit)
        });
        Ok(Self { worker, delivery_failed, watcher })
    }

    pub fn stop(self) -> Result<()> {
        drop(self.watcher);
        self.worker.join().map_err(|_| Error::Ipc { detail: WORKER_PANICKED.to_owned() })?;
        if self.delivery_failed.load(Ordering::SeqCst) {
            return Err(Error::Ipc { detail: EVENT_DELIVERY_FAILED.to_owned() });
        }
        Ok(())
    }
}
