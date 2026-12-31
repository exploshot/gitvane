use crate::symbols;
use shared_errors::{Error, Result};
use shared_types::pr_query::{PrQuery, repository_matches_pattern};
use shared_types::saved_pr_view_ipc::{SavedPrViewDto, SavedPrViewInput};

use super::invalid;
use super::pr_list_query::PrListQuery;
use super::pr_qualifiers::render;
use super::repository_pull_requests::{LinkedView, PullRequestStateFilter, count_text};
use super::saved_pull_requests::{SAVED_NAME_MAX_CHARS, checked_name};
use crate::copy;
use crate::messages::escape_control;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountViews {
    pub account_id: String,
    pub views: Vec<SavedPrViewDto>,
    pub last_sort_order: Option<i32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ViewScope {
    KeepSegment,
    Set(PullRequestStateFilter),
}

impl ViewScope {
    pub fn segment(self, active: PullRequestStateFilter) -> PullRequestStateFilter {
        match self {
            Self::KeepSegment => active,
            Self::Set(state) => state,
        }
    }
}

struct BuiltInView {
    name: ::texts::Text,
    query: &'static str,
    scope: ViewScope,
    counts_teams: bool,
}

const OPEN_SCOPE: ViewScope = ViewScope::Set(PullRequestStateFilter::Open);

const fn open_view(name: ::texts::Text, query: &'static str, counts_teams: bool) -> BuiltInView {
    BuiltInView { name, query, scope: OPEN_SCOPE, counts_teams }
}

const BUILT_IN_VIEWS: [BuiltInView; 6] = [
    open_view(copy::PR_VIEW_REVIEW_REQUESTED_NAME, copy::PR_VIEW_REVIEW_REQUESTED_QUERY, true),
    open_view(copy::PR_VIEW_MY_TEAMS_NAME, copy::PR_VIEW_MY_TEAMS_QUERY, true),
    open_view(copy::PR_VIEW_MINE_NAME, copy::PR_VIEW_MINE_QUERY, false),
    open_view(copy::PR_VIEW_DRAFTS_NAME, symbols::PR_VIEW_DRAFTS_QUERY, false),
    open_view(copy::PR_VIEW_FAILING_CI_NAME, symbols::PR_VIEW_FAILING_CI_QUERY, false),
    BuiltInView {
        name: copy::PR_VIEW_ALL_NAME,
        query: symbols::PR_VIEW_ALL_QUERY,
        scope: ViewScope::KeepSegment,
        counts_teams: false,
    },
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewChipView {
    pub id: Option<String>,
    pub name: String,
    pub query: String,
    pub count: Option<String>,
    pub active: bool,
    pub scope: ViewScope,
    pub teams_unknown: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CustomView {
    id: String,
    name: String,
    query: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PrSavedViews {
    account_id: Option<String>,
    custom: Vec<CustomView>,
    last_sort_order: Option<i32>,
    counts: Vec<Option<String>>,
    naming: Option<String>,
}

impl PrSavedViews {
    pub fn naming(&self) -> Option<&str> {
        self.naming.as_deref()
    }

    pub fn edit_name(&mut self, text: String) {
        if self.naming.is_some() {
            self.naming = Some(text.chars().take(SAVED_NAME_MAX_CHARS).collect());
        }
    }

    pub fn cancel_naming(&mut self) {
        self.naming = None;
    }

    pub fn account(&self) -> Result<String> {
        self.account_id.clone().ok_or_else(|| invalid(copy::SAVED_NO_ACCOUNT_FOR_SAVE.as_str()))
    }

    pub fn begin_naming(&mut self, query: &PrListQuery) -> Result<()> {
        self.account()?;
        query.to_pr_query()?;
        self.naming = Some(String::new());
        Ok(())
    }

    pub fn prepare_save(&self, query: &PrListQuery) -> Result<(String, SavedPrViewInput)> {
        let account_id = self.account()?;
        let draft =
            self.naming.as_deref().ok_or_else(|| invalid(copy::SAVED_NAME_REQUIRED.as_str()))?;
        let name = checked_name(draft)?;
        let filter = query.to_pr_query()?;
        let sort_order = match self.last_sort_order {
            Some(last) => {
                last.checked_add(1).ok_or_else(|| invalid(copy::SAVED_INVALID.as_str()))?
            }
            None => 0,
        };
        Ok((account_id, SavedPrViewInput { id: None, name, filter, sort_order }))
    }

    pub fn apply(
        &mut self,
        loaded: Option<AccountViews>,
        open: Option<&OpenRepository>,
    ) -> Vec<Error> {
        let (account_id, views, last_sort_order) = match loaded {
            Some(account) => (Some(account.account_id), account.views, account.last_sort_order),
            None => (None, Vec::new(), None),
        };
        self.last_sort_order = last_sort_order;
        let mut refusals = Vec::new();
        self.custom = Vec::new();
        for view in views {
            let Some(open) = open else { continue };
            match render_in(&view.filter, open, &view.name) {
                Ok(Some(query)) => {
                    self.custom.push(CustomView { id: view.id, name: view.name, query });
                }
                Ok(None) => {}
                Err(refusal) => refusals.push(refusal),
            }
        }
        self.account_id = account_id;
        self.counts.clear();
        refusals
    }

    pub fn chips(
        &self,
        active_query: &str,
        segment: PullRequestStateFilter,
        teams_unknown: bool,
    ) -> Vec<ViewChipView> {
        let active = active_query.trim();
        let built_in = BUILT_IN_VIEWS.iter().map(|view| {
            (
                None,
                view.name.to_owned(),
                view.query.to_owned(),
                view.scope,
                view.counts_teams && teams_unknown,
            )
        });
        let custom = self.custom.iter().map(|view| {
            (
                Some(view.id.clone()),
                bounded_name(&view.name),
                view.query.clone(),
                ViewScope::KeepSegment,
                false,
            )
        });
        built_in
            .chain(custom)
            .enumerate()
            .map(|(index, (id, name, query, scope, teams_unknown))| ViewChipView {
                id,
                name,
                count: self.counts.get(index).cloned().flatten(),
                active: query == active && scope.segment(segment) == segment,
                query,
                scope,
                teams_unknown,
            })
            .collect()
    }

    pub fn recount(
        &mut self,
        active: PullRequestStateFilter,
        loaded: &[(PullRequestStateFilter, &LinkedView)],
    ) {
        let built_in = BUILT_IN_VIEWS.iter().map(|view| (view.query, view.scope));
        let custom = self.custom.iter().map(|view| (view.query.as_str(), ViewScope::KeepSegment));
        self.counts = built_in
            .chain(custom)
            .map(|(query, view_scope)| {
                let scope = view_scope.segment(active);
                let parsed = PrListQuery::parse(query);
                loaded.iter().find(|(loaded_state, _)| *loaded_state == scope).map(|(_, source)| {
                    let count = source.rows.iter().filter(|row| parsed.admits(row)).count();
                    count_text(count, source.has_more)
                })
            })
            .collect();
    }
}

fn bounded_name(name: &str) -> String {
    let bounded: String = name.chars().take(SAVED_NAME_MAX_CHARS).collect();
    escape_control(&bounded)
}

fn any_of(mut atoms: Vec<PrQuery>) -> PrQuery {
    if atoms.len() == 1 { atoms.remove(0) } else { PrQuery::Or(atoms) }
}

fn all_of(mut items: Vec<PrQuery>) -> PrQuery {
    if items.len() == 1 { items.remove(0) } else { PrQuery::And(items) }
}

enum Presence {
    Always,
    Never,
    Query(PrQuery),
}

fn presence(matched: bool) -> Presence {
    if matched { Presence::Always } else { Presence::Never }
}

pub struct OpenRepository<'a> {
    pub full_path: &'a str,
    pub repository_id: Option<&'a str>,
}

fn resolve(query: &PrQuery, open: &OpenRepository) -> Presence {
    match query {
        PrQuery::RepoPattern(pattern) => {
            presence(repository_matches_pattern(open.full_path, pattern))
        }
        PrQuery::RepoIdEquals(id) => match open.repository_id {
            Some(known) => presence(known.eq_ignore_ascii_case(id)),
            None => Presence::Query(query.clone()),
        },
        PrQuery::Not(inner) => match resolve(inner, open) {
            Presence::Always => Presence::Never,
            Presence::Never => Presence::Always,
            Presence::Query(kept) => Presence::Query(PrQuery::Not(Box::new(kept))),
        },
        PrQuery::And(items) => {
            let mut kept = Vec::new();
            for item in items {
                match resolve(item, open) {
                    Presence::Never => return Presence::Never,
                    Presence::Always => {}
                    Presence::Query(item) => kept.push(item),
                }
            }
            if kept.is_empty() { Presence::Always } else { Presence::Query(all_of(kept)) }
        }
        PrQuery::Or(items) => {
            let mut kept = Vec::new();
            for item in items {
                match resolve(item, open) {
                    Presence::Always => return Presence::Always,
                    Presence::Never => {}
                    Presence::Query(item) => kept.push(item),
                }
            }
            if kept.is_empty() { Presence::Never } else { Presence::Query(any_of(kept)) }
        }
        other => Presence::Query(other.clone()),
    }
}

fn render_in(query: &PrQuery, open: &OpenRepository, name: &str) -> Result<Option<String>> {
    match resolve(query, open) {
        Presence::Never => Ok(None),
        Presence::Always => Ok(Some(String::new())),
        Presence::Query(resolved) => {
            render(&resolved).map(Some).ok_or_else(|| invalid(&copy::saved_view_unrenderable(name)))
        }
    }
}
