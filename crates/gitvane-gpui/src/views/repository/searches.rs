use gpui::prelude::*;
use gpui::{Context, Div, Entity, SharedString, Window, div};
use gpui_component::input::InputState;

use super::{RepositoryView, switcher_spec};
use crate::atoms::{SearchInput, input_field};
use crate::copy;
use crate::element_ids::{
    COMPARE_NEW_INPUT_ID, COMPARE_OLD_INPUT_ID, COMPARE_PATH_INPUT_ID, CONTEXT_PROMPT_ID,
    DEPENDENCIES_REF_FILTER_ID, DEPENDENCIES_SEARCH_ID, GRAPH_FIND_ID, INSIGHTS_FROM_ID,
    INSIGHTS_THROUGH_ID, ISSUES_INPUT_ID, ISSUES_PREFIX_INPUT_ID, JIRA_PR_TITLE_INPUT_ID,
    JIRA_PR_URL_INPUT_ID, REPO_PR_FACET_FILTER_ID, REPO_PR_SEARCH_ID, SIDEBAR_FILTER_ID,
    STACK_INPUT_ID, SWITCHER_SEARCH_ID, WORKING_FILTER_ID,
};
use crate::model::{CompareField, FindScope};

type Read = for<'a> fn(&'a RepositoryView) -> &'a str;
type Write = fn(&mut RepositoryView, String, &mut Window, &mut Context<RepositoryView>);

pub(super) struct SearchSpec {
    id: &'static str,
    placeholder: Option<&'static str>,
    read: Read,
    write: Write,
}

