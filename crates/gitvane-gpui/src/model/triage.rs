use super::assignee_label;
use super::issues::{CommentOrder, IssueDetailToggles};
use shared_types::jira_outbox::{JiraEdit, JiraField, JiraQueue};
use shared_types::{IssueComment, TrackerAssignee};
use shared_types::{TrackerField, TrackerIssuePreview};
use std::collections::{BTreeMap, BTreeSet};
use store::jira_triage::Snapshot;

const STORY_POINTS_ABSENT: &str = "–";

#[derive(Default)]
pub struct Inbox {
    pub views: Vec<Snapshot>,
    pub query: String,
    pub hide_reviewed: bool,
    pub reviewed_count: usize,
    pub cursor: usize,
    pub rows: Vec<usize>,
    index: Vec<String>,
    pub queue: JiraQueue,
    projected: BTreeMap<usize, TrackerIssuePreview>,
    toggles: IssueDetailToggles,
}

pub fn reviewed(view: &Snapshot, issue: &TrackerIssuePreview) -> bool {
    view.reviewed
        .get(&issue.issue_id)
        .is_some_and(|stamp| issue.updated_at_millis.is_none_or(|updated| updated <= *stamp))
}

pub fn field(value: &Option<TrackerField>) -> &str {
    value.as_ref().map_or("", |field| field.name.as_str())
}

pub(super) fn searchable(issue: &TrackerIssuePreview) -> String {
    let mut parts = vec![
        issue.issue_id.as_str(),
        &issue.summary,
        field(&issue.state),
        field(&issue.priority),
        field(&issue.issue_type),
        issue.project.name.as_str(),
    ];
    parts.extend(issue.labels.iter().map(String::as_str));
    parts.extend(issue.assignees.iter().map(assignee_label));
    parts.extend(issue.description_excerpt.as_deref());
    if let Some(details) = &issue.details {
        if let Some(jira) = &details.jira {
            parts.extend(jira.attachments.iter().map(|file| file.filename.as_str()));
        }
        parts.extend(details.description.as_deref());
        parts.extend(details.comments.iter().flatten().map(|comment| comment.body.as_str()));
    }
    parts.join(" ").to_lowercase()
}

impl Inbox {
    pub fn current(&self) -> Option<&TrackerIssuePreview> {
        let index = *self.rows.get(self.cursor)?;
        let issue = self.views.first()?.issues.get(index)?;
        Some(self.displayed(index, issue))
    }

    pub fn pending(&self, index: usize) -> bool {
        self.projected.contains_key(&index)
    }

