use super::assignee_label;
use shared_types::{TrackerField, TrackerIssuePreview};
use store::jira_triage::Snapshot;

#[derive(Default)]
pub struct Inbox {
    pub views: Vec<Snapshot>,
    pub query: String,
    pub hide_reviewed: bool,
    pub cursor: usize,
    pub rows: Vec<usize>,
    index: Vec<String>,
}

pub fn reviewed(view: &Snapshot, issue: &TrackerIssuePreview) -> bool {
    view.reviewed
        .get(&issue.issue_id)
        .is_some_and(|stamp| issue.updated_at_millis.is_none_or(|updated| updated <= *stamp))
}

pub fn field(value: &Option<TrackerField>) -> &str {
    value.as_ref().map_or("", |field| field.name.as_str())
}

fn searchable(issue: &TrackerIssuePreview) -> String {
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
        parts.extend(details.description.as_deref());
        parts.extend(details.comments.iter().flatten().map(|comment| comment.body.as_str()));
    }
    parts.join(" ").to_lowercase()
}

impl Inbox {
    pub fn current(&self) -> Option<&TrackerIssuePreview> {
        self.views.first()?.issues.get(*self.rows.get(self.cursor)?)
    }

    pub fn activate(&mut self, selected: Option<String>) {
        self.index =
            self.views.first().into_iter().flat_map(|view| &view.issues).map(searchable).collect();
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
        self.cursor = 0;
        let Some(view) = self.views.first() else { return };
        let query = self.query.to_lowercase();
        let words: Vec<_> = query.split_whitespace().collect();
        for (i, (issue, text)) in view.issues.iter().zip(&self.index).enumerate() {
            if (!self.hide_reviewed || !reviewed(view, issue))
                && words.iter().all(|word| text.contains(*word))
            {
                self.rows.push(i);
            }
        }
    }

    pub fn select(&mut self, index: usize) {
        self.cursor = index.min(self.rows.len().saturating_sub(1));
    }
}
