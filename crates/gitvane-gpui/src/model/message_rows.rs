use std::time::Duration;

use crate::messages::Message;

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
            && self.head.at.duration_since(message.at).is_ok_and(|age| age < window)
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