    pub fn displayed<'a>(
        &'a self,
        index: usize,
        issue: &'a TrackerIssuePreview,
    ) -> &'a TrackerIssuePreview {
        match self.projected.get(&index) {
            Some(local) => local,
            None => issue,
        }
    }

    fn current_key(&self) -> (&str, &str) {
        match self.current() {
            Some(issue) => (issue.connection_id.as_str(), issue.issue_id.as_str()),
            None => ("", ""),
        }
    }

    fn current_owned_key(&self) -> Option<(String, String)> {
        self.current().map(|issue| (issue.connection_id.clone(), issue.issue_id.clone()))
    }

    pub fn comment_order(&self) -> CommentOrder {
        let (connection_id, issue_id) = self.current_key();
        self.toggles.comment_order(connection_id, issue_id)
    }

    pub fn toggle_comment_order(&mut self) {
        if let Some((connection_id, issue_id)) = self.current_owned_key() {
            self.toggles.toggle_comment_order(&connection_id, &issue_id);
        }
    }

    pub fn comment_expanded(&self) -> &BTreeSet<usize> {
        let (connection_id, issue_id) = self.current_key();
        self.toggles.comment_expanded(connection_id, issue_id)
    }

    pub fn toggle_comment(&mut self, index: usize) {
        if let Some((connection_id, issue_id)) = self.current_owned_key() {
            self.toggles.toggle_comment(&connection_id, &issue_id, index);
        }
    }

    pub fn subtasks_show_all(&self) -> bool {
        let (connection_id, issue_id) = self.current_key();
        self.toggles.subtasks_show_all(connection_id, issue_id)
    }

    pub fn toggle_subtasks_all(&mut self) {
        if let Some((connection_id, issue_id)) = self.current_owned_key() {
            self.toggles.toggle_subtasks_all(&connection_id, &issue_id);
        }
    }

    pub fn linked_resolved_expanded(&self) -> &BTreeSet<u64> {
        let (connection_id, issue_id) = self.current_key();
        self.toggles.linked_resolved_expanded(connection_id, issue_id)
    }

    pub fn toggle_linked_resolved(&mut self, group: u64) {
        if let Some((connection_id, issue_id)) = self.current_owned_key() {
            self.toggles.toggle_linked_resolved(&connection_id, &issue_id, group);
        }
    }

    pub fn set_queue(&mut self, queue: JiraQueue) {
        let selected = self.current().map(|issue| issue.issue_id.clone());
        self.queue = queue;
        self.activate(selected);
    }

    pub fn refresh(&mut self, snapshot: Snapshot, top: usize) -> Option<usize> {
        let same = self.views.first().is_some_and(|view| view.jql == snapshot.jql);
        if same
            && let Some(view) = self.views.first_mut()
            && view.reviewed == snapshot.reviewed
            && view.issues == snapshot.issues
        {
            view.synced_at = snapshot.synced_at;
            view.window = snapshot.window;
            view.selected = snapshot.selected;
            return Some(top);
        }
        let anchor = self
            .rows
            .get(top)
            .and_then(|&i| self.views.first()?.issues.get(i))
            .map(|issue| issue.issue_id.clone());
        let selected = resume_after_refresh(self, &snapshot);
        if !same {
            self.query.clear();
        }
        self.views.retain(|v| v.jql != snapshot.jql);
        self.views.insert(0, snapshot);
        self.activate(selected);
        if !same {
            return None;
        }
        if top > 0
            && let Some(key) = anchor
            && let Some(position) =
                self.rows.iter().position(|&i| self.views[0].issues[i].issue_id == key)
        {
            return Some(position);
        }
        Some(top)
    }

    pub fn activate(&mut self, selected: Option<String>) {
        self.projected.clear();
        self.index.clear();
        if let Some(view) = self.views.first() {
            let mut edits = BTreeMap::new();
            for entry in &self.queue.entries {
                if !entry.state.is_finished() {
                    edits.entry(entry.edit.key.as_str()).or_insert_with(Vec::new).push(&entry.edit);
                }
            }
            for (index, issue) in view.issues.iter().enumerate() {
                if let Some(changes) = edits.get(issue.issue_id.as_str()) {
                    let mut local = issue.clone();
                    for edit in changes {
                        apply_edit(&mut local, edit);
                    }
                    self.index.push(searchable(&local));
                    self.projected.insert(index, local);
                } else {
                    self.index.push(searchable(issue));
                }
            }
        }
        self.filter();
        if let Some(view) = self.views.first() {
            let key = selected.as_ref().or(view.selected.as_ref());
            if let Some(position) =
                self.rows.iter().position(|&i| Some(&view.issues[i].issue_id) == key)
            {
                self.cursor = position;
            }
        }
    }

    pub fn filter(&mut self) {
        self.rows.clear();
        self.reviewed_count = 0;
        self.cursor = 0;
        let Some(view) = self.views.first() else { return };
        let query = self.query.to_lowercase();
        let words: Vec<_> = query.split_whitespace().collect();
        for (i, (issue, text)) in view.issues.iter().zip(&self.index).enumerate() {
            let done = reviewed(view, issue);
            self.reviewed_count += usize::from(done);
            if (!self.hide_reviewed || !done) && words.iter().all(|word| text.contains(*word)) {
                self.rows.push(i);
            }
        }
    }

    pub fn select(&mut self, index: usize) {
        self.cursor = index.min(self.rows.len().saturating_sub(1));
    }
}

super::enum_metadata! {
    #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
    pub enum Facet {
        Project => ("project",),
        Type => ("issuetype",),
        Status => ("status",),
        Assignee => ("assignee",),
        Priority => ("priority",),
        Label => ("labels",),
        Sprint => ("sprint",),
    }
    key: &'static str = 0;
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Criterion {
    pub label: String,
    clause: String,
}

impl Facet {
    pub const ALL: [Self; 7] = [
        Self::Project,
        Self::Type,
        Self::Status,
        Self::Assignee,
        Self::Priority,
        Self::Label,
        Self::Sprint,
    ];

    pub fn choices(self, views: &[Snapshot]) -> Vec<Criterion> {
        let mut choices = std::collections::BTreeMap::new();
        let mut add = |label: &str, value: &str| {
            if !value.trim().is_empty() && !value.chars().any(char::is_control) {
                let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
                choices.insert(format!("{} = \"{escaped}\"", self.key()), label.to_owned());
            }
        };
        let defaults: &[&str] = match self {
            Self::Type => &["Task", "Story", "Bug", "Epic", "Sub-task"],
            Self::Status => &["To Do", "In Progress", "Done"],
            Self::Priority => &["Highest", "High", "Medium", "Low", "Lowest"],
            _ => &[],
        };
        for value in defaults {
            add(value, value);
        }
        for issue in views.iter().flat_map(|v| &v.issues) {
            match self {
                Self::Project => add(&issue.project.key, &issue.project.key),
                Self::Type => add(field(&issue.issue_type), field(&issue.issue_type)),
                Self::Status => add(field(&issue.state), field(&issue.state)),
                Self::Priority => add(field(&issue.priority), field(&issue.priority)),
                Self::Label => {
                    for label in &issue.labels {
                        add(label, label);
                    }
                }
                Self::Assignee => {
                    for person in &issue.assignees {
                        add(assignee_label(person), &person.login);
                    }
                }
                Self::Sprint => {}
            }
        }
        let special: &[(&str, &str)] = match self {
            Self::Assignee => &[
                (crate::copy::COMMON_ASSIGNED_TO_ME.as_str(), "assignee = currentUser()"),
                (crate::copy::ISSUE_UNASSIGNED.as_str(), "assignee IS EMPTY"),
            ],
            Self::Sprint => &[
                (crate::copy::TRIAGE_ACTIVE.as_str(), "sprint in openSprints()"),
                (crate::copy::TRIAGE_NEXT.as_str(), "sprint in futureSprints()"),
                (crate::copy::TRIAGE_NO_SPRINT.as_str(), "sprint IS EMPTY"),
            ],
            Self::Label => &[(crate::copy::TRIAGE_NO_LABELS.as_str(), "labels IS EMPTY")],
            _ => &[],
        };
        choices
            .extend(special.iter().map(|(label, clause)| (clause.to_string(), label.to_string())));
        let mut items: Vec<_> =
            choices.into_iter().map(|(clause, label)| Criterion { label, clause }).collect();
        items.sort_by(|a, b| a.label.cmp(&b.label));
        items
    }
}

#[derive(Default)]
pub struct Filters {
    pub open: Option<Facet>,
    pub selected: std::collections::BTreeMap<Facet, Criterion>,
}

impl Filters {
    pub fn set_project(&mut self, value: &str) -> bool {
        let key = value.trim();
        if key.is_empty() || !key.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'_') {
            return false;
        }
        self.selected.insert(
            Facet::Project,
            Criterion { label: key.to_owned(), clause: format!("project = \"{key}\"") },
        );
        true
    }

    pub fn query(&self) -> String {
        self.selected.values().map(|value| value.clause.as_str()).collect::<Vec<_>>().join(" AND ")
    }
}

