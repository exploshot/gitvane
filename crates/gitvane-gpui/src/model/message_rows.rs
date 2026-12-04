use std::time::Duration;

use crate::messages::{Message, MessageKey, MessageKind, MessageSeverity};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageRow {
    pub head: Message,
    pub members: Vec<u64>,
}

impl MessageRow {
    pub fn count(&self) -> usize {
        self.members.len()
    }

    fn absorbs(&self, message: &Message, window: Duration) -> bool {
        self.head.severity == message.severity
            && self.head.summary == message.summary
            && self.head.detail == message.detail
            && self.head.repository == message.repository
            && same_group_cause(self.head.key.as_ref(), message.key.as_ref())
            && self.head.at.duration_since(message.at).is_ok_and(|age| age < window)
    }
}

fn same_group_cause(left: Option<&MessageKey>, right: Option<&MessageKey>) -> bool {
    match (left, right) {
        (Some(left), Some(right)) => {
            left.kind == right.kind
                && left.code == right.code
                && (left.kind == MessageKind::WorktreeStatusFailed || left.group == right.group)
        }
        (None, None) => true,
        _ => false,
    }
}

pub fn group_messages(entries: &[Message], window: Duration) -> Vec<MessageRow> {
    let mut rows: Vec<MessageRow> = Vec::new();
    for message in entries.iter().rev() {
        match rows.iter_mut().find(|row| row.absorbs(message, window)) {
            Some(row) => row.members.push(message.id),
            None => rows.push(MessageRow { head: message.clone(), members: vec![message.id] }),
        }
    }
    rows
}

pub fn unread_rows(rows: &[MessageRow], watermark: u64, severity: MessageSeverity) -> usize {
    rows.iter()
        .filter(|row| {
            row.head.severity == severity && row.members.iter().any(|id| *id >= watermark)
        })
        .count()
}
