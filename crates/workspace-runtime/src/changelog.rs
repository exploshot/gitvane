use std::collections::{BTreeMap, BTreeSet};

pub use shared_types::{ChangelogEntry, ChangelogGroup, ChangelogReport};

pub struct ChangelogCommit {
    pub oid: String,
    pub message: String,
    pub is_merge: bool,
}

const OTHER_TYPE: &str = "other";
const MERGE_TYPE: &str = "merge";
const BREAKING_CHANGE: &str = "BREAKING CHANGE:";
const BREAKING_CHANGE_HYPHEN: &str = "BREAKING-CHANGE:";
const HEADER_SEPARATOR: &str = ": ";
const TICKET_SEPARATOR: char = '-';
const MARKDOWN_HEADING: &str = "# ";
const MARKDOWN_BREAKING_HEADING: &str = "## Breaking changes\n\n";
const MARKDOWN_GROUP_HEADING: &str = "## ";
const MARKDOWN_ENTRY_PREFIX: &str = "- ";
const MARKDOWN_SCOPE_OPEN: &str = " (";
const MARKDOWN_SCOPE_CLOSE: &str = ")";
const MARKDOWN_TICKETS_OPEN: &str = " [";
const MARKDOWN_TICKETS_CLOSE: &str = "]";
const MARKDOWN_LINE_END: &str = "\n";
const MARKDOWN_PARAGRAPH_END: &str = "\n\n";
const PULL_REQUEST_OPEN: &str = " (#";
const MARKDOWN_ESCAPE: char = '\\';

pub fn group_commits(
    from_ref: &str,
    to_ref: &str,
    commits: Vec<ChangelogCommit>,
) -> ChangelogReport {
    let mut grouped = BTreeMap::<(String, Option<String>), Vec<ChangelogEntry>>::new();
    let mut breaking_changes = Vec::new();
    let only_merges = commits.iter().all(|commit| commit.is_merge);
    let mut listed_notes = commits
        .iter()
        .filter(|commit| !commit.is_merge)
        .filter_map(|commit| breaking_note(&commit.message))
        .collect::<BTreeSet<_>>();
    for commit in commits {
        let subject = match commit.message.lines().next() {
            Some(line) => line.trim(),
            None => "",
        };
        let (kind, scope, description, bang) = parse_header(subject, commit.is_merge);
        let breaking_note = breaking_note(&commit.message);
        let breaking = bang || breaking_note.is_some();
        if commit.is_merge
            && !only_merges
            && !breaking_note.as_ref().is_some_and(|note| listed_notes.insert(note.clone()))
        {
            continue;
        }
        let entry = ChangelogEntry {
            oid: commit.oid,
            subject: description.to_owned(),
            breaking,
            breaking_note,
            ticket_keys: ticket_keys(&commit.message),
        };
        if breaking {
            breaking_changes.push(entry.clone());
        }
        grouped.entry((kind.to_owned(), scope.map(str::to_owned))).or_default().push(entry);
    }
    let groups = grouped
        .into_iter()
        .map(|((kind, scope), commits)| ChangelogGroup { kind, scope, commits })
        .collect::<Vec<_>>();
    let markdown = render_markdown(from_ref, to_ref, &groups, &breaking_changes);
    ChangelogReport {
        from_ref: from_ref.to_owned(),
        to_ref: to_ref.to_owned(),
        groups,
        breaking_changes,
        markdown,
    }
}

fn parse_header(subject: &str, is_merge: bool) -> (&str, Option<&str>, &str, bool) {
    if is_merge {
        return (MERGE_TYPE, None, subject, false);
    }
    let Some((prefix, description)) = subject.split_once(HEADER_SEPARATOR) else {
        return (OTHER_TYPE, None, subject, false);
    };
    if description.is_empty() {
        return (OTHER_TYPE, None, subject, false);
    }
    let (prefix, bang) = match prefix.strip_suffix('!') {
        Some(prefix) => (prefix, true),
        None => (prefix, false),
    };
    let (kind, scope) = match prefix.split_once('(') {
        Some((kind, remainder)) => match remainder.strip_suffix(')') {
            Some(scope) if !scope.is_empty() && !scope.chars().any(char::is_control) => {
                (kind, Some(scope))
            }
            _ => return (OTHER_TYPE, None, subject, false),
        },
        None => (prefix, None),
    };
    if kind.is_empty() || !kind.bytes().all(|byte| byte.is_ascii_lowercase()) {
        return (OTHER_TYPE, None, subject, false);
    }
    (kind, scope, description, bang)
}

