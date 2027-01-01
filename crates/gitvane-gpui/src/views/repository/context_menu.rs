use crate::messages::{MessageSeverity, ToastAction, push_failure, push_severity};
use crate::views::bind;
use std::future::Future;
use std::path::PathBuf;
use texts::Caption;
use workspace_runtime::reads::{ReadOperation, ReadResult};

use gpui::prelude::*;
use gpui::{
    AnyElement, AsyncApp, Context, FocusHandle, KeyDownEvent, Pixels, Point, SharedString, Size,
    WeakEntity, Window,
};

use workspace_runtime::workdir_files::WorkdirFileAction;

use shared_errors::Error;
use shared_types::{
    BranchDeleteRequest, DeleteRemoteBranchRequest, DestructiveOperation, DiffTarget,
    PushRefspecRequest, StashEntry,
};
use workspace_runtime::mutations::MutationOperation;
use workspace_runtime::signing_rows;
use workspace_runtime::transport::{TransportOperation, TransportResult};

use super::{
    DiffReading, DiffSlot, RepositoryEvent, RepositoryState, RepositoryView, ShownCompare,
    WorkdirCompare,
};
use crate::atoms::{muted_text, name_input_field, text_input};
use crate::clipboard::copy_to_clipboard;
use crate::copy;
use crate::element_ids::{CONTEXT_PROMPT_ID, CONTEXT_SIGN_TAG_ID, KEY_ENTER};
use crate::jobs::{JobOutcome, track, track_classified};
use crate::model::{
    CommandAction, ContextAction, ContextCommand, ContextEffect, ContextItem, ContextMenu,
    ContextTarget, Inspection, IssueTarget, IssuesAction, ManagementAction, ManagementTab,
    NoteLine, OperationRefusal, Picks, ReviewTarget, TAG_REF_PREFIX, TagSigning, TipCommit,
    apply_patch_plan, items_in as context_items, mutation_unavailable_reason, names_folder,
    names_remote, push_warning_lines, saved_view_id, short_oid,
};
use crate::molecules::mode_pill;
use crate::organisms::{
    ContextHandler, DetailIntent, confirmation_modal, context_menu, reword_modal,
};
use crate::picker::{file_options, picked_paths};
use crate::runtime::RuntimeFuture;
use crate::runtime::is_remote_path;
use crate::shortcuts::ShortcutRegistry;
use crate::theme;
use crate::views::open_external;
use gpui::ClickEvent;
use gpui_base::v_flex;

const REF_NOT_FOUND_CODE: &str = "git_ref_not_found";

impl RepositoryView {
    pub(super) fn open_ref_menu(
        &mut self,
        id: &str,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let target = match &self.state {
            RepositoryState::Ready(data) if names_remote(id) => data.remote_name_target(id),
            RepositoryState::Ready(data) if names_folder(id) => {
                data.folder_target(&self.sidebar_sections(data), id)
            }
            RepositoryState::Ready(_) if saved_view_id(id).is_some() => return,
            RepositoryState::Ready(data) if data.names_registered_only(id) => return,
            RepositoryState::Ready(data) if data.names_worktree(id) => {
                match data.worktree_entry(id) {
                    Some((index, worktree)) => match ContextTarget::worktree(index, worktree) {
                        Some(target) => Some(self.management.limit_terminal(target)),
                        None => return,
                    },
                    None => None,
                }
            }
            RepositoryState::Ready(data) => {
                data.context_target(id, |name| self.graph.ref_view(name))
            }
            _ => None,
        }
        .ok_or(copy::REFUSAL_TARGET_CHANGED);
        let target = target.map(|target| target.with_tip_from(|sha| self.tip_commit(sha)));
        let opened = target.is_ok();
        self.open_context_menu(target, position, cx);
        if opened {
            if let Some((remotes, _)) = self.command_context() {
                self.context.set_push_remote(self.commands.push_remote(&remotes));
            }
            self.inspect_ref_target(cx);
            self.inspect_folder_target(cx);
            self.sync_context_review(cx);
        }
    }

    fn tip_commit(&self, sha: &str) -> Option<TipCommit> {
        self.graph.detail(sha).map(|(node, _)| TipCommit {
            parent_labels: self.parent_labels(&node.parents),
            summary: node.summary.clone(),
            body: node.body.clone(),
            inspection: Inspection::Inspecting,
        })
    }

    fn parent_labels(&self, parents: &[String]) -> Vec<String> {
        (1..).zip(parents).map(|(number, parent)| self.parent_choice(number, parent)).collect()
    }

    pub(super) fn sync_context_review(&mut self, cx: &mut Context<Self>) {
        let Some((head, oid)) = self.context.review_query() else {
            return;
        };
        if self.repository_pull_requests.body().is_none()
            && !self.repository_pull_requests.is_loading()
        {
            self.load_repository_pull_requests(false, cx);
        }
        self.context.resolve_review(self.repository_pull_requests.review_for(&head, &oid));
    }

    pub(super) fn open_header_menu(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let target = match &self.state {
            RepositoryState::Ready(data) => {
                Ok(ContextTarget::Header { tags: data.tags.listed().map(Vec::len) })
            }
            _ => Err(copy::REFUSAL_TARGET_CHANGED),
        };
        self.open_context_menu(target, position, cx);
    }

