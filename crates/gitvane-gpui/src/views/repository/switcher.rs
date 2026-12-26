use super::*;
use crate::element_ids::DEPENDENCIES_REF_FILTER_ID;
use crate::model::DependencyAction;
use gpui::Focusable;

impl RepositoryView {
    fn toggle_switcher(&mut self, menu: SwitcherMenu, cx: &mut Context<Self>) {
        self.toolbar_menu = None;
        self.views_menu_open = false;
        self.management.close_branch_form();
        self.switcher_search.clear();
        self.switcher_menu = (self.switcher_menu != Some(menu)).then_some(menu);
        self.search_focus_pending = self.switcher_menu.map(|_| SWITCHER_SEARCH_ID);
        cx.notify();
    }

    pub(super) fn switcher_open(&self, menu: SwitcherMenu) -> bool {
        self.switcher_menu == Some(menu)
    }

    pub(super) fn dismiss_switcher(&mut self, cx: &mut Context<Self>) {
        self.switcher_menu = None;
        cx.notify();
    }

    pub(super) fn switcher_trigger(
        &self,
        (menu, enabled): (SwitcherMenu, bool),
        switcher: Switcher,
        panel: Option<SwitcherPanel>,
        align: DropdownAlign,
        width_px: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let focus = self.toolbar_focus.handle(&switcher.id, cx);
        let toggle =
            move |this: &mut Self, _: &ClickEvent, _: &mut Window, cx: &mut Context<Self>| {
                this.toggle_switcher(menu, cx)
            };
        let on_click = press_if(enabled, cx.listener(toggle));
        let open = panel.is_some();
        let opener = cx.listener(toggle);
        let id = switcher.id.clone();
        let button = switcher_button(switcher, &focus, on_click)
            .when(enabled, |button| open_on_arrows(button, open, opener));
        switcher_dropdown(
            id,
            button,
            panel,
            align,
            width_px,
            cx.listener(|this, _, _, cx| this.dismiss_switcher(cx)),
        )
    }

    fn switcher_click(
        cx: &mut Context<Self>,
        pick: impl Fn(&mut Self, &mut Context<Self>) + 'static,
    ) -> ClickHandler {
        Box::new(cx.listener(move |this, _: &ClickEvent, _, cx| {
            this.switcher_menu = None;
            pick(this, cx);
            cx.notify();
        }))
    }

    fn footer_row(id: &'static str, label: &'static str, on_click: ClickHandler) -> AnyElement {
        div()
            .debug_selector(|| id.to_owned())
            .child(menu_row(id, label, false, Some(on_click)))
            .into_any_element()
    }

    fn switcher_footer(&self, menu: SwitcherMenu, cx: &mut Context<Self>) -> Vec<AnyElement> {
        match menu {
            SwitcherMenu::Repository => [(!self.history_cut.is_empty()).then(|| {
                Self::footer_row(
                    REPOSITORY_UNSHALLOW_ID,
                    copy::COMMAND_UNSHALLOW,
                    Self::switcher_click(cx, |view, cx| {
                        view.command_action(CommandAction::Unshallow, cx)
                    }),
                )
            })]
            .into_iter()
            .flatten()
            .chain([
                Self::footer_row(
                    REPOSITORY_OPEN_ID,
                    copy::OPEN_REPOSITORY,
                    Self::switcher_click(cx, |_, cx| cx.emit(RepositoryEvent::PickRepository)),
                ),
                Self::footer_row(
                    REPOSITORY_DASHBOARD_ID,
                    copy::TAB_DASHBOARD,
                    Self::switcher_click(cx, |_, cx| cx.emit(RepositoryEvent::Closed)),
                ),
            ])
            .collect(),
            SwitcherMenu::Branch => {
                let note = if self.ref_mutations > 0 {
                    copy::BRANCH_SWITCHER_SWITCHING
                } else {
                    copy::BRANCH_SWITCHER_HINT
                };
                vec![div().px_3().py_1().child(muted_text(note)).into_any_element()]
            }
            SwitcherMenu::Remotes => Vec::new(),
        }
    }

