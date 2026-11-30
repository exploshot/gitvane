use std::future::Future;
use std::path::PathBuf;
use std::rc::Rc;

use gpui::prelude::*;
use gpui::{
    AnyElement, App, AsyncApp, ClipboardItem, Context, FocusHandle, KeyDownEvent,
    PathPromptOptions, Pixels, Point, SharedString, Size, WeakEntity, Window, px,
};

use workspace_runtime::workdir_files::WorkdirFileAction;

use shared_errors::Error;
use shared_types::{BranchDeleteRequest, DeleteRemoteBranchRequest, DiffTarget, StashEntry};
use workspace_runtime::mutations::MutationOperation;
use workspace_runtime::transport::{TransportOperation, TransportResult};

use super::{DiffSlot, RepositoryEvent, RepositoryState, RepositoryView};
use crate::atoms::text_input;
use crate::copy;
use crate::element_ids::{CONTEXT_PROMPT_ID, KEY_ENTER};
use crate::jobs::{JobOutcome, track, track_classified};
use crate::messages::MessageSeverity;
use crate::model::{
    CommandAction, ContextAction, ContextEffect, ContextItem, ContextMenu, ContextTarget,
    Inspection, IssueTarget, IssuesAction, ManagementAction, ManagementTab, ReviewTarget,
    TipCommit, apply_patch_plan, is_browsable, items as context_items, names_folder,
    push_warning_lines, short_oid, sidebar_sections,
};
use crate::organisms::{
    ContextHandler, ContextMenuView, DetailIntent, confirmation_modal, context_menu, reword_modal,
};
use crate::picker::picked_paths;
use crate::runtime::RuntimeFuture;
use crate::shortcuts::ShortcutRegistry;
use crate::theme;