fn breaking_note(message: &str) -> Option<String> {
    message
        .lines()
        .find_map(|line| {
            line.strip_prefix(BREAKING_CHANGE).or_else(|| line.strip_prefix(BREAKING_CHANGE_HYPHEN))
        })
        .map(|note| note.trim().to_owned())
}

fn ticket_keys(message: &str) -> Vec<String> {
    let bytes = message.as_bytes();
    let mut keys = Vec::new();
    let mut index = 0;
    while index < bytes.len() {
        let start = index;
        if !bytes[index].is_ascii_uppercase()
            || (start > 0 && bytes[start - 1].is_ascii_alphanumeric())
        {
            index += 1;
            continue;
        }
        while index < bytes.len() && bytes[index].is_ascii_uppercase() {
            index += 1;
        }
        if index == bytes.len() || bytes[index] != TICKET_SEPARATOR as u8 {
            continue;
        }
        index += 1;
        let digits = index;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
        }
        if digits == index || (index < bytes.len() && bytes[index].is_ascii_alphanumeric()) {
            continue;
        }
        let key = message[start..index].to_owned();
        if !keys.contains(&key) {
            keys.push(key);
        }
    }
    keys
}

fn render_markdown(
    from_ref: &str,
    to_ref: &str,
    groups: &[ChangelogGroup],
    breaking_changes: &[ChangelogEntry],
) -> String {
    let mut markdown = MARKDOWN_HEADING.to_owned();
    push_markdown_text(&mut markdown, from_ref);
    markdown.push_str("..");
    push_markdown_text(&mut markdown, to_ref);
    markdown.push_str(MARKDOWN_PARAGRAPH_END);
    if !breaking_changes.is_empty() {
        markdown.push_str(MARKDOWN_BREAKING_HEADING);
        for entry in breaking_changes {
            markdown.push_str(MARKDOWN_ENTRY_PREFIX);
            push_subject(&mut markdown, &entry.subject);
            if let Some(note) = &entry.breaking_note {
                markdown.push_str(MARKDOWN_SCOPE_OPEN);
                push_markdown_text(&mut markdown, note);
                markdown.push_str(MARKDOWN_SCOPE_CLOSE);
            }
            markdown.push_str(MARKDOWN_LINE_END);
        }
        markdown.push_str(MARKDOWN_LINE_END);
    }
    for group in groups {
        markdown.push_str(MARKDOWN_GROUP_HEADING);
        push_markdown_text(&mut markdown, &group.kind);
        if let Some(scope) = &group.scope {
            markdown.push_str(MARKDOWN_SCOPE_OPEN);
            push_markdown_text(&mut markdown, scope);
            markdown.push_str(MARKDOWN_SCOPE_CLOSE);
        }
        markdown.push_str(MARKDOWN_PARAGRAPH_END);
        for entry in &group.commits {
            markdown.push_str(MARKDOWN_ENTRY_PREFIX);
            push_subject(&mut markdown, &entry.subject);
            if !entry.ticket_keys.is_empty() {
                markdown.push_str(MARKDOWN_TICKETS_OPEN);
                markdown.push_str(&entry.ticket_keys.join(", "));
                markdown.push_str(MARKDOWN_TICKETS_CLOSE);
            }
            markdown.push_str(MARKDOWN_LINE_END);
        }
        markdown.push_str(MARKDOWN_LINE_END);
    }
    markdown
}

fn push_subject(markdown: &mut String, subject: &str) {
    let numbered = subject.rfind(PULL_REQUEST_OPEN).filter(|open| {
        subject[open + PULL_REQUEST_OPEN.len()..].strip_suffix(')').is_some_and(|number| {
            !number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())
        })
    });
    let (text, number) = subject.split_at(match numbered {
        Some(open) => open,
        None => subject.len(),
    });
    push_markdown_text(markdown, text);
    markdown.push_str(number);
}

fn push_markdown_text(markdown: &mut String, value: &str) {
    for character in value.chars() {
        if character.is_control() {
            markdown.extend(character.escape_default());
            continue;
        }
        if matches!(
            character,
            '\\' | '[' | ']' | '(' | ')' | '*' | '_' | '`' | '<' | '>' | '!' | '#' | '|' | '~'
        ) {
            markdown.push(MARKDOWN_ESCAPE);
        }
        markdown.push(character);
    }
}
