use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use engine_git::{LeftPointer, LfsFile, LfsPermission};
use gitvane_core::lfs_checkout::{left_pointer_lines, split_questions};
use gitvane_core::lore_server::LoreHostQuestion;
use gitvane_core::remote_lfs::{NamedFiles, named_files};
use gpui::{App, Context};
use shared_errors::{Error, LfsDownloadRefusal, Result};
use shared_types::LeftLfsFile;
use shared_types::remote_clone::RemoteCloneRequest;
use tokio::sync::mpsc::UnboundedReceiver;

use crate::copy;
use crate::jobs::{JobCanceller, is_cancelled, track_lfs_download};
use crate::messages::{MessageSeverity, push_failure};
use crate::organisms::{CheckoutQuestion, LfsConsent};
use crate::runtime::is_remote_path;

use super::AppShell;

const MAX_WAITING_REMOTE_LFS_FILES: usize = 64 * 1024;

pub(super) type WaitingRemoteLfs = BTreeMap<Option<LfsPermission>, BTreeMap<PathBuf, LfsFile>>;

fn keep_waiting(
    waiting: &mut WaitingRemoteLfs,
    permission: Option<LfsPermission>,
    files: Vec<LfsFile>,
) -> Vec<LfsFile> {
    let queued: usize = waiting.values().map(BTreeMap::len).sum();
    let mut room = MAX_WAITING_REMOTE_LFS_FILES.saturating_sub(queued);
    let known = waiting.entry(permission).or_default();
    let mut refused = Vec::new();
    for file in files {
        if let Some(held) = known.get_mut(&file.path) {
            *held = file;
        } else if room > 0 {
            room -= 1;
            known.insert(file.path.clone(), file);
        } else {
            refused.push(file);
        }
    }
    refused
}