    pub(super) fn switcher_panel(
        &self,
        menu: SwitcherMenu,
        cx: &mut Context<Self>,
    ) -> SwitcherPanel {
        let spec = switcher_spec(menu);
        let entries = self.switcher_entries(menu);
        let active = self.switcher_search.active(entries.len());
        let rows = entries
            .into_iter()
            .enumerate()
            .map(|(index, entry)| {
                let SwitcherEntry { glyph, title, detail, tooltip, meta, pick } = entry;
                choice_row(SwitcherChoice {
                    id: switcher_item_id(&spec.trigger.into(), index),
                    leading: Some(
                        icon_sized(glyph, IconSize::Branch, theme::palette().text_muted)
                            .into_any_element(),
                    ),
                    title,
                    detail,
                    tooltip,
                    meta: meta.map(SharedString::from),
                    highlighted: active == Some(index),
                    on_click: Self::switcher_click(cx, move |this, cx| this.choose(&pick, cx)),
                })
            })
            .collect();
        let search = self.search_field(SWITCHER_SEARCH_ID).into_any_element();
        SwitcherPanel {
            title: Some(spec.title),
            search: Some(search),
            rows,
            highlighted: active,
            empty: spec.empty,
            footer: self.switcher_footer(menu, cx),
        }
    }

    fn switcher_entries(&self, menu: SwitcherMenu) -> Vec<SwitcherEntry> {
        let term = self.switcher_search.query().trim().to_lowercase();
        match (menu, &self.state) {
            (SwitcherMenu::Repository, _) => self.repository_entries(&term),
            (SwitcherMenu::Branch, RepositoryState::Ready(_)) => self.branch_entries(&term),
            (SwitcherMenu::Remotes, RepositoryState::Ready(data)) => data
                .remotes
                .iter()
                .filter(|remote| term_matches(&term, &[remote.name.as_str()]))
                .map(|remote| SwitcherEntry {
                    glyph: IconName::Server,
                    title: remote.name.clone().into(),
                    detail: None,
                    tooltip: remote.name.clone().into(),
                    meta: None,
                    pick: SwitcherPick::Remote,
                })
                .collect(),
            _ => Vec::new(),
        }
    }

    fn repository_entries(&self, term: &str) -> Vec<SwitcherEntry> {
        let current = self.path.to_string_lossy();
        self.recents
            .iter()
            .filter(|row| {
                term_matches(
                    term,
                    &[row.title.as_str(), row.display_path.as_str(), row.path.as_str()],
                )
            })
            .map(|row| SwitcherEntry {
                glyph: IconName::Folder,
                title: row.title.clone().into(),
                detail: Some(row.display_path.clone().into()),
                tooltip: copy::repository_switcher_tooltip(&row.title, &row.display_path).into(),
                meta: (row.path == current).then_some(copy::GRAPH_REF_MENU_CURRENT),
                pick: SwitcherPick::Repository(row.path.clone()),
            })
            .collect()
    }

    fn branch_entries(&self, term: &str) -> Vec<SwitcherEntry> {
        let mut local: Vec<_> = self
            .graph
            .refs()
            .filter(|entry| entry.kind == RefRowKind::LocalBranch)
            .filter(|entry| term_matches(term, &[entry.name.as_str()]))
            .cloned()
            .collect();
        local.sort_by(|a, b| b.current().cmp(&a.current()).then_with(|| a.name.cmp(&b.name)));
        local
            .into_iter()
            .map(|entry| {
                let occupied = entry.worktree.clone().filter(|_| !entry.current());
                let meta = match entry.action {
                    _ if entry.current() => Some(copy::GRAPH_REF_MENU_CURRENT),
                    GraphRefAction::Switch => Some(copy::SWITCHER_CHECKOUT),
                    GraphRefAction::OpenWorktree => Some(copy::GRAPH_REF_MENU_OPEN_WORKTREE),
                    GraphRefAction::None => None,
                };
                let (glyph, tooltip): (IconName, SharedString) = match &occupied {
                    Some(path) => (
                        IconName::FolderTree,
                        copy::worktree_choice_tooltip(&entry.name, path).into(),
                    ),
                    None => (IconName::GitBranch, entry.name.clone().into()),
                };
                SwitcherEntry {
                    glyph,
                    title: entry.name.clone().into(),
                    detail: occupied.map(SharedString::from),
                    tooltip,
                    meta,
                    pick: SwitcherPick::Branch(entry),
                }
            })
            .collect()
    }

