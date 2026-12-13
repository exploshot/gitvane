use shared_errors::{Error, Result};
use shared_types::pr_query::{PrQuery, repository_matches_pattern};
use shared_types::provider::ProviderRepository;
use shared_types::saved_pr_view_ipc::{SavedPrViewDto, SavedPrViewInput};

use super::invalid;
use super::pr_list_query::{
    IS_CLOSED, IS_CONFLICT, IS_LOCKED, IS_MERGED, IS_OPEN, IS_STACKED, KEY_ASSIGNEE, KEY_AUTHOR,
    KEY_CI, KEY_HEAD_OID, KEY_IS, KEY_LABEL, KEY_REPO, KEY_REPO_ID, KEY_REVIEW_REQUESTED,
    KEY_SEPARATOR, KEY_STACKED_ON, MAX_TOKEN_CHARS, NEGATION_PREFIX, PrListQuery, QUOTE, QueryTerm,
    TEXT_SEPARATOR, TermKey, VALUE_SEPARATOR, VIEWER_ALIAS, Validity,
};
use super::repository_pull_requests::{LinkedView, PullRequestStateFilter, count_text};
use super::saved_pull_requests::{ClauseField, SAVED_NAME_MAX_CHARS, boolean, checked_name};
use crate::copy;
use crate::messages::escape_control;

const TEXT_KEY: &str = "";
const TRUE: &str = "true";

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
    name: &'static str,
    query: &'static str,
    scope: ViewScope,
    counts_teams: bool,
}

const OPEN_SCOPE: ViewScope = ViewScope::Set(PullRequestStateFilter::Open);

