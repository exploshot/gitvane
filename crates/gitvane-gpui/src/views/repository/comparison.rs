use super::*;
use crate::molecules::FocusTrap;
use crate::organisms::modal_around;
use crate::views::bind;

impl RepositoryView {
    pub(super) fn compare_selected(&mut self, cx: &mut Context<Self>) {
        if let Some((old, new)) = self.compare_order() {
            self.compare_commits(old, new, cx);
        }
    }

    pub(super) fn open_compare_form(&mut self, cx: &mut Context<Self>) {
        self.history_menu_open = false;
        self.compare_ref_menu = None;
        if self.compare_form.is_open() {
            self.compare_form.close();
        } else {
            self.compare_form.open();
            self.search_focus_pending = Some(COMPARE_OLD_INPUT_ID);
        }
        cx.notify();
    }

    pub(super) fn compare_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.compare_form.is_open() {
            return None;
        }
        let entity = cx.entity();
        let run: CompareRun = Self::view_action(&entity, Self::run_compare_form);
        let close: CompareRun = Self::view_action(&entity, Self::open_compare_form);
        let panel = compare_form_panel(
            self.compare_input(CompareField::Old, cx),
            self.compare_input(CompareField::New, cx),
            self.compare_input(CompareField::Path, cx),
            &self.compare_form,
            &run,
            &close,
        )
        .on_escape(cx.listener(|this, _: &KeyDownEvent, _, cx| this.open_compare_form(cx)));
        Some(modal_around(panel).focus(&self.form_focus.trap).show())
    }

    pub(super) fn run_compare_form(&mut self, cx: &mut Context<Self>) {
        let Some((old, new)) = self.compare_form.request() else {
            push_note(&self.messages, copy::COMPARE_NEEDS_REVISIONS, None, cx);
            return;
        };
        let path = self.compare_form.path_limit();
        self.compare_form.close();
        let subject = copy::compare_subject(&old, &new, path.as_deref());
        let basis = self.default_basis(&old, &new);
        self.open_compare(subject, old, new, path, basis, cx);
    }

    fn default_basis(&self, old: &str, new: &str) -> CompareBasis {
        let RepositoryState::Ready(data) = &self.state else {
            return CompareBasis::Direct;
        };
        let branch = |name: &str| {
            data.branches.iter().any(|branch| branch.name == name || branch.full_name == name)
        };
        match branch(old) || branch(new) {
            true => CompareBasis::SinceSplit,
            false => CompareBasis::Direct,
        }
    }

    pub(super) fn switch_compare_basis(&mut self, cx: &mut Context<Self>) {
        let (Some((old, new, path)), Some(basis)) =
            (self.compare_asked.clone(), self.compare_files.basis().and_then(CompareBasis::other))
        else {
            return;
        };
        let subject = self.compare_files.subject().to_owned();
        self.load_compare(subject, old, new, path, basis, cx);
        cx.notify();
    }

    pub(super) fn edit_compare_field(
        &mut self,
        field: CompareField,
        text: String,
        cx: &mut Context<Self>,
    ) {
        if !self.compare_form.edit(field, text) {
            let key = MessageKey {
                group: COMPARE_MESSAGE_GROUP.to_owned(),
                kind: MessageKind::CompareRevisionTooLong,
                code: None,
            };
            self.messages.update(cx, |messages, cx| {
                messages.push_keyed(key, copy::COMPARE_REVISION_TOO_LONG, None, cx)
            });
        }
        cx.notify();
    }

    pub(super) fn compare_input(&self, field: CompareField, cx: &mut Context<Self>) -> Div {
        let id = match field {
            CompareField::Old => COMPARE_OLD_INPUT_ID,
            CompareField::New => COMPARE_NEW_INPUT_ID,
            CompareField::Path => COMPARE_PATH_INPUT_ID,
        };
        let input =
            self.search_field(id).on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == KEY_ENTER {
                    this.run_compare_form(cx);
                } else if event.keystroke.key == KEY_ESCAPE {
                    this.compare_form.close();
                    cx.stop_propagation();
                    cx.notify();
                }
            }));
        let (picker, label) = match field {
            CompareField::Old => (COMPARE_OLD_REF_PICKER, copy::COMPARE_OLD_REF_TITLE),
            CompareField::New => (COMPARE_NEW_REF_PICKER, copy::COMPARE_NEW_REF_TITLE),
            CompareField::Path => return input,
        };
        #[derive(Clone)]
        enum Pick {
            Menu(bool),
            Reference(String),
        }
        let entity = cx.entity();
        let on_pick: ActionHandler<Pick> = Rc::new(move |action, cx| {
            entity.update(cx, |view, cx| {
                match action {
                    Pick::Menu(open) => view.compare_ref_menu = open.then_some(field),
                    Pick::Reference(reference) => {
                        view.edit_compare_field(field, reference, cx);
                        view.compare_ref_menu = None;
                    }
                }
                cx.notify();
            })
        });
        let open = self.compare_ref_menu == Some(field);
        let choices: Vec<_> = match &self.state {
            RepositoryState::Ready(data) if open => data
                .branches
                .iter()
                .filter(|branch| {
                    matches!(branch.kind, RefKind::LocalBranch | RefKind::RemoteBranch)
                })
                .map(|branch| branch.full_name.clone())
                .chain(
                    data.tags
                        .listed()
                        .into_iter()
                        .flatten()
                        .map(|tag| format!("{TAG_REF_PREFIX}{tag}")),
                )
                .map(|reference| (reference.clone(), Pick::Reference(reference)))
                .collect(),
            _ => Vec::new(),
        };
        layout::column(layout::COMPACT)
            .child(crate::molecules::select_row(
                picker,
                label,
                copy::COMPARE_PICK_REF,
                crate::molecules::SelectState { open, enabled: true },
                Pick::Menu,
                choices,
                &on_pick,
            ))
            .child(input)
    }

    pub(super) fn compare_with_head(&mut self, target: Option<String>, cx: &mut Context<Self>) {
        let head = self.working.head_sha().map(str::to_owned);
        match (head, target) {
            (Some(head), Some(target)) => self.compare_commits(head, target, cx),
            _ => push_note(&self.messages, copy::COMPARE_NEEDS_COMMIT, None, cx),
        }
    }

    pub(super) fn leave_stash(&mut self) {
        self.selected = None;
        self.clear_selection();
    }

    pub(super) fn clear_selection(&mut self) {
        self.supersede_reveal();
        self.context.dismiss();
        self.shown_stash = None;
        self.confirming_stash = None;
        self.graph_selected = None;
        self.graph_members.clear();
        self.detail_mut().reset();
        self.diff.reset();
        self.dependencies_mut(DiffSlot::History).clear();
    }

    pub(super) fn choose_commit(
        &mut self,
        sha: &str,
        parents: Vec<String>,
        gesture: SelectionGesture,
        cx: &mut Context<Self>,
    ) -> bool {
        self.dismiss_issue_card();
        let selected = self.select_commit(sha, parents, gesture, cx);
        if selected {
            self.open_diff(cx);
        }
        selected
    }

    pub(super) fn select_commit(
        &mut self,
        sha: &str,
        parents: Vec<String>,
        gesture: SelectionGesture,
        cx: &mut Context<Self>,
    ) -> bool {
        if !self.release_source(cx) {
            return false;
        }
        self.find.stop_awaiting();
        self.supersede_reveal();
        self.close_inspection();
        self.shown_stash = None;
        self.close_ref_menu(cx);
        self.card.dismiss();
        self.card.cursor = Some(sha.to_owned());
        match gesture {
            SelectionGesture::Replace => self.graph_members.replace(sha),
            SelectionGesture::Toggle => self.graph_members.toggle(sha),
            SelectionGesture::Range => {
                let range =
                    self.graph_members.anchor().and_then(|anchor| self.graph.range(anchor, sha));
                match range {
                    Some(shas) => self.graph_members.select_range(shas, sha),
                    None => self.graph_members.replace(sha),
                }
            }
        }
        self.graph_selected = self.graph_members.end().map(str::to_owned);
        let Some(end) = self.graph_selected.clone() else {
            self.clear_selection();
            cx.notify();
            return false;
        };
        match self.compare_order() {
            Some((old, new)) => self.load_short_compare(old, new, cx),
            None if end == sha => self.load_diff(sha, parents),
            None => {
                let end_parents = self.graph.detail(&end).map(|(node, _)| node.parents.clone());
                if let Some(end_parents) = end_parents {
                    self.load_diff(&end, end_parents);
                }
            }
        }
        self.load_detail(&end, cx);
        cx.notify();
        true
    }

    pub(super) fn compare_order(&self) -> Option<(String, String)> {
        let (anchor, end) = self.graph_members.compare_endpoints()?;
        let (anchor_index, end_index) = (self.graph.index_of(anchor)?, self.graph.index_of(end)?);
        let (old, new) = if anchor_index > end_index { (anchor, end) } else { (end, anchor) };
        Some((old.to_owned(), new.to_owned()))
    }

    pub fn show_changes(&mut self, target: ChangesTarget, cx: &mut Context<Self>) {
        self.show_subview(RepositorySubview::History, cx);
        match target {
            ChangesTarget::Worktree { path, start } => self.compare_worktree(path, start, cx),
            ChangesTarget::Commits { old, new } => self.compare_commits(old, new, cx),
        }
    }

    pub fn compare_commits(&mut self, old: String, new: String, cx: &mut Context<Self>) {
        let subject = copy::compare_subject(&short_oid(&old), &short_oid(&new), None);
        self.open_compare(subject, old, new, None, CompareBasis::Direct, cx);
    }

    fn open_compare(
        &mut self,
        subject: String,
        old: String,
        new: String,
        path: Option<String>,
        basis: CompareBasis,
        cx: &mut Context<Self>,
    ) {
        self.load_compare(subject, old, new, path, basis, cx);
        self.open_diff(cx);
        cx.notify();
    }

    fn load_short_compare(&mut self, old: String, new: String, cx: &mut Context<Self>) {
        let subject = copy::compare_subject(&short_oid(&old), &short_oid(&new), None);
        self.load_compare(subject, old, new, None, CompareBasis::Direct, cx);
    }

    fn load_compare(
        &mut self,
        subject: String,
        old: String,
        new: String,
        path: Option<String>,
        basis: CompareBasis,
        cx: &mut Context<Self>,
    ) {
        self.compare_asked = Some((old.clone(), new.clone(), path.clone()));
        self.dependencies_mut(DiffSlot::History).set_commit(&new, std::slice::from_ref(&old));
        self.compare_files_scroll.set_offset(gpui::point(px(0.0), px(0.0)));
        self.compare_file = None;
        let generation = self.compare_files.begin(&subject, path.is_some());
        self.diff.begin(&subject);
        self.shown_compare = Some(ShownCompare { subject, workdir: None });
        let loading = self.runtime.compare_files(self.path.clone(), old, new, path, basis);
        self.spawn_single_flight(
            LoadKind::Diff { review: false },
            copy::JOB_LOADING_DIFF,
            loading,
            cx,
            move |view, outcome, cx| view.apply_compare_files(generation, outcome, cx),
        );
    }

    fn apply_compare_files(
        &mut self,
        generation: u64,
        outcome: Result<RangeSummary>,
        cx: &mut Context<Self>,
    ) {
        let applied = self.compare_files.apply(generation, outcome);
        if let (Some(CompareBasis::SinceSplit), Some(DiffTarget::TreeToTree { old_sha, new_sha })) =
            (self.compare_files.basis(), self.compare_files.target().cloned())
        {
            self.dependencies_mut(DiffSlot::History)
                .set_commit(&new_sha, std::slice::from_ref(&old_sha));
        }
        match applied {
            Some(Ok(())) if self.compare_files.entries().is_empty() => {
                let generation = self.diff.generation();
                self.diff.apply(generation, Ok(Vec::<DiffFile>::new()));
            }
            Some(Ok(())) => {
                if let Some(error) = self.compare_files.take_ancestry_error() {
                    push_note(
                        &self.messages,
                        copy::COMPARE_ANCESTRY_FAILED,
                        Some(error.to_string()),
                        cx,
                    );
                }
                self.load_compare_stats(generation, cx);
                self.load_dependencies(DiffSlot::History, cx);
                self.select_compare_file(0, cx);
            }
            Some(Err(error)) => {
                self.diff.fail();
                push_note(&self.messages, copy::DIFF_LOAD_FAILED, Some(error.to_string()), cx);
            }
            None => {}
        }
        cx.notify();
    }

    fn load_compare_stats(&mut self, generation: u64, cx: &mut Context<Self>) {
        let Some(target) = self.compare_files.target().cloned() else {
            return;
        };
        let loading =
            self.runtime.diff_stats(self.path.clone(), target, self.compare_files.limited_paths());
        self.spawn_tracked(
            copy::JOB_LOADING_STATS.as_str(),
            loading,
            cx,
            move |view, outcome, cx| {
                if let Some(Err(error)) = view.compare_files.apply_stats(generation, outcome) {
                    push_note(
                        &view.messages,
                        copy::DETAIL_STATS_FAILED,
                        Some(error.to_string()),
                        cx,
                    );
                }
            },
        );
    }

    pub(super) fn range_files(&self) -> Option<&CompareFiles> {
        let files = &self.compare_files;
        (self.comparing() && files.target().is_some()).then_some(files)
    }

    pub(super) fn select_compare_file(&mut self, index: usize, cx: &mut Context<Self>) {
        let range =
            self.range_files().map(|range| (range.request(index), range.subject().to_owned()));
        if let Some((request, subject)) = range {
            let Some((target, file)) = request else {
                push_note(&self.messages, copy::DETAIL_FILE_NOT_IN_DIFF, None, cx);
                return;
            };
            self.compare_file = Some(index);
            let ignore_whitespace = self.diff.ignore_whitespace();
            let reading = DiffReading::new(self.path.clone(), |path| {
                self.runtime.file_diff(path, target, file, ignore_whitespace)
            });
            self.load_diff_with(&subject, reading, DiffSlot::History, cx);
            self.select_dependency_file();
            cx.notify();
            return;
        }
        let Some(entry) = self.diff.file_entries().get(index) else {
            push_note(&self.messages, copy::DETAIL_FILE_NOT_IN_DIFF, None, cx);
            return;
        };
        let path = entry.path.clone();
        self.compare_file = Some(index);
        self.show_loaded_file(&path, cx);
        self.select_dependency_file();
        cx.notify();
    }

    pub(super) fn compared_file(&self) -> Option<usize> {
        self.compare_file.or_else(|| self.diff.focused())
    }

    pub(super) fn diff_file_list(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let on_select: ActionHandler<usize> = bind(&cx.entity(), Self::select_compare_file);
        let entries = match self.range_files() {
            Some(range) => range.entries(),
            None => self.diff.file_entries(),
        };
        windowed_file_selector(
            COMPARE_FILES_ID,
            &self.compare_files_scroll,
            entries,
            self.compared_file(),
            compare_file_id,
            std::convert::identity,
            &on_select,
        )
    }
}