    pub(super) fn open_commit_menu(
        &mut self,
        sha: &str,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let remote_branch = match &self.state {
            RepositoryState::Ready(data) => data.remote_branch_at(sha),
            _ => None,
        };
        let has_remote = match &self.state {
            RepositoryState::Ready(data) => !data.remotes.is_empty(),
            _ => false,
        };
        let picks = self.picks_at(sha);
        let target =
            self.graph.detail(sha).ok_or(copy::REFUSAL_COMMIT_UNKNOWN).and_then(|(node, _)| {
                Ok(ContextTarget::Commit {
                    picks: picks?,
                    inspection: Inspection::Inspecting,
                    remote_branch,
                    has_remote,
                    primary: self.graph.primary_ref(sha),
                    sha: sha.to_owned(),
                    parent_labels: self.parent_labels(&node.parents),
                    summary: node.summary.clone(),
                    body: node.body.clone(),
                })
            });
        let opened = target.is_ok();
        self.open_context_menu(target, position, cx);
        if opened && !self.kind().history_only() {
            self.inspect_commit_target(sha.to_owned(), cx);
        }
    }

    fn picks_at(&self, sha: &str) -> Result<Option<Picks>, ::texts::Text> {
        let RepositoryState::Ready(data) = &self.state else {
            return Ok(None);
        };
        if self.graph_members.len() <= 1 || !self.graph_members.contains(sha) {
            return Ok(None);
        }
        let commits = self
            .graph
            .oldest_first(self.graph_members.members())
            .ok_or(copy::REFUSAL_COMMIT_UNKNOWN)?;
        let branch = data.head_branch().map(|branch| branch.name.clone());
        let target = match &branch {
            Some(name) => name.clone(),
            None => copy::PICK_DETACHED_TARGET.to_owned(),
        };
        let head = data.head_oid(&self.path).or_else(|| self.working.head_sha().map(str::to_owned));
        Ok(Some(Picks { commits, target, head: (head, branch) }))
    }

    fn inspect_commit_target(&mut self, sha: String, cx: &mut Context<Self>) {
        let inspecting = self.runtime.read_operation(
            self.path.clone(),
            ReadOperation::ContextTarget { commit_oid: sha, branch_name: None },
            ReadResult::into_context_target,
        );
        self.await_inspection(
            inspecting,
            copy::CONTEXT_INSPECT_FAILED,
            ContextMenu::resolve_commit,
            cx,
        );
    }

    pub(super) fn inspect_ref_target(&mut self, cx: &mut Context<Self>) {
        let tip_oid =
            self.context.target().and_then(ContextTarget::tipped_ref_oid).map(str::to_owned);
        if let Some(oid) = tip_oid {
            self.inspect_commit_target(oid, cx);
        }
        self.inspect_rebase_target(cx);
    }

    fn inspect_rebase_target(&mut self, cx: &mut Context<Self>) {
        let (Some(ContextTarget::Branch(branch, _)), Some(head)) =
            (self.context.target(), self.context_head())
        else {
            return;
        };
        if branch.is_head {
            return;
        }
        let checking = self.runtime.read_operation(
            self.path.clone(),
            ReadOperation::RebaseAvailability {
                upstream_oid: branch.target_sha.clone(),
                head_oid: head.target_sha,
            },
            ReadResult::into_rebase_availability,
        );
        self.await_inspection(
            checking,
            copy::CONTEXT_REBASE_CHECK_FAILED,
            ContextMenu::resolve_rebase,
            cx,
        );
    }

    fn inspect_folder_target(&mut self, cx: &mut Context<Self>) {
        let candidates = self
            .context
            .target()
            .map(ContextTarget::unmerged_candidates)
            .filter(|names| !names.is_empty());
        if let Some(names) = candidates {
            let reading = self.runtime.unmerged_branches(self.path.clone(), names);
            self.await_inspection(
                reading,
                copy::CONTEXT_INSPECT_FAILED,
                ContextMenu::resolve_unmerged,
                cx,
            );
        }
    }