pub fn story_points(issue: &TrackerIssuePreview) -> &str {
    let points = issue
        .details
        .as_ref()
        .and_then(|details| details.jira.as_ref())
        .and_then(|jira| jira.story_points.as_deref());
    match points {
        Some(value) => value,
        None => STORY_POINTS_ABSENT,
    }
}

pub fn resume_after_refresh(inbox: &Inbox, next: &Snapshot) -> Option<String> {
    let previous = inbox.views.first()?;
    if previous.jql != next.jql {
        return None;
    }
    let keys: std::collections::HashSet<_> =
        next.issues.iter().map(|issue| &issue.issue_id).collect();
    let (before, after) = inbox.rows.split_at(inbox.cursor.min(inbox.rows.len()));
    after
        .iter()
        .chain(before.iter().rev())
        .map(|&i| &previous.issues[i].issue_id)
        .find(|key| keys.contains(*key))
        .cloned()
}

fn apply_edit(issue: &mut TrackerIssuePreview, edit: &JiraEdit) {
    let value = &edit.value;
    match edit.field {
        JiraField::Priority => {
            issue.priority = Some(TrackerField { name: value.clone(), color: None })
        }
        JiraField::Status => issue.state = Some(TrackerField { name: value.clone(), color: None }),
        JiraField::Assignee => {
            issue.assignees.clear();
            if !value.is_empty() {
                issue.assignees.push(TrackerAssignee {
                    login: value.clone(),
                    name: None,
                    avatar: None,
                });
            }
        }
        JiraField::Comment => {
            if let Some(details) = &mut issue.details {
                let comments = details.comments.get_or_insert_with(Vec::new);
                comments.push(IssueComment {
                    body: value.clone(),
                    author: Some(crate::copy::JIRA_LOCAL_COMMENT.to_owned()),
                    created_at_millis: edit.created_at,
                });
                issue.comment_count = Some(
                    issue
                        .comment_count
                        .map_or(comments.len() as u64, |count| count.saturating_add(1)),
                );
            }
        }
    }
}

type IssueOwner = (String, String);

#[derive(Debug, Default)]
pub struct IssueComments {
    held: BTreeMap<IssueOwner, String>,
    writing: Option<IssueOwner>,
}

impl IssueComments {
    pub fn open(&mut self, connection_id: &str, issue_id: &str) -> String {
        let owner = (connection_id.to_owned(), issue_id.to_owned());
        let mut typed = String::new();
        if let Some(held) = self.held.remove(&owner) {
            typed = held;
        }
        self.writing = Some(owner);
        typed
    }

    pub fn keep(&mut self, input: &str) {
        if let Some(owner) = self.writing.take()
            && !input.trim().is_empty()
        {
            self.held.insert(owner, input.to_owned());
        }
    }

    pub fn cancel(&mut self) {
        self.writing = None;
    }

    pub fn holds(&self, input: &str) -> bool {
        !self.held.is_empty() || (self.writing.is_some() && !input.trim().is_empty())
    }

    pub fn discard(&mut self) {
        self.held.clear();
        self.writing = None;
    }
}