impl RepositoryView {
    pub(super) fn open_ref_menu(
        &mut self,
        id: &str,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let target = match &self.state {
            RepositoryState::Ready(data) if names_folder(id) => {
                data.folder_target(&sidebar_sections(data, &self.filter), id)
            }
            RepositoryState::Ready(data) if data.names_registered_only(id) => return,
            RepositoryState::Ready(data) if data.names_worktree(id) => {
                match data.worktree_entry(id) {
                    Some((index, worktree)) => match ContextTarget::worktree(index, worktree) {
                        Some(target) => Some(target),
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
            self.inspect_ref_target(cx);
            self.sync_context_review(cx);
        }
    }

    fn tip_commit(&self, sha: &str) -> Option<TipCommit> {
        self.graph.detail(sha).map(|(node, _)| TipCommit {
            parent_labels: (1..)
                .zip(&node.parents)
                .map(|(number, parent)| self.parent_choice(number, parent))
                .collect(),
            summary: node.summary.clone(),
            body: node.body.clone(),
            inspection: Inspection::Inspecting,
        })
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
            RepositoryState::Ready(data) => Ok(ContextTarget::Header {
                tags: data.tags.listed().map(Vec::len),
                submodules_loading: self.loads.in_flight(),
                managing_worktrees: self.management.tab() == Some(ManagementTab::Worktrees),
            }),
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
        let target = self
            .graph
            .detail(sha)
            .map(|(node, _)| ContextTarget::Commit {
                inspection: Inspection::Inspecting,
                remote_branch,
                primary: self.graph.primary_ref(sha),
                sha: sha.to_owned(),
                parent_labels: (1..)
                    .zip(&node.parents)
                    .map(|(number, parent)| self.parent_choice(number, parent))
                    .collect(),
                summary: node.summary.clone(),
                body: node.body.clone(),
            })
            .ok_or(copy::REFUSAL_COMMIT_UNKNOWN);
        let opened = target.is_ok();
        self.open_context_menu(target, position, cx);
        if opened {
            self.inspect_commit_target(sha.to_owned(), cx);
        }
    }

    fn inspect_commit_target(&mut self, sha: String, cx: &mut Context<Self>) {
        let inspecting = self.runtime.inspect_context_target(self.path.clone(), sha);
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
        let checking = self.runtime.rebase_availability(
            self.path.clone(),
            branch.target_sha.clone(),
            head.target_sha,
        );
        self.await_inspection(
            checking,
            copy::CONTEXT_REBASE_CHECK_FAILED,
            ContextMenu::resolve_rebase,
            cx,
        );
    }

    fn await_inspection<T: 'static>(
        &mut self,
        inspecting: RuntimeFuture<T>,
        failure: &'static str,
        resolve: fn(&mut ContextMenu, u64, Inspection<T>),
        cx: &mut Context<Self>,
    ) {
        let generation = self.context.generation();
        cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let outcome = inspecting.await;
            if let Some(view) = this.upgrade() {
                view.update(cx, |view, cx| {
                    let inspection = match outcome {
                        Ok(state) => Inspection::Ready(state),
                        Err(error) => {
                            if generation == view.context.generation() {
                                view.messages.update(cx, |messages, cx| {
                                    messages.push_error(failure, &error, cx)
                                });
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
            .map(|row| ContextTarget::WorkingFile { path: row.path.clone(), group: row.group })
            .ok_or(copy::REFUSAL_TARGET_CHANGED);
        self.open_context_menu(target, position, cx);
    }

    fn compare_commit_with_workdir(&mut self, sha: String, cx: &mut Context<Self>) {
        let subject = copy::workdir_compare_subject(&short_oid(&sha));
        self.dependencies_mut(DiffSlot::History).clear();
        self.compare_file = None;
        let loading =
            self.runtime.working_diff(self.path.clone(), DiffTarget::TreeToWorkdir { sha });
        self.load_diff_with(&subject, loading, DiffSlot::History, cx);
        self.compare_subject = Some(subject);
        self.open_diff(cx);
    }

    fn compare_commit_with_head(&mut self, sha: String, cx: &mut Context<Self>) {
        match self.working.head_sha().map(str::to_owned) {
            Some(head) => {
                self.load_short_compare(head, sha, cx);
                self.open_diff(cx);
            }
            None => self
                .messages
                .update(cx, |messages, cx| messages.push(copy::COMPARE_NEEDS_COMMIT, None, cx)),
        }
        cx.notify();
    }

    fn preview_stash(&mut self, entry: StashEntry, cx: &mut Context<Self>) {
        let (id, stash) = match &self.state {
            RepositoryState::Ready(data) => {
                let id = data.stash_id_for_oid(&entry.oid);
                let stash = id.as_deref().and_then(|id| data.stash_entry(id)).cloned();
                (id, stash)
            }
            _ => (None, None),
        };
        match id {
            Some(id) => self.show_stash(&id, stash, cx),
            None => self.refuse_management(copy::REFUSAL_STASH_GONE, cx),
        }
    }

    fn compare_worktree_with_ref(&mut self, path: String, target: String, cx: &mut Context<Self>) {
        let subject = copy::worktree_wip_subject(&target);
        self.dependencies_mut(DiffSlot::History).clear();
        self.compare_file = None;
        let loading = self.runtime.worktree_wip_diff(PathBuf::from(path), target);
        self.load_diff_with(&subject, loading, DiffSlot::History, cx);
        self.compare_subject = Some(subject);
        self.open_diff(cx);
    }

    fn announce_list(
        &mut self,
        none: String,
        summary: String,
        lines: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        if lines.is_empty() {
            self.announce(none, cx);
            return;
        }
        self.messages.update(cx, |messages, cx| {
            messages.push_lines(MessageSeverity::Info, summary, &lines, cx)
        });
    }

    fn show_containing_branches(&mut self, sha: String, cx: &mut Context<Self>) {
        let finding = self.runtime.branches_containing(self.path.clone(), sha.clone());
        self.spawn_tracked(
            copy::JOB_FINDING_CONTAINING_BRANCHES,
            finding,
            cx,
            move |view, outcome, cx| match outcome {
                Ok(branches) => {
                    let names: Vec<String> =
                        branches.into_iter().map(|branch| branch.name).collect();
                    let short = short_oid(&sha);
                    let summary = copy::containing_branches_summary(&short, names.len());
                    view.announce_list(copy::containing_branches_none(&short), summary, names, cx)
                }
                Err(error) => {
                    view.report_operation_error(copy::CONTAINING_BRANCHES_FAILED, &error, cx)
                }
            },
        );
    }

    fn check_ancestry_of_head(&mut self, sha: String, cx: &mut Context<Self>) {
        let checking = self.runtime.is_ancestor_of_head(self.path.clone(), sha.clone());
        self.spawn_tracked(copy::JOB_CHECKING_ANCESTRY, checking, cx, move |view, outcome, cx| {
            match outcome {
                Ok(is_ancestor) => {
                    view.announce(copy::ancestry_result(&short_oid(&sha), is_ancestor), cx)
                }
                Err(error) => view.report_operation_error(copy::ANCESTRY_FAILED, &error, cx),
            }
        });
    }

    fn list_commits_ahead_of_head(&mut self, sha: String, cx: &mut Context<Self>) {
        let listing = self.runtime.commits_ahead_of_head(self.path.clone(), sha.clone());
        self.spawn_tracked(
            copy::JOB_LISTING_COMMITS_AHEAD,
            listing,
            cx,
            move |view, outcome, cx| match outcome {
                Ok((commits, more)) => {
                    let lines: Vec<String> = commits
                        .into_iter()
                        .map(|commit| format!("{} {}", short_oid(&commit.sha), commit.summary))
                        .collect();
                    let short = short_oid(&sha);
                    let summary = copy::commits_ahead_summary(&short, lines.len(), more);
                    view.announce_list(copy::commits_ahead_none(&short), summary, lines, cx)
                }
                Err(error) => view.report_operation_error(copy::COMMITS_AHEAD_FAILED, &error, cx),
            },
        );
    }

    fn create_commit_patch(&mut self, sha: String, cx: &mut Context<Self>) {
        let creating = self.runtime.commit_patch(self.path.clone(), sha);
        self.spawn_tracked(
            copy::JOB_CREATING_PATCH,
            creating,
            cx,
            |view, outcome, cx| match outcome {
                Ok(patch) => {
                    cx.write_to_clipboard(ClipboardItem::new_string(patch));
                    view.announce(copy::PATCH_COPIED, cx);
                }
                Err(error) => view.report_operation_error(copy::PATCH_CREATE_FAILED, &error, cx),
            },
        );
    }

    fn apply_patch_file(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(copy::MENU_APPLY_PATCH.into()),
        });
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
        self.delete_each(
            copy::JOB_CONTEXT_DELETE,
            copy::DELETE_FAILED,
            names,
            deleting,
            |_, _, _| {},
            cx,
        );
    }

    fn delete_remote_branches(
        &mut self,
        requests: Vec<DeleteRemoteBranchRequest>,
        cx: &mut Context<Self>,
    ) {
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
        self.delete_each(
            copy::JOB_DELETING_REMOTE_BRANCH,
            copy::REMOTE_DELETE_FAILED,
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
                    messages.push_lines(
                        severity,
                        copy::remote_branch_deleted(&outcome.remote_name, &outcome.branch_name),
                        &lines,
                        cx,
                    )
                });
            },
            cx,
        );
    }

    fn delete_each<T: 'static>(
        &mut self,
        job: &'static str,
        failure: &'static str,
        names: Vec<String>,
        deleting: impl Future<Output = shared_errors::Result<Vec<shared_errors::Result<T>>>> + 'static,
        report: impl Fn(&mut Self, T, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) {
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
                            for (name, outcome) in names.iter().zip(settled) {
                                match outcome {
                                    Ok(outcome) => report(view, outcome, cx),
                                    Err(error) => view.report_operation_error(
                                        copy::batch_item_failed(failure, name),
                                        &error,
                                        cx,
                                    ),
                                }
                            }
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
        self.spawn_tracked(copy::JOB_OPENING_PULL_REQUEST, opening, cx, |view, outcome, cx| {
            match outcome {
                Ok(url) if is_browsable(&url) => cx.open_url(&url),
                Ok(_) => view.warn(copy::REVIEW_OPEN_FAILED, None, cx),
                Err(error) => view.report_operation_error(copy::REVIEW_OPEN_FAILED, &error, cx),
            }
        });
    }

    fn start_pull_request(
        &mut self,
        remote_ref_name: String,
        expected_oid: String,
        cx: &mut Context<Self>,
    ) {
        let starting =
            self.runtime.start_pull_request_url(self.path.clone(), remote_ref_name, expected_oid);
        self.spawn_tracked(copy::JOB_STARTING_PULL_REQUEST, starting, cx, |view, outcome, cx| {
            match outcome {
                Ok(url) if is_browsable(&url) => cx.open_url(&url),
                Ok(_) => view.warn(copy::PULL_REQUEST_START_FAILED, None, cx),
                Err(error) => {
                    view.report_operation_error(copy::PULL_REQUEST_START_FAILED, &error, cx)
                }
            }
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
                messages.update(cx, |messages, cx| {
                    messages.push_error(copy::WORKDIR_FILE_FAILED, &error, cx)
                });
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
            .new_path(index)
            .map(|path| ContextTarget::ReviewFile(path.to_owned()))
            .ok_or(copy::REFUSAL_TARGET_CHANGED);
        self.open_context_menu(target, position, cx);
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
            None => self.refuse_management(copy::REFUSAL_TARGET_CHANGED, cx),
        }
    }

    pub(super) fn open_context_menu(
        &mut self,
        target: Result<ContextTarget, &'static str>,
        position: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        match target {
            Ok(target) => {
                self.close_ref_menu(cx);
                self.toolbar_menu = None;
                self.context.open(target);
                self.context_position = position;
                self.context_focus_pending = true;
            }
            Err(refusal) => self.warn(refusal, None, cx),
        }
        cx.notify();
    }

    pub(super) fn context_action(&mut self, action: ContextAction, cx: &mut Context<Self>) {
        match action {
            ContextAction::Dismiss => self.context.close(),
            ContextAction::Move(step) => {
                let enabled = self.context_enabled();
                self.context.step_highlight(step, &enabled);
            }
            ContextAction::Cancel => self.context.cancel_prompt(),
            ContextAction::Activate(command) => {
                let head = self.context_head();
                match self.context.activate(command, head.as_ref()) {
                    Ok(Some(effect)) => self.apply_context_effect(effect, cx),
                    Ok(None) => self.context_focus_pending = self.context.awaiting_input(),
                    Err(refusal) => self.refuse_operation(refusal, cx),
                }
            }
            ContextAction::ChooseMainline(parent) => match self.context.choose_mainline(parent) {
                Ok(()) => self.context_focus_pending = self.context.awaiting_input(),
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
            ContextAction::Submit => match self.context.submit_prompt() {
                Ok(Some(effect)) => self.apply_context_effect(effect, cx),
                Ok(None) => self.context_focus_pending = self.context.awaiting_input(),
                Err(refusal) => self.refuse_operation(refusal, cx),
            },
        }
        cx.notify();
    }

    fn context_enabled(&self) -> Vec<bool> {
        match (self.context.target(), &self.state) {
            (Some(target), RepositoryState::Ready(data)) => enabled_flags(
                self.context.picker().map(|picker| picker.entry_count()),
                &context_items(target, data.head_branch()),
            ),
            _ => Vec::new(),
        }
    }

    pub(super) fn settle_context_focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let open = self.context.is_open();
        match (&self.context_return, open) {
            (ContextReturn::Idle, true) => {
                self.context_return = ContextReturn::Holding {
                    previous: window.focused(cx),
                    viewport: window.viewport_size(),
                };
            }
            (ContextReturn::Holding { viewport, .. }, true)
                if *viewport != window.viewport_size() =>
            {
                self.context.close();
            }
            (ContextReturn::Holding { .. }, false) => {
                if let ContextReturn::Holding { previous: Some(previous), .. } =
                    std::mem::take(&mut self.context_return)
                {
                    window.focus(&previous, cx);
                }
                self.surface_was_open = false;
            }
            _ => {}
        }
    }

    pub(super) fn dismiss_context_on_scroll(&mut self, cx: &mut Context<Self>) {
        if self.context.is_open() && !self.context.awaiting_input() {
            self.context.close();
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
            ContextEffect::Copy(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
            ContextEffect::OpenFile(index) => self.select_file(index, cx),
            ContextEffect::Rebase { upstream, head } => {
                if self.operations.rebase.is_none() {
                    self.close_panels();
                }
                self.spawn_rebase_build(upstream, head, cx)
            }
            ContextEffect::CreateBranchAt(sha) => {
                self.detail_intent(DetailIntent::Navigate(sha.clone()), cx);
                let selected = self.graph_selected.as_deref() == Some(sha.as_str());
                if selected || self.graph.display_index(&sha).is_none() {
                    self.open_branch_form_at(Some(sha), cx);
                }
            }
            ContextEffect::ShowContainingBranches(sha) => self.show_containing_branches(sha, cx),
            ContextEffect::CheckAncestryOfHead(sha) => self.check_ancestry_of_head(sha, cx),
            ContextEffect::ListCommitsAheadOfHead(sha) => self.list_commits_ahead_of_head(sha, cx),
            ContextEffect::SelectCommit(sha) => self.detail_intent(DetailIntent::Navigate(sha), cx),
            ContextEffect::DeleteLocalBranches(requests) => {
                self.delete_local_branches(requests, cx)
            }
            ContextEffect::DeleteRemoteBranches(requests) => {
                self.delete_remote_branches(requests, cx)
            }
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
            ContextEffect::StartPullRequest { remote_ref_name, expected_oid } => {
                self.start_pull_request(remote_ref_name, expected_oid, cx)
            }
            ContextEffect::Pin(reference) => self.pin_graph(reference, cx),
            ContextEffect::ToggleHiddenRef(name) => self.toggle_hidden_ref(&name, cx),
            ContextEffect::ToggleSoloRef(name) => self.toggle_solo_ref(&name, cx),
            ContextEffect::CreatePatch(sha) => self.create_commit_patch(sha, cx),
            ContextEffect::CompareWithHead(sha) => self.compare_commit_with_head(sha, cx),
            ContextEffect::PreviewStash(entry) => self.preview_stash(entry, cx),
            ContextEffect::CompareWithWorkdir(sha) => self.compare_commit_with_workdir(sha, cx),
            ContextEffect::CompareWorktree { path, target } => {
                self.compare_worktree_with_ref(path, target, cx)
            }
            ContextEffect::Run(kind) => self.command_action(CommandAction::Run(kind), cx),
            ContextEffect::SelectWorkingFile { path, group } => {
                match self.shown().index_of(&path, group) {
                    Some(index) => self.select_working(index, cx),
                    None => self.refuse_management(copy::REFUSAL_TARGET_CHANGED, cx),
                }
            }
            ContextEffect::OpenWorkingFile(path) => {
                self.open_working_file(path, WorkdirFileAction::Open, cx)
            }
            ContextEffect::RevealWorkingFile(path) => {
                self.open_working_file(path, WorkdirFileAction::Reveal, cx)
            }
            ContextEffect::PurgeFromHistory(path) => self.open_history_purge(Some(&path), cx),
            ContextEffect::Issue(target, action) => self.act_on_issue(&target, action, cx),
            ContextEffect::Surface(surface) => self.open_surface(surface, cx),
            ContextEffect::Management(action) => self.management_action(action, cx),
            ContextEffect::InspectWorktree(path) => {
                self.select_worktree(&path, cx);
            }
            ContextEffect::OpenWorktreeTab(index) => {
                self.management_action(ManagementAction::OpenWorktree(index), cx)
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
                    None => self.refuse_management(copy::REFUSAL_TARGET_CHANGED, cx),
                }
            }
            ContextEffect::IgnoreWorkingFile { path, group } => {
                match self.shown().index_of(&path, group) {
                    Some(index) => self.ignore_working(index, cx),
                    None => self.refuse_management(copy::REFUSAL_TARGET_CHANGED, cx),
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
        let items = context_items(target, data.head_branch());
        let enabled =
            enabled_flags(self.context.picker().map(|picker| picker.entry_count()), &items);
        self.context.seed_highlight(&enabled);
        let registry = cx.global::<ShortcutRegistry>();
        let items: Vec<(ContextItem, Option<SharedString>)> = items
            .into_iter()
            .map(|item| {
                let chord = item.command.shortcut_id().and_then(|id| registry.chord_label(id));
                (item, chord)
            })
            .collect();
        let multiline = self.context.multiline_prompt();
        if self.context_focus_pending {
            self.context_focus_pending = false;
            match (self.context.prompt(), self.searches.get(CONTEXT_PROMPT_ID)) {
                (Some(_), Some(search)) if !multiline => search.focus(window, cx),
                (Some(_), _) if multiline => {}
                _ => window.focus(&self.context_focus, cx),
            }
        }
        let handler = self.context_handler(cx);
        if let Some(confirmation) = self.context.confirmation() {
            return Some(confirmation_modal(&confirmation, &self.context_focus, &handler));
        }
        let label = self.context.prompt_label();
        let field = self.context.prompt().and_then(|_| {
            let label = label?;
            if !multiline {
                return Some(
                    self.search_field(CONTEXT_PROMPT_ID)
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
                .multiline(theme::COMPOSER_DESCRIPTION_MIN_HEIGHT_PX)
                .autofocus(true)
                .into_any_element(),
            )
        });
        match field {
            Some(field) if multiline => Some(reword_modal(label?, field, &handler)),
            field => Some(context_menu(
                &ContextMenuView {
                    items: &items,
                    picker: self.context.picker(),
                    position: self.context_position,
                    max_height: window.viewport_size().height
                        - px(theme::CONTEXT_MENU_VIEWPORT_MARGIN_PX * 2.0),
                    highlight: self.context.highlight(),
                    focus: &self.context_focus,
                },
                field,
                &handler,
            )),
        }
    }

    fn context_handler(&self, cx: &mut Context<Self>) -> ContextHandler {
        let entity = cx.entity();
        Rc::new(move |action: ContextAction, cx: &mut App| {
            entity.update(cx, |view, cx| view.context_action(action, cx))
        })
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