const BUILT_IN_VIEWS: [BuiltInView; 6] = [
    BuiltInView {
        name: copy::PR_VIEW_REVIEW_REQUESTED_NAME,
        query: copy::PR_VIEW_REVIEW_REQUESTED_QUERY,
        scope: OPEN_SCOPE,
        counts_teams: true,
    },
    BuiltInView {
        name: copy::PR_VIEW_MY_TEAMS_NAME,
        query: copy::PR_VIEW_MY_TEAMS_QUERY,
        scope: OPEN_SCOPE,
        counts_teams: true,
    },
    BuiltInView {
        name: copy::PR_VIEW_MINE_NAME,
        query: copy::PR_VIEW_MINE_QUERY,
        scope: OPEN_SCOPE,
        counts_teams: false,
    },
    BuiltInView {
        name: copy::PR_VIEW_DRAFTS_NAME,
        query: copy::PR_VIEW_DRAFTS_QUERY,
        scope: OPEN_SCOPE,
        counts_teams: false,
    },
    BuiltInView {
        name: copy::PR_VIEW_FAILING_CI_NAME,
        query: copy::PR_VIEW_FAILING_CI_QUERY,
        scope: OPEN_SCOPE,
        counts_teams: false,
    },
    BuiltInView {
        name: copy::PR_VIEW_ALL_NAME,
        query: copy::PR_VIEW_ALL_QUERY,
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
    reported: Vec<String>,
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
        self.account_id.clone().ok_or_else(|| invalid(copy::SAVED_NO_ACCOUNT_FOR_SAVE))
    }

    pub fn begin_naming(&mut self, query: &PrListQuery, viewer: Option<&str>) -> Result<()> {
        self.account()?;
        translate(query, viewer)?;
        self.naming = Some(String::new());
        Ok(())
    }

    pub fn prepare_save(
        &self,
        query: &PrListQuery,
        viewer: Option<&str>,
    ) -> Result<(String, SavedPrViewInput)> {
        let account_id = self.account()?;
        let draft = self.naming.as_deref().ok_or_else(|| invalid(copy::SAVED_NAME_REQUIRED))?;
        let name = checked_name(draft)?;
        let filter = translate(query, viewer)?;
        let sort_order = match self.last_sort_order {
            Some(last) => last.checked_add(1).ok_or_else(|| invalid(copy::SAVED_INVALID))?,
            None => 0,
        };
        Ok((account_id, SavedPrViewInput { id: None, name, filter, sort_order }))
    }

    pub fn apply(
        &mut self,
        loaded: Option<AccountViews>,
        repository: Option<&ProviderRepository>,
    ) -> Vec<Error> {
        let mut custom = Vec::new();
        let mut unparseable = Vec::new();
        let (account_id, views, last_sort_order) = match loaded {
            Some(account) => (Some(account.account_id), account.views, account.last_sort_order),
            None => (None, Vec::new(), None),
        };
        self.last_sort_order = last_sort_order;
        for view in views {
            match repository.map(|repository| render_in(&view.filter, repository)) {
                Some(Rendered::Shown(query)) => {
                    custom.push(CustomView { id: view.id, name: view.name, query })
                }
                Some(Rendered::Unparseable) => unparseable.push(bounded_name(&view.name)),
                Some(Rendered::Hidden) | None => {}
            }
        }
        self.account_id = account_id;
        self.custom = custom;
        self.counts.clear();
        let announce = unparseable != self.reported;
        self.reported = unparseable.clone();
        match announce {
            true => {
                unparseable.iter().map(|name| invalid(&copy::saved_view_rejected(name))).collect()
            }
            false => Vec::new(),
        }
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

fn refused(term: &QueryTerm) -> Error {
    let token: String = term.text.chars().take(MAX_TOKEN_CHARS).collect();
    invalid(&copy::pr_view_refused(&escape_control(&token)))
}

const FIELD_KEYS: [(ClauseField, TermKey, &str); 11] = [
    (ClauseField::State, TermKey::Is, KEY_IS),
    (ClauseField::Author, TermKey::Author, KEY_AUTHOR),
    (ClauseField::Label, TermKey::Label, KEY_LABEL),
    (ClauseField::TitleContains, TermKey::Text, TEXT_KEY),
    (ClauseField::RepoPattern, TermKey::Repo, KEY_REPO),
    (ClauseField::RepoId, TermKey::RepoId, KEY_REPO_ID),
    (ClauseField::HeadOid, TermKey::HeadOid, KEY_HEAD_OID),
    (ClauseField::Assignee, TermKey::Assignee, KEY_ASSIGNEE),
    (ClauseField::ReviewRequested, TermKey::ReviewRequested, KEY_REVIEW_REQUESTED),
    (ClauseField::CiStatus, TermKey::Ci, KEY_CI),
    (ClauseField::StackedOnMyBranches, TermKey::StackedOn, KEY_STACKED_ON),
];

impl ClauseField {
    fn text_parts(self, value: &str) -> Option<(&'static str, String, bool)> {
        let flag = |name: &str| Some((KEY_IS, name.to_owned(), !boolean(value).ok()?));
        match self {
            Self::HasConflict => flag(IS_CONFLICT),
            Self::IsStacked => flag(IS_STACKED),
            _ => FIELD_KEYS
                .iter()
                .find(|(field, ..)| *field == self)
                .map(|(_, _, key)| (*key, value.to_owned(), false)),
        }
    }

    fn from_text(key: TermKey, value: &str) -> Option<(Self, &str)> {
        match (key, value) {
            (TermKey::Is, IS_OPEN | IS_CLOSED | IS_MERGED | IS_LOCKED) => {
                Some((Self::State, value))
            }
            (TermKey::Is, IS_CONFLICT) => Some((Self::HasConflict, TRUE)),
            (TermKey::Is, IS_STACKED) => Some((Self::IsStacked, TRUE)),
            (TermKey::Is, _) => None,
            _ => FIELD_KEYS
                .iter()
                .find(|(_, candidate, _)| *candidate == key)
                .map(|(field, ..)| (*field, value)),
        }
    }
}

fn atom(term: &QueryTerm, value: &str, viewer: Option<&str>) -> Result<PrQuery> {
    let value = match (term.key, value) {
        (TermKey::Author, VIEWER_ALIAS) => viewer.ok_or_else(|| refused(term))?,
        _ => value,
    };
    let (field, field_value) =
        ClauseField::from_text(term.key, value).ok_or_else(|| refused(term))?;
    field.query(field_value)
}

fn any_of(mut atoms: Vec<PrQuery>) -> PrQuery {
    if atoms.len() == 1 { atoms.remove(0) } else { PrQuery::Or(atoms) }
}

fn all_of(mut items: Vec<PrQuery>) -> PrQuery {
    if items.len() == 1 { items.remove(0) } else { PrQuery::And(items) }
}

pub(super) fn translate(query: &PrListQuery, viewer: Option<&str>) -> Result<PrQuery> {
    let mut groups: Vec<(TermKey, Vec<PrQuery>)> = Vec::new();
    let mut excluded: Vec<PrQuery> = Vec::new();
    for term in &query.terms {
        if term.validity != Validity::Valid || term.values.is_empty() {
            return Err(refused(term));
        }
        let atoms = term
            .values
            .iter()
            .map(|value| atom(term, value, viewer))
            .collect::<Result<Vec<_>>>()?;
        if term.negated {
            excluded.push(PrQuery::Not(Box::new(any_of(atoms))));
            continue;
        }
        let shared =
            groups.iter_mut().find(|(key, _)| *key == term.key && term.key != TermKey::Text);
        match shared {
            Some((_, group)) => group.extend(atoms),
            None => groups.push((term.key, atoms)),
        }
    }
    let mut items: Vec<PrQuery> = groups.into_iter().map(|(_, atoms)| any_of(atoms)).collect();
    items.extend(excluded);
    if items.is_empty() {
        return Err(invalid(copy::PR_VIEW_EMPTY_QUERY));
    }
    Ok(all_of(items))
}

fn quoted(value: &str) -> Option<String> {
    if value.contains(QUOTE) {
        return None;
    }
    Some(format!("{QUOTE}{value}{QUOTE}"))
}

fn value_text(value: &str) -> Option<String> {
    if value.contains(QUOTE) {
        return None;
    }
    let needs_quotes = value.chars().any(|c| c.is_whitespace() || c == VALUE_SEPARATOR);
    if needs_quotes { quoted(value) } else { Some(value.to_owned()) }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Gap {
    NotApplicable,
    Malformed,
}

fn atom_parts(atom: &PrQuery) -> std::result::Result<(&'static str, String, bool), Gap> {
    let Some((field, value)) = ClauseField::of(atom) else {
        return Err(match atom {
            PrQuery::Not(inner) if ClauseField::of(inner).is_some() => Gap::NotApplicable,
            _ => Gap::Malformed,
        });
    };
    field.text_parts(&value).ok_or(Gap::Malformed)
}

fn group_token(atoms: &[&PrQuery], negated: bool) -> std::result::Result<String, Gap> {
    let mut shape: Option<(&'static str, bool)> = None;
    let mut values = Vec::new();
    for atom in atoms {
        let (key, value, flipped) = atom_parts(atom)?;
        if shape.is_some_and(|current| current != (key, flipped)) {
            return Err(Gap::NotApplicable);
        }
        shape = Some((key, flipped));
        values.push(value);
    }
    let (key, flipped) = shape.ok_or(Gap::Malformed)?;
    if flipped && atoms.len() > 1 {
        return Err(Gap::NotApplicable);
    }
    let negated = negated != flipped;
    if key == TEXT_KEY {
        return match (values.as_slice(), negated) {
            ([text], false) => quoted(text).ok_or(Gap::Malformed),
            _ => Err(Gap::NotApplicable),
        };
    }
    let rendered = values
        .iter()
        .map(|value| value_text(value))
        .collect::<Option<Vec<_>>>()
        .ok_or(Gap::Malformed)?
        .join(&VALUE_SEPARATOR.to_string());
    let sign = if negated { NEGATION_PREFIX.to_string() } else { String::new() };
    Ok(format!("{sign}{key}{KEY_SEPARATOR}{rendered}"))
}

fn item_token(item: &PrQuery) -> std::result::Result<String, Gap> {
    let (inner, negated) = match item {
        PrQuery::Not(inner) => (inner.as_ref(), true),
        other => (other, false),
    };
    match inner {
        PrQuery::Or(atoms) => group_token(&atoms.iter().collect::<Vec<_>>(), negated),
        single => group_token(&[single], negated),
    }
}

fn render(query: &PrQuery) -> std::result::Result<String, Gap> {
    let items: &[PrQuery] = match query {
        PrQuery::And(items) => items,
        single => std::slice::from_ref(single),
    };
    let tokens = items.iter().map(item_token).collect::<std::result::Result<Vec<_>, Gap>>()?;
    Ok(tokens.join(TEXT_SEPARATOR))
}

enum Presence {
    Always,
    Never,
    Query(PrQuery),
}

fn presence(matched: bool) -> Presence {
    if matched { Presence::Always } else { Presence::Never }
}

fn resolve(query: &PrQuery, repository: &ProviderRepository) -> Presence {
    match query {
        PrQuery::RepoPattern(pattern) => {
            presence(repository_matches_pattern(&repository.full_path, pattern))
        }
        PrQuery::Not(inner) => match resolve(inner, repository) {
            Presence::Always => Presence::Never,
            Presence::Never => Presence::Always,
            Presence::Query(kept) => Presence::Query(PrQuery::Not(Box::new(kept))),
        },
        PrQuery::And(items) => {
            let mut kept = Vec::new();
            for item in items {
                match resolve(item, repository) {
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
                match resolve(item, repository) {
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

enum Rendered {
    Shown(String),
    Hidden,
    Unparseable,
}

fn render_in(query: &PrQuery, repository: &ProviderRepository) -> Rendered {
    match resolve(query, repository) {
        Presence::Never => Rendered::Hidden,
        Presence::Always => Rendered::Shown(String::new()),
        Presence::Query(resolved) => match render(&resolved) {
            Ok(text) => Rendered::Shown(text),
            Err(Gap::NotApplicable) => Rendered::Hidden,
            Err(Gap::Malformed) => Rendered::Unparseable,
        },
    }
}
