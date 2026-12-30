use super::*;

fn cached_while_terminal_open<V: Render>(view: &Entity<V>, cache: bool) -> AnyElement {
    if cache {
        view.clone().cached(StyleRefinement::default().size_full()).into_any_element()
    } else {
        view.clone().into_any_element()
    }
}

impl Render for AppShell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let palette = theme::palette();
        self.observe_window(window, cx);
        if std::mem::take(&mut self.pending_feedback_capture_arm) {
            let feedback = self.feedback.clone();
            window.on_next_frame(move |_, cx| {
                feedback.update(cx, |feedback, cx| feedback.arm_capture(cx));
            });
        }
        window.set_rem_size(px(palette.rem_size_px));
        if window.focused(cx).is_none() {
            window.focus(&self.root_focus, cx);
        }
        self.follow_terminal_questions(window, cx);
        let trust_question = self.trust_question(window, cx);
        self.sync_footer_review(cx);
        self.sync_terminal_footer(cx);
        self.sync_terminal_sessions_tracker();
        let content: AnyElement =
            match (&self.navigation.page(), &self.settings, &self.agents, self.tabs.active()) {
                (ShellPage::Settings, Some(settings), _, _) => settings.clone().into_any_element(),
                (ShellPage::Agents, _, Some(agents), _) => agents.clone().into_any_element(),
                (ShellPage::PullRequests, _, _, _) => {
                    match self.dashboard.read(cx).pull_request_panel() {
                        Some(panel) => div()
                            .size_full()
                            .child(panel.clone().cached(StyleRefinement::default().size_full()))
                            .child(panel.read(cx).presence_layer())
                            .into_any_element(),
                        None => self.dashboard.clone().into_any_element(),
                    }
                }
                (ShellPage::Workspace, _, _, Some(open)) => match &open.body {
                    TabBody::Review { view, .. } => {
                        cached_while_terminal_open(view, self.terminal_panel_open())
                    }
                    TabBody::Repository { content: TabContent::Open(view), .. } => {
                        cached_while_terminal_open(view, self.terminal_panel_open())
                    }
                    TabBody::Repository { content: TabContent::Restoring, .. } => div()
                        .size_full()
                        .debug_selector(|| TAB_RESTORING_BODY_ID.to_owned())
                        .into_any_element(),
                    TabBody::Repository { path, content } => {
                        self.recovery_body(&open.label, path, content, cx)
                    }
                },
                _ => self.dashboard.clone().into_any_element(),
            };
        let agents_needing =
            self.agents.iter().map(|agents| agents.read(cx).needs_you_count()).sum();
        if self.focus_source && self.source_dialog.is_some() {
            window.focus(&self.source_focus, cx);
        }
        self.focus_source = false;
        if self.focus_settings
            && let Some(settings) = &self.settings
        {
            settings.update(cx, |view, cx| view.focus(window, cx));
            self.focus_settings = false;
        }
        if self.focus_agents
            && let Some(agents) = &self.agents
        {
            agents.update(cx, |view, cx| view.focus(window, cx));
            self.focus_agents = false;
        }
        let shell = cx.entity();
        let on_page: ActionHandler<ShellPage> =
            Rc::new(move |page, cx| shell.update(cx, |shell, cx| shell.select_page(page, cx)));
        let on_chrome: ActionHandler<ChromeAction> = {
            let shell = cx.entity();
            Rc::new(move |action, cx| shell.update(cx, |shell, cx| shell.chrome_action(action, cx)))
        };
        let remote = self.repository_runtime.as_ref().and_then(RepositoryRuntime::remote).cloned();
        let on_window: WindowControlHandler = Rc::new(perform_window_control);
        if let Some(drag) = self.tab_drag.as_mut().filter(|drag| drag.is_active()) {
            let (pointer_x, pointer_y) = self.tab_pointer;
            let scrolled = self.tab_scroll.scroll_toward_edge(pointer_x);
            drag.pointer_moved(pointer_x - self.tab_scroll.offset_x(), pointer_y);
            if scrolled {
                window.request_animation_frame();
            }
        }
        let on_press: TabPressHandler = {
            let shell = cx.entity();
            Rc::new(move |index: usize, event: &MouseDownEvent, _: &mut Window, cx: &mut App| {
                shell.update(cx, |shell, _| shell.begin_tab_drag(index, event))
            })
        };
        let repositories: Vec<RepositoryTab> = self
            .tabs
            .tabs()
            .iter()
            .enumerate()
            .map(|(index, open)| RepositoryTab {
                label: open.label.clone(),
                status: tab_status(open, remote.as_deref(), &self.remote_health, |_, _| {}),
                offset_px: match &self.tab_drag {
                    Some(drag) => drag.displacement_for(&index),
                    None => 0.0,
                },
                agents: match &self.tab_agents {
                    Some((path, running)) if open.path() == Some(path.as_path()) => *running,
                    _ => 0,
                },
            })
            .collect();
        let account_lines: Vec<(ProviderKind, String)> = match self.account_menu_open {
            true => self
                .dashboard
                .read(cx)
                .pull_request_panel()
                .map(|panel| panel.read(cx).account_lines())
                .into_iter()
                .flatten()
                .collect(),
            false => Vec::new(),
        };
        let covered_width_px = self
            .shown_repository_view()
            .map_or(0.0, |repository| repository.read(cx).right_controls_width_px());
        let lfs_consent = self.lfs_consent.as_mut().map(|question| question.render(window, cx));
        let footer = self.footer.read(cx);
        let modal = footer.shortcuts_filter().cloned().map(|filter| {
            let footer_entity = self.footer.clone();
            window_layer(
                backdrop()
                    .key_context(TEXT_FIELD_CONTEXT)
                    .track_focus(footer.shortcuts_focus())
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                        this.footer.update(cx, |footer, cx| footer.shortcuts_key(event, window, cx))
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, _, window, cx| {
                            this.footer
                                .update(cx, |footer, cx| footer.toggle_shortcuts(window, cx));
                            window.prevent_default();
                        }),
                    )
                    .child(
                        div()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(shortcuts_modal(
                                cx.global::<ShortcutRegistry>(),
                                footer.shortcuts_query(),
                                &filter,
                                window.viewport_size().height * theme::OVERLAY_MAX_HEIGHT_FRACTION,
                                move |_: &ClickEvent, window, cx| {
                                    footer_entity.update(cx, |footer, cx| {
                                        footer.toggle_shortcuts(window, cx)
                                    })
                                },
                            )),
                    ),
                0,
            )
        });
        let palette_overlay = self.palette_input.as_ref().map(|input| {
            let shell = cx.entity();
            let on_pick: PickHandler = Rc::new(move |target, window, cx| {
                shell.update(cx, |shell, cx| shell.run_target(target, window, cx))
            });
            window_layer(
                dismissable_overlay(
                    command_palette(
                        &self.palette,
                        input.state(),
                        window.viewport_size().height * theme::OVERLAY_MAX_HEIGHT_FRACTION,
                        &self.palette_scroll,
                        &on_pick,
                    ),
                    cx.listener(|this, _: &MouseDownEvent, window, cx| {
                        this.toggle_palette(window, cx)
                    }),
                )
                .key_context(TEXT_FIELD_TAB_OWNER_CONTEXT)
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    this.palette_key(event, window, cx)
                }))
                .capture_action(cx.listener(|this, _: &MoveUp, _, cx| {
                    this.step_palette(HighlightStep::Previous, cx);
                    cx.stop_propagation();
                }))
                .capture_action(cx.listener(|this, _: &MoveDown, _, cx| {
                    this.step_palette(HighlightStep::Next, cx);
                    cx.stop_propagation();
                })),
                0,
            )
        });
        let source_overlay = self.source_dialog.as_ref().map(|form| {
            let shell = cx.entity();
            let on_source: ActionHandler<SourceDialogAction> = Rc::new(move |action, cx| {
                shell.update(cx, |shell, cx| shell.source_action(action, cx))
            });
            window_layer(
                dismissable_overlay(
                    source_dialog(form, &on_source, &self.clone_target_focus, cx),
                    cx.listener(|this, _: &MouseDownEvent, _, cx| {
                        this.close_source_dialog();
                        cx.notify();
                    }),
                )
                .trap_focus(&self.source_focus)
                .on_escape(cx.listener(|this, _: &KeyDownEvent, _, cx| {
                    this.close_source_dialog();
                    cx.notify();
                })),
                0,
            )
        });
        let sign_in = self.settings.as_ref().map(|view| view.read(cx).sign_in_window());
        div()
            .relative()
            .key_context(APP_SHELL_CONTEXT)
            .track_focus(&self.root_focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == KEY_ESCAPE {
                    this.cancel_tab_drag(cx);
                    this.review_or(ReviewAction::SetVerdictMenu(false), cx, |_, _| {});
                    if this.close_chrome_menus() {
                        cx.notify();
                    }
                }
            }))
            .on_mouse_move(
                cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                    this.tab_pointer_moved(event, cx)
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.tab_drag_finished(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.tab_drag_finished(cx)),
            )
            .on_mouse_move(
                cx.listener(|this, event: &MouseMoveEvent, _, cx| this.terminal_drag_to(event, cx)),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| this.terminal_drag_end(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| this.terminal_drag_end(cx)),
            )
            .on_action(cx.listener(|this, action: &crate::atoms::OpenMarkdownLink, _, cx| {
                this.open_markdown_link(&action.0, cx)
            }))
            .on_action(cx.listener(|_, _: &FocusNext, window, cx| window.focus_next(cx)))
            .on_action(cx.listener(|_, _: &FocusPrev, window, cx| window.focus_prev(cx)))
            .on_action(cx.listener(|this, _: &OpenCommandPalette, window, cx| {
                this.toggle_palette(window, cx)
            }))
            .on_action(
                cx.listener(|this, _: &OpenShortcuts, window, cx| {
                    this.toggle_shortcuts(window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &RefreshRepositories, _, cx| {
                this.dashboard.update(cx, |dashboard, _| dashboard.user_refresh())
            }))
            .on_action(cx.listener(|this, _: &FocusSearch, window, cx| {
                this.review_or(ReviewAction::OpenCheckLogFind, cx, |this, cx| {
                    this.focus_page_search(window, cx)
                })
            }))
            .on_action(Self::shortcut_listener::<ToggleBlame>(RepositoryShortcut::ToggleBlame, cx))
            .on_action(Self::shortcut_listener::<FetchRepository>(
                RepositoryShortcut::Run(CommandKind::Fetch),
                cx,
            ))
            .on_action(Self::shortcut_listener::<PullRepository>(
                RepositoryShortcut::Run(CommandKind::Pull),
                cx,
            ))
            .on_action(Self::shortcut_listener::<PushRepository>(
                RepositoryShortcut::Run(CommandKind::Push),
                cx,
            ))
            .on_action(Self::shortcut_listener::<CommitStaged>(RepositoryShortcut::Commit, cx))
            .on_action(Self::shortcut_listener::<StageSelected>(RepositoryShortcut::Stage, cx))
            .on_action(Self::shortcut_listener::<UnstageSelected>(RepositoryShortcut::Unstage, cx))
            .on_action(Self::shortcut_listener::<MoveCommitUp>(
                RepositoryShortcut::MoveCommit(CommitMoveDirection::Newer),
                cx,
            ))
            .on_action(Self::shortcut_listener::<MoveCommitDown>(
                RepositoryShortcut::MoveCommit(CommitMoveDirection::Older),
                cx,
            ))
            .on_action(cx.listener(|this, _: &OpenSettings, _, cx| {
                this.run_action(PaletteAction::Settings, cx)
            }))
            .on_action(cx.listener(|this, _: &crate::messages::OpenSandboxingSettings, _, cx| {
                this.open_settings(SettingsDestination::Category(SettingCategory::Sandboxing), cx)
            }))
            .on_action(cx.listener(|this, _: &ShowRepository, _, cx| {
                this.run_action(PaletteAction::Repository, cx)
            }))
            .on_action(cx.listener(|this, _: &ShowPullRequests, _, cx| {
                this.select_page(ShellPage::PullRequests, cx)
            }))
            .on_action(
                cx.listener(|this, _: &ShowAgents, _, cx| this.select_page(ShellPage::Agents, cx)),
            )
            .on_action(Self::review_listener::<ReviewNextFile>(ReviewAction::NextFile, cx))
            .on_action(Self::review_listener::<ReviewPreviousFile>(ReviewAction::PreviousFile, cx))
            .on_action(Self::review_listener::<ReviewNextCommit>(ReviewAction::StepCommit(1), cx))
            .on_action(Self::review_listener::<ReviewPreviousCommit>(
                ReviewAction::StepCommit(-1),
                cx,
            ))
            .on_action(Self::review_listener::<ReviewAllChanges>(ReviewAction::ShowAllChanges, cx))
            .on_action(Self::review_listener::<ReviewNextPullRequest>(
                ReviewAction::ListNeighbour(1),
                cx,
            ))
            .on_action(Self::review_listener::<ReviewPreviousPullRequest>(
                ReviewAction::ListNeighbour(-1),
                cx,
            ))
            .on_action(Self::review_listener::<ReviewToggleTree>(ReviewAction::ToggleTree, cx))
            .on_action(Self::review_listener::<ReviewShowFiles>(
                ReviewAction::SetMode(ReviewMode::Files),
                cx,
            ))
            .on_action(Self::review_listener::<ReviewShowConstellation>(
                ReviewAction::SetMode(ReviewMode::Constellation),
                cx,
            ))
            .on_action(Self::review_listener::<ReviewNextStack>(
                ReviewAction::StackNeighbour(-1),
                cx,
            ))
            .on_action(Self::review_listener::<ReviewPreviousStack>(
                ReviewAction::StackNeighbour(1),
                cx,
            ))
            .on_action(Self::review_listener::<ReviewToggleNode>(ReviewAction::ToggleNode, cx))
            .on_action(Self::review_listener::<ReviewFit>(ReviewAction::Fit, cx))
            .on_action(Self::review_listener::<ReviewMarkRead>(ReviewAction::MarkRead, cx))
            .on_action(Self::review_listener::<ReviewApprove>(
                ReviewAction::OpenSubmit(ReviewVerdict::Approve),
                cx,
            ))
            .on_action(Self::review_listener::<ReviewRequestChanges>(
                ReviewAction::OpenSubmit(ReviewVerdict::RequestChanges),
                cx,
            ))
            .on_action(Self::review_listener::<ReviewComment>(
                ReviewAction::OpenConversationComment,
                cx,
            ))
            .on_action(Self::review_listener::<ReviewSubmit>(
                ReviewAction::SetVerdictMenu(true),
                cx,
            ))
            .on_action(Self::merge_listener::<ReviewMerge>(
                ReviewAction::Merge,
                MergeShortcutKind::Merge,
                cx,
            ))
            .on_action(Self::merge_listener::<ReviewAutoMerge>(
                ReviewAction::AutoMerge,
                MergeShortcutKind::AutoMerge,
                cx,
            ))
            .on_action(Self::review_listener::<ReviewNextCheckError>(
                ReviewAction::NextCheckLogError,
                cx,
            ))
            .on_action(Self::review_listener::<ReviewPreviousCheckError>(
                ReviewAction::PreviousCheckLogError,
                cx,
            ))
            .on_action(Self::review_listener::<ReviewToggleCheckWrap>(
                ReviewAction::ToggleCheckLogWrap,
                cx,
            ))
            .on_action(Self::review_listener::<ReviewNextThread>(
                ReviewAction::StepThread { forward: true },
                cx,
            ))
            .on_action(Self::review_listener::<ReviewPreviousThread>(
                ReviewAction::StepThread { forward: false },
                cx,
            ))
            .on_action(cx.listener(|this, _: &ReviewShortcutHelp, window, cx| {
                match this.shown_review() {
                    Some(_) => this.toggle_shortcuts(window, cx),
                    None => cx.propagate(),
                }
            }))
            .on_action(Self::review_or_repository_listener::<DiffPreviousHunk>(
                ReviewAction::DiffHunk { forward: false },
                RepositoryShortcut::DiffHunk { forward: false },
                cx,
            ))
            .on_action(Self::review_or_repository_listener::<DiffNextHunk>(
                ReviewAction::DiffHunk { forward: true },
                RepositoryShortcut::DiffHunk { forward: true },
                cx,
            ))
            .on_action(cx.listener(|this, _: &NewTab, _, cx| this.open_repository_picker(cx)))
            .on_action(cx.listener(|this, _: &CloseTab, _, cx| this.close_active_tab(cx)))
            .on_action(cx.listener(|this, _: &quit::QuitApplication, _, cx| this.quit_or_ask(cx)))
            .on_action(
                cx.listener(|this, _: &ToggleTerminal, window, cx| {
                    this.toggle_terminal(window, cx)
                }),
            )
            .on_action(cx.listener(|this, _: &ToggleTerminalPanel, window, cx| {
                this.toggle_terminal_panel(window, cx)
            }))
            .on_action(cx.listener(|this, _: &MoveTabLeft, _, cx| this.move_active_tab(-1, cx)))
            .on_action(cx.listener(|this, _: &MoveTabRight, _, cx| this.move_active_tab(1, cx)))
            .on_action(Self::zoom_listener::<ZoomIn>(ReviewAction::Zoom(1), InterfaceZoom::In, cx))
            .on_action(Self::zoom_listener::<ZoomOut>(
                ReviewAction::Zoom(-1),
                InterfaceZoom::Out,
                cx,
            ))
            .on_action(Self::zoom_listener::<ZoomReset>(
                ReviewAction::Fit,
                InterfaceZoom::Reset,
                cx,
            ))
            .flex()
            .flex_col()
            .size_full()
            .bg(rgb(theme::palette().background))
            .text_color(rgb(theme::palette().text))
            .text_size(px(palette.font_size_px))
            .child(tab_strip(
                TabStrip {
                    active_tab: self
                        .tabs
                        .active_index()
                        .filter(|_| self.navigation.page() == ShellPage::Workspace),
                    repositories,
                    scroll: Rc::clone(&self.tab_scroll),
                    maximized: window.is_maximized(),
                    decorations: window.window_decorations(),
                    can_go_back: self.history.can_go_back(),
                    can_go_forward: self.history.can_go_forward(),
                    tab_menu_open: self.tab_menu_open,
                    source_menu_open: self.source_menu_open,
                    opening: self.repository_opening(cx),
                    search_hint: cx
                        .global::<ShortcutRegistry>()
                        .chord_label(OPEN_COMMAND_PALETTE_ID),
                },
                &on_chrome,
                &on_window,
                &on_press,
            ))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_h_0()
                    .child(icon_rail(
                        self.navigation.page(),
                        !self.tabs.is_empty(),
                        self.account_menu_open,
                        &account_lines,
                        agents_needing,
                        &on_page,
                        &on_chrome,
                    ))
                    .child(
                        div()
                            .debug_selector(|| SHELL_STAGE_SELECTOR.to_owned())
                            .flex_1()
                            .min_w_0()
                            .p(px(theme::ISLAND_GAP_PX))
                            .child(content),
                    ),
            )
            .children(self.terminal_panel(window, cx))
            .child(
                div()
                    .absolute()
                    .bottom(px(theme::TOAST_BOTTOM_OFFSET_PX))
                    .right(px(theme::TOAST_RIGHT_OFFSET_PX + covered_width_px))
                    .child(self.messages.clone()),
            )
            .child(self.footer.clone())
            .children(modal)
            .children(self.dashboard.read(cx).consent())
            .children(palette_overlay)
            .children(source_overlay)
            .children(self.quit_question(cx))
            .children(trust_question)
            .children(self.forge_clone.clone())
            .children(self.spaces.clone())
            .children(self.updates.clone())
            .children(lfs_consent)
            .child(self.feedback.clone())
            .children(self.terminal_question(cx))
            .children(window_resize_edges(window))
            .children(sign_in)
    }
}