pub(super) const SEARCHES: [SearchSpec; 20] = [
    SearchSpec {
        id: crate::element_ids::TRIAGE_INPUT_ID,
        placeholder: None,
        read: |view| &view.triage.input,
        write: |view, text, _, cx| {
            view.triage.edit(text);
            cx.notify();
        },
    },
    SearchSpec {
        id: COMPARE_OLD_INPUT_ID,
        placeholder: Some(copy::COMPARE_OLD_PLACEHOLDER),
        read: |view| view.compare_form.text(CompareField::Old),
        write: |view, text, _, cx| view.edit_compare_field(CompareField::Old, text, cx),
    },
    SearchSpec {
        id: COMPARE_PATH_INPUT_ID,
        placeholder: Some(copy::COMPARE_PATH_PLACEHOLDER),
        read: |view| view.compare_form.text(CompareField::Path),
        write: |view, text, _, cx| view.edit_compare_field(CompareField::Path, text, cx),
    },
    SearchSpec {
        id: COMPARE_NEW_INPUT_ID,
        placeholder: Some(copy::COMPARE_NEW_PLACEHOLDER),
        read: |view| view.compare_form.text(CompareField::New),
        write: |view, text, _, cx| view.edit_compare_field(CompareField::New, text, cx),
    },
    SearchSpec {
        id: SIDEBAR_FILTER_ID,
        placeholder: Some(copy::SIDEBAR_FILTER_PLACEHOLDER),
        read: |view| &view.filter,
        write: |view, text, _, cx| {
            view.filter = text;
            view.run_branch_contains(cx);
            cx.notify();
        },
    },
    SearchSpec {
        id: GRAPH_FIND_ID,
        placeholder: Some(copy::HISTORY_FIND_PLACEHOLDER),
        read: |view| view.find.query(),
        write: |view, text, _, cx| {
            view.find.set_query(text);
            match view.code_search.scope() {
                FindScope::Commits => view.step_find(true, cx),
                FindScope::Files => view.edit_file_search(cx),
                FindScope::History | FindScope::Filtered => {
                    view.stop_file_search(cx);
                    view.code_search.clear();
                    cx.notify();
                }
            }
        },
    },
    SearchSpec {
        id: SWITCHER_SEARCH_ID,
        placeholder: None,
        read: |view| view.switcher_search.query(),
        write: |view, text, _, cx| {
            view.switcher_search.set_query(text);
            cx.notify();
        },
    },
    SearchSpec {
        id: WORKING_FILTER_ID,
        placeholder: Some(copy::WORKING_FILTER_PLACEHOLDER),
        read: |view| view.shown().filter(),
        write: |view, text, _, cx| {
            view.shown_mut().set_filter(text);
            cx.notify();
        },
    },
    SearchSpec {
        id: INSIGHTS_FROM_ID,
        placeholder: Some(copy::INSIGHTS_FROM_PLACEHOLDER),
        read: |view| view.insights.from_draft(),
        write: |view, text, _, cx| {
            view.insights.set_from_draft(text);
            view.insights_draft_edited(cx);
        },
    },
    SearchSpec {
        id: INSIGHTS_THROUGH_ID,
        placeholder: Some(copy::INSIGHTS_THROUGH_PLACEHOLDER),
        read: |view| view.insights.through_draft(),
        write: |view, text, _, cx| {
            view.insights.set_through_draft(text);
            view.insights_draft_edited(cx);
        },
    },
    SearchSpec {
        id: ISSUES_PREFIX_INPUT_ID,
        placeholder: Some(copy::ISSUES_PREFIX_PLACEHOLDER),
        read: |view| view.issues.prefix(),
        write: |view, text, _, cx| {
            view.issues.set_prefix(text);
            cx.notify();
        },
    },
    SearchSpec {
        id: ISSUES_INPUT_ID,
        placeholder: Some(copy::ISSUES_PLACEHOLDER),
        read: |view| view.issues.draft(),
        write: |view, text, _, cx| {
            view.issues.set_draft(text);
            cx.notify();
        },
    },
    SearchSpec {
        id: JIRA_PR_URL_INPUT_ID,
        placeholder: Some(copy::JIRA_PR_URL_PLACEHOLDER),
        read: |view| view.issues.pull_request_url(),
        write: |view, text, _, cx| {
            view.issues.set_pull_request_url(text);
            cx.notify();
        },
    },
    SearchSpec {
        id: JIRA_PR_TITLE_INPUT_ID,
        placeholder: Some(copy::JIRA_PR_TITLE_PLACEHOLDER),
        read: |view| view.issues.pull_request_title(),
        write: |view, text, _, cx| {
            view.issues.set_pull_request_title(text);
            cx.notify();
        },
    },
    SearchSpec {
        id: STACK_INPUT_ID,
        placeholder: Some(copy::STACK_NAME_PLACEHOLDER),
        read: |view| view.stack.name_draft(),
        write: |view, text, _, cx| {
            view.stack.set_name_draft(text);
            cx.notify();
        },
    },
    SearchSpec {
        id: DEPENDENCIES_SEARCH_ID,
        placeholder: Some(copy::DEPENDENCY_SEARCH_PLACEHOLDER),
        read: |view| view.history_deps().query(),
        write: |view, text, _, cx| {
            view.edit_filters(|model| model.set_query(text), cx);
            cx.notify();
        },
    },
    SearchSpec {
        id: DEPENDENCIES_REF_FILTER_ID,
        placeholder: Some(copy::DEPENDENCY_REF_FILTER_PLACEHOLDER),
        read: |view| view.history_deps().ref_filter(),
        write: |view, text, _, cx| {
            view.history_deps_mut().set_ref_filter(text);
            cx.notify();
        },
    },
    SearchSpec {
        id: REPO_PR_SEARCH_ID,
        placeholder: Some(copy::REPO_PR_SEARCH_PLACEHOLDER),
        read: |view| &view.repository_pull_requests.filter().query,
        write: |view, text, _, cx| {
            let cursor = view.searches.get(REPO_PR_SEARCH_ID).map(|search| search.cursor(cx));
            view.repository_pull_requests.edit_query(text, cursor);
            view.pr_suggestions_scroll.scroll_to_item(0);
            view.debounce_repository_pull_request_search(cx);
            cx.notify();
        },
    },
    SearchSpec {
        id: REPO_PR_FACET_FILTER_ID,
        placeholder: Some(copy::REPO_PR_FACET_FILTER_PLACEHOLDER),
        read: |view| view.repository_pull_requests.facet_filter(),
        write: |view, text, _, cx| {
            view.repository_pull_requests.edit_facet_filter(text);
            cx.notify();
        },
    },
    SearchSpec {
        id: CONTEXT_PROMPT_ID,
        placeholder: None,
        read: |view| view.context.prompt_text(),
        write: |view, text, _, cx| {
            view.context.set_prompt_text(text);
            cx.notify();
        },
    },
];

