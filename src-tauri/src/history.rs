//! Bounded in-memory history of detections (newest first, cap 10).

use serde::Serialize;
use std::collections::VecDeque;

pub const HISTORY_CAP: usize = 10;

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct HistoryItem {
    pub id: u64,
    /// "code" or "link"
    pub kind: String,
    pub value: String,
    pub sender: String,
    pub at_unix: i64,
    pub from_spam: bool,
    pub auto_copied: bool,
}

#[derive(Default)]
pub struct History {
    items: VecDeque<HistoryItem>,
}

impl History {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn push(&mut self, item: HistoryItem) {
        self.items.push_front(item);
        self.items.truncate(HISTORY_CAP);
    }

    /// Newest first.
    pub fn items(&self) -> Vec<HistoryItem> {
        self.items.iter().cloned().collect()
    }

    pub fn get(&self, id: u64) -> Option<HistoryItem> {
        self.items.iter().find(|i| i.id == id).cloned()
    }
}