    fn await_inspection<T: 'static>(
        &mut self,
        inspecting: RuntimeFuture<T>,
        failure: impl Into<Caption>,
        resolve: fn(&mut ContextMenu, u64, Inspection<T>),
        cx: &mut Context<Self>,
    ) {
        let failure: Caption = failure.into();
        let generation = self.context.generation();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = inspecting.await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    let inspection = match outcome {
                        Ok(state) => Inspection::Ready(state),
                        Err(error) => {
                            if generation == view.context.generation() {
                                push_failure(&view.messages, failure, &error, cx);
                            }
                            Inspection::Failed
                        }
                    };
                    resolve(&mut view.context, generation, inspection);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn parent_choice(&self, number: usize, parent: &str) -> String {
        let short = short_oid(parent);
        let summary = self.graph.detail(parent).map(|(node, _)| node.summary.as_str());
        copy::parent_choice(number, &short, summary)
    }

    pub(super) fn open_working_menu(
        &mut self,
        index: usize,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let target = self
            .shown()
            .row(index)
            .map(|row| ContextTarget::WorkingFile {
                path: row.path.clone(),
                group: row.group,
                chosen: self.shown().choice(index),
                stash: self.shown().stash_selection(index),
                checkout: self.shown_path(),
            })
            .ok_or(copy::REFUSAL_TARGET_CHANGED);
        self.load_code_notes(cx);
        self.open_context_menu(target, position, cx);
    }

    pub fn compare_worktree(&mut self, path: PathBuf, target: String, cx: &mut Context<Self>) {
        let subject = copy::worktree_wip_subject(&target);
        self.compare_with_workdir(subject, WorkdirCompare::Worktree { path, target }, cx)
    }

    fn compare_with_workdir(
        &mut self,
        subject: String,
        workdir: WorkdirCompare,
        cx: &mut Context<Self>,
    ) {
        self.dependencies_mut(DiffSlot::History).clear();
        self.compare_file = None;
        self.compare_files.cancel();
        let reading = self.workdir_compare_diff(&workdir);
        self.load_diff_with(&subject, reading, DiffSlot::History, cx);
        self.shown_compare = Some(ShownCompare { subject, workdir: Some(workdir) });
        self.open_diff(cx);
    }

    pub(super) fn workdir_compare_diff(&self, compare: &WorkdirCompare) -> DiffReading {
        match compare {
            WorkdirCompare::Commit(sha) => DiffReading::new(self.path.clone(), |path| {
                self.runtime.working_diff(path, DiffTarget::TreeToWorkdir { sha: sha.clone() })
            }),
            WorkdirCompare::Worktree { path, target } => DiffReading::new(path.clone(), |path| {
                self.runtime.read_operation(
                    path,
                    ReadOperation::WorktreeWipDiff { target_ref: target.clone() },
                    ReadResult::into_diff,
                )
            }),
        }
    }

    fn create_commit_patch(&mut self, sha: String, cx: &mut Context<Self>) {
        let creating = self.runtime.read_operation(
            self.path.clone(),
            ReadOperation::CommitPatch { commit_oid: sha },
            ReadResult::into_create_patch_from_commit,
        );
        self.copy_patch_to_clipboard(creating, cx);
    }

    pub(super) fn copy_stash_patch(&mut self, stash: &StashEntry, cx: &mut Context<Self>) {
        let creating = self.runtime.stash_patch(self.path.clone(), stash);
        self.copy_patch_to_clipboard(creating, cx);
    }

    fn copy_patch_to_clipboard(&mut self, creating: RuntimeFuture<String>, cx: &mut Context<Self>) {
        self.spawn_tracked(
            copy::JOB_CREATING_PATCH,
            creating,
            cx,
            |view, outcome, cx| match outcome {
                Ok(patch) => {
                    copy_to_clipboard(patch, copy::COPIED_PATCH, cx);
                }
                Err(error) => view.report_operation_error(copy::PATCH_CREATE_FAILED, &error, cx),
            },
        );
    }

    fn apply_patch_file(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(file_options(copy::MENU_APPLY_PATCH, false));
        let runtime = self.runtime.clone();
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let Some(source) = picked_paths(picked, &messages, cx).await.into_iter().next() else {
                return;
            };
            let outcome = track(
                &jobs,
                &messages,
                copy::JOB_APPLYING_PATCH,
                runtime.read_patch_file(source),
                cx,
            )
            .await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| match outcome {
                    Ok(text) => view.spawn_plan(apply_patch_plan(text), cx),
                    Err(error) => view.report_operation_error(copy::PATCH_READ_FAILED, &error, cx),
                });
            }
        })
        .detach();
    }

    fn delete_local_branches(
        &mut self,
        requests: Vec<BranchDeleteRequest>,
        cx: &mut Context<Self>,
    ) {
        let names = requests.iter().map(|request| request.branch_name.clone()).collect();
        let operations = requests
            .into_iter()
            .map(|request| MutationOperation::DeleteBranch { request })
            .collect();
        let deleting = self.runtime.mutate_each(self.path.clone(), operations);
        self.settle_each(
            copy::JOB_CONTEXT_DELETE,
            copy::COMMON_COULD_NOT_DELETE,
            names,
            deleting,
            |_, _, _| {},
            cx,
        );
    }

    pub(super) fn find_tag_at_remotes(&mut self, tag: &str, object: &str, cx: &mut Context<Self>) {
        let RepositoryState::Ready(data) = &self.state else {
            return;
        };
        for remote in data.remotes.clone() {
            let operation = TransportOperation::RemoteTip {
                remote_name: remote.name.clone(),
                branch_name: format!("{TAG_REF_PREFIX}{tag}"),
            };
            let asked = self.runtime.transport(self.path.clone(), operation, None);
            let looking = async move {
                match asked.await.and_then(|settlement| settlement.result) {
                    Ok(TransportResult::RemoteTip(oid)) => Ok(Some(oid)),
                    Ok(_) => {
                        Err(Error::Validation { reason: copy::COMMAND_OUTCOME_INVALID.to_owned() })
                    }
                    Err(error) if error.code() == REF_NOT_FOUND_CODE => Ok(None),
                    Err(error) => Err(error),
                }
            };
            let (tag, local_object) = (tag.to_owned(), object.to_owned());
            self.spawn_tracked(copy::JOB_CHECKING_TAG, looking, cx, move |view, outcome, cx| {
                match outcome {
                    Ok(Some(remote_object)) => {
                        let target = ContextTarget::RemoteTag {
                            remote: remote.name,
                            tag,
                            remote_object,
                            local_object,
                        };
                        view.offer_remote_tag_deletion(target, cx)
                    }
                    Ok(None) => {}
                    Err(error) => {
                        view.report_operation_error(copy::TAG_REMOTE_CHECK_FAILED, &error, cx)
                    }
                }
            });
        }
    }

    fn offer_remote_tag_deletion(&mut self, target: ContextTarget, cx: &mut Context<Self>) {
        let ContextTarget::RemoteTag { remote, tag, .. } = &target else {
            return;
        };
        let (tag, kept) = (tag.to_owned(), remote.to_owned());
        let message = ::texts::Label::sentence(move || copy::tag_still_at_remote(&tag, &kept));
        let view = cx.weak_entity();
        let ask = ToastAction::new(copy::TAG_DELETE_AT_REMOTE, move |_, cx| {
            if let Some(view) = view.upgrade() {
                view.update(cx, |view, cx| {
                    view.open_context_menu(Ok(target.clone()), Point::default(), cx);
                    view.context_action(ContextAction::Activate(ContextCommand::DeleteRemote), cx);
                });
            }
        });
        push_severity(&self.messages, MessageSeverity::Warning, message, None, Some(ask), cx);
    }

    fn delete_remote_branches(
        &mut self,
        requests: Vec<DeleteRemoteBranchRequest>,
        cx: &mut Context<Self>,
    ) {
        let tags = requests.iter().all(|request| request.branch_name.starts_with(TAG_REF_PREFIX));
        let (job, failure) = if tags {
            (copy::JOB_DELETING_REMOTE_TAG, copy::REMOTE_TAG_DELETE_FAILED)
        } else {
            (copy::JOB_DELETING_REMOTE_BRANCH, copy::REMOTE_DELETE_FAILED)
        };
        let runtime = self.runtime.clone();
        let path = self.path.clone();
        let names = requests
            .iter()
            .map(|request| format!("{}/{}", request.remote_name, request.branch_name))
            .collect();
        let deleting = async move {
            let mut settled = Vec::with_capacity(requests.len());
            for request in requests {
                let deleted = async {
                    let settlement = runtime
                        .transport(
                            path.clone(),
                            TransportOperation::DeleteRemoteBranch { request },
                            None,
                        )
                        .await?;
                    match settlement.result? {
                        TransportResult::DeleteRemoteBranch(outcome) => Ok(outcome),
                        _ => Err(Error::Validation {
                            reason: copy::COMMAND_OUTCOME_INVALID.to_owned(),
                        }),
                    }
                };
                settled.push(deleted.await);
            }
            Ok(settled)
        };
        self.settle_each(
            job,
            failure,
            names,
            deleting,
            |view, outcome, cx| {
                let severity = if outcome.warnings.is_empty() {
                    MessageSeverity::Info
                } else {
                    MessageSeverity::Warning
                };
                let lines = push_warning_lines(&outcome.warnings);
                view.messages.update(cx, |messages, cx| {
                    let (remote, branch) =
                        (outcome.remote_name.clone(), outcome.branch_name.clone());
                    let summary = ::texts::Label::sentence(move || {
                        copy::remote_branch_deleted(&remote, &branch)
                    });
                    messages.push_lines(severity, summary, &lines, cx)
                });
            },
            cx,
        );
    }

    fn settle_each<T: 'static>(
        &mut self,
        job: impl Into<Caption>,
        failure: impl Into<Caption>,
        names: Vec<String>,
        deleting: impl Future<Output = shared_errors::Result<Vec<shared_errors::Result<T>>>> + 'static,
        report: impl Fn(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let failure: Caption = failure.into();
        let job: Caption = job.into();
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let settled = track_classified(
                &jobs,
                &messages,
                job,
                deleting,
                |settled| {
                    if settled.iter().any(|item| item.is_err()) {
                        JobOutcome::Failed
                    } else {
                        JobOutcome::Finished
                    }
                },
                cx,
            )
            .await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    match settled {
                        Ok(settled) => {
                            let mut errors = Vec::new();
                            for (name, outcome) in names.iter().zip(settled) {
                                match outcome {
                                    Ok(outcome) => report(view, outcome, cx),
                                    Err(error) => errors.push((name.as_str(), error)),
                                }
                            }
                            for (_, error) in &errors {
                                if let Some(reason) = mutation_unavailable_reason(error) {
                                    view.mark_unavailable(reason, cx);
                                }
                            }
                            let failures: Vec<_> =
                                errors.iter().map(|(name, error)| (*name, error)).collect();
                            view.messages.update(cx, |messages, cx| {
                                messages.push_batch_errors(failure, &failures, cx)
                            });
                        }
                        Err(error) => view.report_operation_error(failure, &error, cx),
                    }
                    view.reload(cx);
                });
            }
        })
        .detach();
    }

    pub(super) fn open_review_in_browser(&mut self, target: ReviewTarget, cx: &mut Context<Self>) {
        let opening =
            self.runtime.review_browser_url(target.connection_id, target.remote_id, target.number);
        self.open_browser_job(
            copy::COMMON_OPENING_PULL_REQUEST,
            copy::REVIEW_OPEN_FAILED,
            opening,
            cx,
        );
    }

    pub(super) fn start_pull_request(
        &mut self,
        remote_ref_name: String,
        expected_oid: String,
        cx: &mut Context<Self>,
    ) {
        let starting =
            self.runtime.start_pull_request_url(self.path.clone(), remote_ref_name, expected_oid);
        self.open_browser_job(
            copy::JOB_STARTING_PULL_REQUEST,
            copy::PULL_REQUEST_START_FAILED,
            starting,
            cx,
        );
    }

    pub(super) fn open_browser_job(
        &self,
        label: ::texts::Text,
        failure: ::texts::Text,
        work: impl Future<Output = shared_errors::Result<String>> + 'static,
        cx: &mut Context<Self>,
    ) {
        self.spawn_tracked(label, work, cx, move |view, outcome, cx| {
            open_external(outcome.map(Some), failure, &view.messages, None, cx)
        });
    }

    fn open_working_file(
        &mut self,
        path: String,
        action: WorkdirFileAction,
        cx: &mut Context<Self>,
    ) {
        let opening = self.runtime.open_workdir_file(self.shown_path(), path, action);
        let messages = self.messages.clone();
        let jobs = self.jobs.clone();
        cx.spawn(async move |_: WeakEntity<Self>, cx: &mut AsyncApp| {
            if let Err(error) =
                track(&jobs, &messages, copy::JOB_OPENING_WORKING_FILE, opening, cx).await
            {
                push_failure(&messages, copy::COMMON_COULD_NOT_OPEN_THE_FILE, &error, cx);
            }
        })
        .detach();
    }

    pub(super) fn open_file_menu(
        &mut self,
        index: usize,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let target = self
            .detail
            .file(index)
            .map(|file| ContextTarget::File { index, path: file.path.to_string() })
            .ok_or(copy::REFUSAL_TARGET_CHANGED);
        self.load_code_notes(cx);
        self.open_context_menu(target, position, cx);
    }

    pub(super) fn open_review_file_menu(
        &mut self,
        index: usize,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let target = self
            .review_diff
            .listed_path(index)
            .map(|path| ContextTarget::ReviewFile(path.to_owned()))
            .ok_or(copy::REFUSAL_TARGET_CHANGED);
        self.open_context_menu(target, position, cx);
    }

    pub(super) fn open_diff_line_menu(
        &mut self,
        file: usize,
        line: u32,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let target = self.diff.new_path(file).map(|path| {
            let blob = self.diff.new_blob_oid(file).map(str::to_owned);
            ContextTarget::DiffLine(NoteLine { path: path.to_owned(), line, blob })
        });
        self.open_context_menu(target.ok_or(copy::REFUSAL_TARGET_CHANGED), position, cx);
    }

    pub(super) fn open_issue_menu(
        &mut self,
        index: usize,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.issue_card.dismiss();
        let target =
            self.issues.target(index).map(ContextTarget::Issue).ok_or(copy::REFUSAL_TARGET_CHANGED);
        self.open_context_menu(target, position, cx);
    }

    fn act_on_issue(
        &mut self,
        target: &IssueTarget,
        action: fn(usize) -> IssuesAction,
        cx: &mut Context<Self>,
    ) {
        match self.issues.position_of(target) {
            Some(index) => self.issues_action(action(index), cx),
            None => self.refuse_management(copy::REFUSAL_TARGET_CHANGED.as_str(), cx),
        }
    }

    pub(super) fn open_context_menu(
        &mut self,
        target: Result<ContextTarget, ::texts::Text>,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        match target {
            Ok(target) => {
                self.close_ref_menu(cx);
                self.toolbar_menu = None;
                self.context.show(target, position);
            }
            Err(refusal) => self.warn(refusal, None, cx),
        }
        cx.notify();
    }

    pub(super) fn context_action(&mut self, action: ContextAction, cx: &mut Context<Self>) {
        match action {
            ContextAction::Dismiss => self.context.dismiss(),
            ContextAction::Move(step) => {
                let enabled = self.context_enabled();
                self.context.step_highlight(step, &enabled);
            }
            ContextAction::Cancel => self.context.cancel_prompt(),
            ContextAction::ToggleSign => self.context.toggle_sign(),
            ContextAction::Activate(command) => {
                let head = self.context_head();
                match self.context.activate(command, head.as_ref()) {
                    Ok(Some(effect)) => self.apply_context_effect(effect, cx),
                    Ok(None) => {
                        self.context.focus_pending = self.context.awaiting_input();
                        self.preview_confirmation(cx);
                        if matches!(
                            command,
                            ContextCommand::CreateTag | ContextCommand::CreateAnnotatedTag
                        ) {
                            self.offer_tag_signing(cx);
                        }
                    }
                    Err(refusal) => self.refuse_operation(refusal, cx),
                }
            }
            ContextAction::ChooseMainline(parent) => match self.context.choose_mainline(parent) {
                Ok(()) => {
                    self.context.focus_pending = self.context.awaiting_input();
                    self.preview_confirmation(cx);
                }
                Err(refusal) => self.refuse_operation(refusal, cx),
            },
            ContextAction::Confirm => {
                let head = self.context_head();
                match self.context.confirm(head.as_ref()) {
                    Ok(Some(effect)) => self.apply_context_effect(effect, cx),
                    Ok(None) => {}
                    Err(refusal) => self.refuse_operation(refusal, cx),
                }
            }
            ContextAction::Submit
                if !self.context.preview_current(self.context_head().as_ref()) =>
            {
                self.context.dismiss();
                self.refuse_operation(OperationRefusal::TargetChanged, cx);
            }
            ContextAction::Submit => match self.context.submit_prompt() {
                Ok(Some(effect)) => self.apply_context_effect(effect, cx),
                Ok(None) => self.context.focus_pending = self.context.awaiting_input(),
                Err(refusal) => self.refuse_operation(refusal, cx),
            },
        }
        cx.notify();
    }

    fn preview_confirmation(&mut self, cx: &mut Context<Self>) {
        let head = self.context_head();
        let Some((generation, operation, checks_remote)) =
            self.context.preview_request(head.as_ref())
        else {
            return;
        };
        let label =
            if checks_remote { copy::JOB_CHECKING_REMOTE } else { copy::JOB_PREVIEWING_REMOVAL };
        let path = match operation {
            DestructiveOperation::DiscardFiles { .. } => match self.context.target() {
                Some(ContextTarget::WorkingFile { checkout, .. }) => checkout.clone(),
                _ => self.shown_path(),
            },
            _ => self.path.clone(),
        };
        let reading = self.runtime.preview_destructive(path, operation);
        self.spawn_tracked(label, reading, cx, move |view, outcome, cx| {
            let read = view.read_destructive_consequence(outcome, checks_remote, cx);
            view.context.set_consequence(generation, read);
            cx.notify();
        });
    }

    fn offer_tag_signing(&mut self, cx: &mut Context<Self>) {
        if is_remote_path(&self.path) {
            return;
        }
        let generation = self.context.generation();
        let path = self.path.clone();
        let reading = cx.background_spawn(async move { signing_rows::load(Some(&path)) });
        self.spawn_tracked(copy::JOB_READING_SIGNING, reading, cx, move |view, outcome, cx| {
            match outcome {
                Ok(rows) => view.context.offer_signing(generation, &rows),
                Err(error) => {
                    view.report_operation_error(copy::TAG_FAILED, &error, cx);
                }
            }
            cx.notify();
        });
    }

    fn push_tag(&mut self, tag: String, request: PushRefspecRequest, cx: &mut Context<Self>) {
        let runtime = self.runtime.clone();
        let path = self.path.clone();
        let names = vec![tag.clone()];
        let pushing = async move {
            let pushed = async {
                let operation = TransportOperation::PushRefspec { request };
                match runtime.transport(path, operation, None).await?.result? {
                    TransportResult::PushRefspec(outcome) => Ok(outcome),
                    _ => {
                        Err(Error::Validation { reason: copy::COMMAND_OUTCOME_INVALID.to_owned() })
                    }
                }
            };
            Ok(vec![pushed.await])
        };
        self.settle_each(
            copy::JOB_PUSHING,
            copy::PUSH_FAILED,
            names,
            pushing,
            move |view, outcome, cx| {
                let severity = if outcome.warnings.is_empty() {
                    MessageSeverity::Info
                } else {
                    MessageSeverity::Warning
                };
                let lines = push_warning_lines(&outcome.warnings);
                view.messages.update(cx, |messages, cx| {
                    let pushed = tag.clone();
                    let summary = ::texts::Label::sentence(move || copy::tag_pushed(&pushed));
                    messages.push_lines(severity, summary, &lines, cx)
                });
            },
            cx,
        );
    }

    fn context_enabled(&self) -> Vec<bool> {
        match (self.context.target(), &self.state) {
            (Some(target), RepositoryState::Ready(data)) => enabled_flags(
                self.context.picker().map(|picker| picker.entry_count()),
                &context_items(self.kind(), target, data.head_branch()),
            ),
            _ => Vec::new(),
        }
    }

    pub(super) fn settle_context_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(&self.context_return, ContextReturn::Holding { viewport, .. }
            if *viewport != window.viewport_size())
        {
            self.context.dismiss();
        }
        match (&self.context_return, self.context.is_open()) {
            (ContextReturn::Idle, true) => {
                self.context_return = ContextReturn::Holding {
                    previous: window.focused(cx),
                    viewport: window.viewport_size(),
                };
            }
            (ContextReturn::Holding { .. }, false) => {
                if let ContextReturn::Holding { previous, .. } =
                    std::mem::take(&mut self.context_return)
                {
                    match previous {
                        Some(previous) => window.focus(&previous, cx),
                        None => window.focus(&self.root_focus, cx),
                    }
                }
                self.surface_was_open = false;
            }
            _ => {}
        }
    }

    pub(super) fn dismiss_context_on_scroll(&mut self, cx: &mut Context<Self>) {
        if self.context.is_open() && !self.context.awaiting_input() {
            self.context.dismiss();
            cx.notify();
        }
    }

    fn context_head(&self) -> Option<shared_types::BranchRef> {
        match &self.state {
            RepositoryState::Ready(data) => data.head_branch().cloned(),
            _ => None,
        }
    }

    pub(super) fn apply_context_effect(&mut self, effect: ContextEffect, cx: &mut Context<Self>) {
        match effect {
            ContextEffect::Plan(plan) => self.spawn_plan(plan, cx),
            ContextEffect::WorkingPlan { checkout, plan } => self.spawn_plan_at(checkout, plan, cx),
            ContextEffect::Switch(target) => self.spawn_switch(target, None, cx),
            ContextEffect::Copy(text, line) => copy_to_clipboard(text, line, cx),
            ContextEffect::OpenFile(index) => self.select_file(index, cx),
            ContextEffect::Rebase { upstream, head } => {
                let ready = self.operations.rebase.is_some() || self.close_panels(cx);
                if ready {
                    self.spawn_rebase_build(upstream, head, cx)
                }
            }
            ContextEffect::CreateBranchAt(sha) => {
                self.detail_intent(DetailIntent::Navigate(sha.clone()), cx);
                let selected = self.graph_selected.as_deref() == Some(sha.as_str());
                if selected || self.graph.display_index(&sha).is_none() {
                    self.open_branch_form_at(Some(sha), cx);
                }
            }
            ContextEffect::SelectCommit(sha) => self.detail_intent(DetailIntent::Navigate(sha), cx),
            ContextEffect::Bisect(sha) => self.open_bisect_preview(String::new(), sha, cx),
            ContextEffect::CiRuns(sha) => self.show_commit_ci(sha, cx),
            ContextEffect::Explain(sha) => self.explain_commit(&sha, cx),
            ContextEffect::DeleteLocalBranches(requests) => {
                self.delete_local_branches(requests, cx)
            }
            ContextEffect::DeleteRemoteBranches(requests) => {
                self.delete_remote_branches(requests, cx)
            }
            ContextEffect::PushTag { tag, request } => self.push_tag(tag, request, cx),
            ContextEffect::SetFolders { keys, collapsed } => {
                for key in keys {
                    if collapsed {
                        self.collapsed_folders.insert(key);
                    } else {
                        self.collapsed_folders.remove(&key);
                    }
                }
                cx.notify();
            }
            ContextEffect::ApplyPatch => self.apply_patch_file(cx),
            ContextEffect::OpenReview(target) => cx.emit(RepositoryEvent::OpenReview(target)),
            ContextEffect::OpenReviewInBrowser(target) => self.open_review_in_browser(target, cx),
            ContextEffect::StartPullRequest { head, published } => {
                self.open_new_pull_request(head, published, cx)
            }
            ContextEffect::Pin(reference) => self.pin_graph(reference, cx),
            ContextEffect::ToggleSection(kind) => self.toggle_section_visibility(kind, cx),
            ContextEffect::ToggleHiddenRef(name) => self.toggle_hidden_ref(&name, cx),
            ContextEffect::ToggleSoloRef(name) => self.toggle_solo_ref(&name, cx),
            ContextEffect::CreatePatch(sha) => self.create_commit_patch(sha, cx),
            ContextEffect::CompareWithWorkdir(sha) => {
                let subject = copy::workdir_compare_subject(short_oid(&sha));
                self.compare_with_workdir(subject, WorkdirCompare::Commit(sha), cx)
            }
            ContextEffect::CompareWorktree { path, target } => {
                self.compare_worktree(PathBuf::from(path), target, cx)
            }
            ContextEffect::Run(kind) => self.command_action(CommandAction::Run(kind), cx),
            ContextEffect::SelectWorkingFile { path, group } => {
                match self.shown().index_of(&path, group) {
                    Some(index) => self.select_working(index, cx),
                    None => self.refuse_management(copy::REFUSAL_TARGET_CHANGED.as_str(), cx),
                }
            }
            ContextEffect::OpenWorkingFile(path) => {
                self.open_working_file(path, WorkdirFileAction::Open, cx)
            }
            ContextEffect::RevealWorkingFile(path) => {
                self.open_working_file(path, WorkdirFileAction::Reveal, cx)
            }
            ContextEffect::PurgeFromHistory(path) => self.open_history_purge(Some(&path), cx),
            ContextEffect::FileNotes { checkout, path } => {
                let checkout = match checkout {
                    Some(checkout) => checkout,
                    None => self.notes_checkout(),
                };
                self.open_code_notes(checkout, path, None, cx)
            }
            ContextEffect::AddNote(line) => self.add_note_on_line(line, cx),
            ContextEffect::Issue(target, action) => self.act_on_issue(&target, action, cx),
            ContextEffect::Surface(surface) => self.open_surface(surface, cx),
            ContextEffect::Management(action) => self.management_action(action, cx),
            ContextEffect::FetchRemote(name) => self.fetch_remotes(vec![name], cx),
            ContextEffect::RemoveRemote(index) => {
                self.management_action(ManagementAction::Open(ManagementTab::Remotes), cx);
                self.management_action(ManagementAction::RemoveRemote(index), cx);
            }
            ContextEffect::RunAgentOnWorktree(base) => {
                cx.emit(RepositoryEvent::RunAgentOnWorktree(base))
            }
            ContextEffect::InspectWorktree(path) => {
                self.select_worktree(&path, cx);
            }
            ContextEffect::OpenWorktreeTab(index) => {
                self.management_action(ManagementAction::OpenWorktree(index), cx)
            }
            ContextEffect::OpenWorktreeTerminal(path) => {
                cx.emit(RepositoryEvent::OpenTerminal(PathBuf::from(path)))
            }
            ContextEffect::RemoveWorktree { index, with_branch } => {
                self.management_action(ManagementAction::Open(ManagementTab::Worktrees), cx);
                let removal = if with_branch {
                    ManagementAction::RemoveWorktreeWithBranch(index)
                } else {
                    ManagementAction::RemoveWorktree(index)
                };
                self.management_action(removal, cx);
            }
            ContextEffect::ToggleWorkingFile { path, group } => {
                match self.shown().index_of(&path, group) {
                    Some(index) => self.toggle_working(index, cx),
                    None => self.refuse_management(copy::REFUSAL_TARGET_CHANGED.as_str(), cx),
                }
            }
            ContextEffect::IgnoreWorkingFile { path, group } => {
                match self.shown().index_of(&path, group) {
                    Some(index) => {
                        if let Some(plan) = self.shown_mut().ignore(index) {
                            self.run_mutation(plan, None, cx);
                        }
                    }
                    None => self.refuse_management(copy::REFUSAL_TARGET_CHANGED.as_str(), cx),
                }
            }
        }
    }

    pub(super) fn context_panel(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let target = self.context.target()?;
        let RepositoryState::Ready(data) = &self.state else {
            return None;
        };
        let items = context_items(self.kind(), target, data.head_branch());
        let enabled =
            enabled_flags(self.context.picker().map(|picker| picker.entry_count()), &items);
        self.context.seed_highlight(&enabled);
        let registry = cx.global::<ShortcutRegistry>();
        let notes = self.context.target().and_then(|target| match target {
            ContextTarget::File { path, .. } | ContextTarget::WorkingFile { path, .. } => {
                self.code_notes.model.count(path)
            }
            _ => None,
        });
        let items: Vec<(ContextItem, Option<SharedString>)> = items
            .into_iter()
            .map(|mut item| {
                if item.command == ContextCommand::FileNotes {
                    item.count = notes;
                }
                let chord = item.command.shortcut_id().and_then(|id| registry.chord_label(id));
                (item, chord)
            })
            .collect();
        let multiline = self.context.multiline_prompt();
        if self.context.take_focus_pending() {
            match (self.context.prompt(), self.searches.get(CONTEXT_PROMPT_ID)) {
                (Some(_), Some(search)) if !multiline => search.focus(window, cx),
                (Some(_), _) if multiline => {}
                _ => window.focus(&self.context.focus, cx),
            }
        }
        let handler: ContextHandler = bind(&cx.entity(), Self::context_action);
        if let Some(confirmation) = self.context.confirmation() {
            let consequence = self.context.consequence_view().with_branch_protection(
                self.branch_protection.as_ref().and_then(|(_, protected)| *protected),
            );
            let may_prefer_revert = self.context.confirmation_may_prefer_revert();
            let focus = &self.context.focus;
            return Some(confirmation_modal(
                &confirmation,
                &consequence,
                may_prefer_revert,
                focus,
                &handler,
            ));
        }
        let label = self.context.prompt_label();
        let field = self.context.prompt().and_then(|_| {
            let label = label?;
            if !multiline {
                return Some(
                    self.search_field_with(CONTEXT_PROMPT_ID, name_input_field)
                        .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                            if event.keystroke.key == KEY_ENTER {
                                this.context_action(ContextAction::Submit, cx);
                            }
                        }))
                        .into_any_element(),
                );
            }
            let entity = cx.entity();
            Some(
                text_input(
                    CONTEXT_PROMPT_ID,
                    self.context.prompt_text(),
                    label,
                    move |text, _, cx| {
                        entity.update(cx, |this, cx| {
                            this.context.set_prompt_text(text);
                            cx.notify();
                        })
                    },
                )
                .multiline(theme::REWORD_MESSAGE_FIELD_HEIGHT_PX)
                .autofocus(true)
                .into_any_element(),
            )
        });
        let field = field.map(|field| match self.context.signing() {
            Some((command, signing)) => {
                let note = match (signing, command) {
                    (TagSigning::Offered(sign), ContextCommand::CreateAnnotatedTag) => {
                        let toggle = cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.context_action(ContextAction::ToggleSign, cx)
                        });
                        let pill = mode_pill(CONTEXT_SIGN_TAG_ID, copy::SIGN_TAG, sign, toggle);
                        Some(pill.into_any_element())
                    }
                    (TagSigning::Offered(_), _) => None,
                    (TagSigning::Configured, ContextCommand::CreateTag) => {
                        Some(muted_text(copy::TAG_SIGNING_NEEDS_MESSAGE).into_any_element())
                    }
                    (TagSigning::Configured, _) => {
                        Some(muted_text(copy::TAG_SIGNED_BY_CONFIG).into_any_element())
                    }
                };
                v_flex().child(field).children(note).into_any_element()
            }
            None => field,
        });
        match field {
            Some(field) if multiline => Some(reword_modal(
                label?,
                field,
                &self.context.consequence_view().with_branch_protection(
                    self.branch_protection.as_ref().and_then(|(_, protected)| *protected),
                ),
                &handler,
            )),
            field => Some(context_menu(&self.context, &items, window, field, &handler)),
        }
    }
}

fn enabled_flags(picker_entries: Option<usize>, items: &[ContextItem]) -> Vec<bool> {
    match picker_entries {
        Some(count) => vec![true; count],
        None => items.iter().map(|item| item.enabled).collect(),
    }
}

#[derive(Default)]
pub(super) enum ContextReturn {
    #[default]
    Idle,
    Holding {
        previous: Option<FocusHandle>,
        viewport: Size<Pixels>,
    },
}