impl RepositoryView {
    pub(super) fn sync_searches(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.triage.focus_pending {
            self.triage.focus_pending = false;
            window.focus(&self.issues_list_focus, cx);
        }
        if self.searches.is_empty() {
            for spec in &SEARCHES {
                let placeholder: SharedString = match spec.placeholder {
                    Some(text) => text.into(),
                    None => SharedString::default(),
                };
                self.searches
                    .insert(spec.id, SearchInput::new(placeholder, window, cx, spec.write));
            }
            self.follow_query_caret(cx);
            cx.defer_in(window, |this, _, cx| this.push_history_sidebar(cx));
        }
        for spec in &SEARCHES {
            if let Some(search) = self.searches.get(spec.id) {
                search.sync((spec.read)(self), window, cx);
            }
        }
        if let (Some(caret), Some(search)) = (
            self.repository_pull_requests.take_caret_request(),
            self.searches.get(REPO_PR_SEARCH_ID),
        ) {
            search.place_caret(caret, cx);
        }
        let switcher_placeholder = self.switcher_menu.map(|menu| switcher_spec(menu).placeholder);
        self.retitle_search(SWITCHER_SEARCH_ID, switcher_placeholder, window, cx);
        self.retitle_search(CONTEXT_PROMPT_ID, self.context.prompt_label(), window, cx);
        let find_placeholder = match self.code_search.scope() {
            FindScope::Commits => copy::HISTORY_FIND_PLACEHOLDER,
            FindScope::Files => copy::CODE_SEARCH_FILES_PLACEHOLDER,
            FindScope::History => copy::CODE_SEARCH_PLACEHOLDER,
            FindScope::Filtered => copy::FILTER_SEARCH_PLACEHOLDER,
        };
        self.retitle_search(GRAPH_FIND_ID, Some(find_placeholder), window, cx);
        if let Some(search) = self.search_focus_pending.take().and_then(|id| self.searches.get(id))
        {
            search.focus(window, cx);
        }
        if self.repository_pull_requests.suggestions_open()
            && !self.pull_request_search_focused(window, cx)
        {
            self.repository_pull_requests.close_suggestions();
        }
    }

    fn follow_query_caret(&self, cx: &mut Context<Self>) {
        if let Some(search) = self.searches.get(REPO_PR_SEARCH_ID) {
            cx.observe(search.state(), |this, state, cx| {
                let state = state.read(cx);
                let (query, cursor) = (state.text().to_string(), state.selected_range().end);
                if this.repository_pull_requests.move_caret(&query, cursor) {
                    this.pr_suggestions_scroll.scroll_to_item(0);
                    cx.notify();
                }
            })
            .detach();
        }
    }

    fn retitle_search(
        &self,
        id: &'static str,
        placeholder: Option<&'static str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let (Some(search), Some(placeholder)) = (self.searches.get(id), placeholder) {
            search.set_placeholder(placeholder, window, cx);
        }
    }

    pub(super) fn search_field_with(
        &self,
        id: &'static str,
        build: impl FnOnce(&Entity<InputState>) -> Div,
    ) -> Div {
        match self.searches.get(id) {
            Some(search) => build(search.state()).debug_selector(move || id.to_owned()),
            None => div(),
        }
    }

    pub(super) fn search_field(&self, id: &'static str) -> Div {
        self.search_field_with(id, input_field)
    }

    pub(super) fn focus_search(&mut self, id: &'static str, cx: &mut Context<Self>) {
        self.search_focus_pending = Some(id);
        cx.notify();
    }
}