impl AppShell {
    pub fn follow_lfs_questions(
        &mut self,
        mut questions: UnboundedReceiver<CheckoutQuestion>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            while let Some(question) = questions.recv().await {
                let Some(shell) = this.upgrade() else { return };
                shell.update(cx, |shell, cx| shell.ask_about_lfs(question, cx));
            }
        })
        .detach();
    }

    pub fn ask_about_lfs(&mut self, asked: CheckoutQuestion, cx: &mut Context<Self>) {
        let waiting = self.lfs_questions.iter_mut().find(|waiting| {
            waiting.repository == asked.repository
                && waiting.question.permission == asked.question.permission
        });
        match waiting {
            Some(waiting) => {
                let files = &mut waiting.question.files;
                files.retain(|known| asked.question.files.iter().all(|new| new.path != known.path));
                files.extend(asked.question.files);
            }
            None => self.lfs_questions.push(asked),
        }
        self.show_lfs_question(cx);
    }

    pub(super) fn ask_about_lore_server(
        &mut self,
        server: &LoreHostQuestion,
        request: RemoteCloneRequest,
        cx: &mut Context<Self>,
    ) {
        let dashboard = self.dashboard.clone();
        let shell = cx.weak_entity();
        let on_decide =
            Rc::new(move |accepted: Option<(String, RemoteCloneRequest)>, cx: &mut App| {
                if let Some(shell) = shell.upgrade() {
                    shell.update(cx, |shell, cx| {
                        shell.lore_consent = None;
                        cx.notify();
                    });
                }
                if let Some((host, request)) = accepted {
                    dashboard.update(cx, |view, cx| view.clone_from_new_server(host, request, cx));
                }
            });
        let answer = (server.host.clone(), request);
        self.lore_consent = Some(LfsConsent::for_lore_server(server, answer, on_decide, cx));
        cx.notify();
    }

    fn show_lfs_question(&mut self, cx: &mut Context<Self>) {
        if self.lfs_consent.is_some() || self.lfs_questions.is_empty() {
            return;
        }
        let asked = self.lfs_questions.remove(0);
        let shell = cx.weak_entity();
        let on_decide = Rc::new(move |accepted: Option<CheckoutQuestion>, cx: &mut gpui::App| {
            if let Some(shell) = shell.upgrade() {
                shell.update(cx, |shell, cx| shell.decide_lfs_question(accepted, cx));
            }
        });
        self.lfs_consent = Some(LfsConsent::for_checkout(asked, on_decide, cx));
        cx.notify();
    }

    fn decide_lfs_question(&mut self, accepted: Option<CheckoutQuestion>, cx: &mut Context<Self>) {
        self.lfs_consent = None;
        cx.notify();
        match accepted {
            Some(CheckoutQuestion { repository, question }) if is_remote_path(&repository) => {
                self.fill_remote_lfs(repository, question.files, Some(question.permission), cx);
            }
            Some(question) => self.fill_local_lfs(question, cx),
            None => {}
        }
        self.show_lfs_question(cx);
    }

    fn fill_local_lfs(&self, asked: CheckoutQuestion, cx: &mut Context<Self>) {
        let Some(runtime) = &self.repository_runtime else { return };
        let filling = runtime.fill_lfs_pointers(asked.repository, asked.question);
        let messages = self.messages.clone();
        cx.spawn(async move |_, cx| {
            if let Err(error) = filling.await {
                push_failure(&messages, copy::LFS_CHECKOUT_FAILED, &error, cx);
            }
        })
        .detach();
    }

    fn fill_remote_lfs(
        &mut self,
        repository: PathBuf,
        files: Vec<LfsFile>,
        permission: Option<LfsPermission>,
        cx: &mut Context<Self>,
    ) {
        match self.remote_lfs_fills.get_mut(&repository) {
            Some(waiting) => {
                let reason =
                    Error::LfsDownload { host: None, reason: LfsDownloadRefusal::TooManyWaiting };
                let refused: Vec<_> = keep_waiting(waiting, permission, files)
                    .into_iter()
                    .map(|file| LeftPointer { file, reason: reason.clone() })
                    .collect();
                self.name_left_files(&left_pointer_lines(&refused), cx);
            }
            None => self.run_remote_lfs(repository, files, permission, cx),
        }
    }

    fn fill_waiting_remote_lfs(&mut self, repository: PathBuf, cx: &mut Context<Self>) {
        let next = self.remote_lfs_fills.remove(&repository).and_then(|mut waiting| {
            let (permission, files) = waiting.pop_last()?;
            Some((permission, files, waiting))
        });
        if let Some((permission, files, waiting)) = next {
            let files = files.into_values().collect();
            self.run_remote_lfs(repository.clone(), files, permission, cx);
            if let Some(running) = self.remote_lfs_fills.get_mut(&repository) {
                *running = waiting;
            }
        }
    }

    fn run_remote_lfs(
        &mut self,
        repository: PathBuf,
        files: Vec<LfsFile>,
        permission: Option<LfsPermission>,
        cx: &mut Context<Self>,
    ) {
        let Some(runtime) = &self.repository_runtime else { return };
        let cancelled = Arc::new(AtomicBool::new(false));
        let bytes = Arc::new(AtomicU64::new(0));
        let expected = files.iter().map(|file| file.object.size()).fold(0, u64::saturating_add);
        let filling = runtime.fill_remote_lfs_pointers(
            repository.clone(),
            files,
            permission,
            Arc::clone(&cancelled),
            Arc::clone(&bytes),
        );
        let canceller: JobCanceller =
            Rc::new(move |_: u64, _: &mut App| cancelled.store(true, Ordering::SeqCst));
        let jobs = self.dashboard.read(cx).jobs().clone();
        let messages = self.messages.clone();
        self.remote_lfs_fills.insert(repository.clone(), WaitingRemoteLfs::new());
        cx.spawn(async move |this, cx| {
            let progress = (bytes, expected);
            let filled =
                track_lfs_download(&jobs, &messages, canceller, filling, progress, cx).await;
            let Some(shell) = this.upgrade() else { return };
            shell.update(cx, |shell, cx| match filled {
                Ok(left) => {
                    let is_open = shell.repository_tabs().any(|(_, path)| path == repository);
                    let (questions, others) =
                        if is_open { split_questions(left) } else { (Vec::new(), left) };
                    shell.name_left_files(&left_pointer_lines(&others), cx);
                    for question in questions {
                        let repository = repository.clone();
                        shell.ask_about_lfs(CheckoutQuestion { repository, question }, cx);
                    }
                    shell.fill_waiting_remote_lfs(repository, cx);
                }
                Err(error) if is_cancelled(&error) => {
                    shell.remote_lfs_fills.remove(&repository);
                }
                Err(error) => {
                    push_failure(&shell.messages, copy::LFS_CHECKOUT_FAILED, &error, cx);
                    shell.fill_waiting_remote_lfs(repository, cx);
                }
            });
        })
        .detach();
    }

    fn name_left_files(&self, lines: &[String], cx: &mut Context<Self>) {
        if !lines.is_empty() {
            self.messages.update(cx, |messages, cx| {
                messages.push_lines(
                    MessageSeverity::Warning,
                    copy::LFS_FILES_LEFT_AS_POINTERS,
                    lines,
                    cx,
                )
            });
        }
    }

    pub fn follow_remote_lfs_files(
        &mut self,
        mut named: UnboundedReceiver<(String, Result<Vec<LeftLfsFile>>)>,
        cx: &mut Context<Self>,
    ) {
        cx.spawn(async move |this, cx| {
            while let Some((endpoint, files)) = named.recv().await {
                let Some(shell) = this.upgrade() else { return };
                shell.update(cx, |shell, cx| match files {
                    Ok(files) => shell.load_remote_lfs(endpoint.into(), files, cx),
                    Err(error) => {
                        push_failure(&shell.messages, copy::LFS_LEFT_LIST_FAILED, &error, cx)
                    }
                });
            }
        })
        .detach();
    }

    fn load_remote_lfs(
        &mut self,
        repository: PathBuf,
        files: Vec<LeftLfsFile>,
        cx: &mut Context<Self>,
    ) {
        match named_files(files) {
            Ok(NamedFiles { missing, lines }) => {
                self.name_left_files(&lines, cx);
                if !missing.is_empty() {
                    self.fill_remote_lfs(repository, missing, None, cx);
                }
            }
            Err(error) => push_failure(&self.messages, copy::LFS_CHECKOUT_FAILED, &error, cx),
        }
    }

    pub(super) fn drop_lfs_questions(&mut self, repository: &Path, cx: &mut Context<Self>) {
        self.lfs_questions.retain(|waiting| waiting.repository != repository);
        if let Some(waiting) = self.remote_lfs_fills.get_mut(repository) {
            waiting.clear();
        }
        if self.lfs_consent.as_ref().is_some_and(|asked| asked.repository() == repository) {
            self.lfs_consent = None;
            self.show_lfs_question(cx);
        }
    }
}
