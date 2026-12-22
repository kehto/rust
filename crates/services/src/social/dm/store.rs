use super::types::*;
use indexmap::IndexMap;
use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Thread {
    participants: Vec<DmPeer>,
    messages: Vec<DmMessage>,
}

/// Account-local normalized message cache. Cloning shares the same history.
/// Create a new store when the host changes accounts.
///
/// ```
/// use kehto_services::DmMemoryStore;
/// let store = DmMemoryStore::default();
/// let thread = store.conversation_id_for(&["b".into(),"a".into(),"a".into()]);
/// assert_eq!(thread, "direct:a,b");
/// ```
#[derive(Default, Clone)]
pub struct DmMemoryStore {
    threads: Arc<Mutex<IndexMap<String, Thread>>>,
}

fn page<T: Clone>(all: &[T], cursor: Option<&str>, limit: usize) -> (Vec<T>, Option<String>) {
    let offset = cursor
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or_default()
        .min(all.len());
    let end = offset.saturating_add(limit).min(all.len());
    (
        all[offset..end].to_vec(),
        (end < all.len()).then(|| end.to_string()),
    )
}

fn participants(keys: &[String]) -> Vec<&str> {
    keys.iter()
        .map(String::as_str)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

impl DmMemoryStore {
    /// Canonical direct thread ID shared with the web store.
    pub fn conversation_id_for(&self, keys: &[String]) -> String {
        format!("direct:{}", participants(keys).join(","))
    }

    /// Insert or replace by ID in one thread, retaining stable creation order.
    pub fn upsert_message(&self, message: DmMessage, keys: &[String]) -> DmMessage {
        let mut threads = self
            .threads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let thread = threads.entry(message.conversation_id.clone()).or_default();
        thread.participants = participants(keys)
            .into_iter()
            .map(|pubkey| DmPeer {
                pubkey: pubkey.into(),
                ..Default::default()
            })
            .collect();
        if let Some(existing) = thread.messages.iter_mut().find(|m| m.id == message.id) {
            *existing = message.clone();
        } else {
            thread.messages.push(message.clone());
        }
        thread.messages.sort_by_key(|m| m.created_at);
        message
    }

    /// Page recent summaries. The default limit is 50.
    pub fn conversations(&self, query: &DmConversationQuery) -> DmConversationPage {
        let mut rows: Vec<_> = self
            .threads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .iter()
            .map(|(id, thread)| DmConversation {
                id: id.clone(),
                kind: if id.starts_with("group:") {
                    DmConversationKind::Group
                } else {
                    DmConversationKind::Direct
                },
                participants: thread.participants.clone(),
                subject: None,
                unread: thread
                    .messages
                    .iter()
                    .filter(|m| m.status == DmMessageStatus::Received)
                    .count(),
                updated_at: thread.messages.last().map(|m| m.created_at),
            })
            .collect();
        rows.sort_by_key(|item| std::cmp::Reverse(item.updated_at));
        let (conversations, cursor) =
            page(&rows, query.cursor.as_deref(), query.limit.unwrap_or(50));
        DmConversationPage {
            conversations,
            cursor,
        }
    }

    /// Page a single thread in ascending creation order. The default limit is 100.
    pub fn messages(&self, query: &DmMessageQuery) -> DmMessagePage {
        let threads = self
            .threads
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let rows = threads
            .get(&query.conversation_id)
            .map(|t| t.messages.as_slice())
            .unwrap_or_default();
        let (messages, cursor) = page(rows, query.cursor.as_deref(), query.limit.unwrap_or(100));
        DmMessagePage { messages, cursor }
    }
}