    pub(super) fn choose(&mut self, pick: &SwitcherPick, cx: &mut Context<Self>) {
        match pick {
            SwitcherPick::Repository(path) if *path != self.path.to_string_lossy() => {
                cx.emit(RepositoryEvent::OpenRecent(path.clone()))
            }
            SwitcherPick::Repository(_) => {}
            SwitcherPick::Branch(entry) => self.switch_from_switcher(entry, cx),
            SwitcherPick::Remote => self.settings_action(
                RepositorySettingsAction::Select(RepositorySettingsTab::General),
                cx,
            ),
        }
    }

    pub(super) fn key_context(&self, window: &Window, cx: &App) -> KeyContext {
        let mut context = KeyContext::default();
        context.add(REPOSITORY_CONTEXT);
        if self.switcher_menu.is_some() {
            context.add(TEXT_FIELD_CONTEXT);
        }
        if self.switcher_menu.is_some() || self.pull_request_search_focused(window, cx) {
            context.add(TAB_OWNER_CONTEXT);
        }
        context
    }

    pub(super) fn switcher_key(
        &mut self,
        keystroke: &Keystroke,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(menu) = self.switcher_menu else {
            return keystroke.key == KEY_ENTER && self.pick_highlighted_ref(window, cx);
        };
        match keystroke.key.as_str() {
            KEY_ENTER => self.switcher_enter(menu, cx),
            KEY_TAB => {}
            _ => return false,
        }
        cx.notify();
        true
    }

    fn pick_highlighted_ref(&mut self, window: &Window, cx: &mut Context<Self>) -> bool {
        let typing = self
            .searches
            .get(DEPENDENCIES_REF_FILTER_ID)
            .is_some_and(|search| search.state().focus_handle(cx).is_focused(window));
        let picked = self.history_deps_mut().highlighted_ref().filter(|_| typing);
        picked
            .iter()
            .for_each(|index| self.dependency_action(DependencyAction::PickRef(*index), cx));
        picked.is_some()
    }

    pub(super) fn step_list(
        &mut self,
        step: HighlightStep,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(menu) = self.switcher_menu {
            let count = self.switcher_entries(menu).len();
            self.switcher_search.step(step, count);
        } else if !(self.ref_focus.contains_focused(window, cx)
            && self.history_deps_mut().step_ref(step)
            || matches!(step, HighlightStep::Next | HighlightStep::Previous)
                && self.step_worktree(step, cx))
        {
            return;
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn switcher_enter(&mut self, menu: SwitcherMenu, cx: &mut Context<Self>) {
        if menu == SwitcherMenu::Branch && self.ref_actions_pending() {
            return;
        }
        let entries = self.switcher_entries(menu);
        let Some(entry) = self
            .switcher_search
            .active(entries.len())
            .and_then(|index| entries.into_iter().nth(index))
        else {
            return;
        };
        self.switcher_menu = None;
        self.choose(&entry.pick, cx);
    }

    pub(super) fn remotes_switcher(&self, compact: bool, cx: &mut Context<Self>) -> AnyElement {
        let count = match &self.state {
            RepositoryState::Ready(data) => Some(data.remotes.len()),
            _ => None,
        };
        let label = count.filter(|_| !compact).map(copy::remotes_count_label);
        let panel = self
            .switcher_open(SwitcherMenu::Remotes)
            .then(|| self.switcher_panel(SwitcherMenu::Remotes, cx));
        let id: SharedString = REMOTES_SWITCHER_ID.into();
        self.switcher_trigger(
            (SwitcherMenu::Remotes, count.is_some()),
            Switcher {
                id,
                glyph: Some(IconName::Server),
                label: label.map(SharedString::from),
                tooltip: copy::REMOTES_SWITCHER_TOOLTIP.into(),
                accent: false,
                badge: None,
            },
            panel,
            DropdownAlign::End,
            theme::TOOLBAR_MENU_WIDTH_PX,
            cx,
        )
        .into_any_element()
    }
}
