//! Notifications are not stored: they follow from what is there (a message to you, a mention, a
//! reply to you, a task given to you). Only what you did with them (seen, done) is kept.

use std::collections::HashSet;

use cowork_core::{SpaceKind, peer_of};
use serde_json::{Value, json};

use crate::channels;
use crate::data::Data;
use crate::properties::ASSIGNEES;

#[derive(Debug, Clone)]
pub struct Notification {
    pub id: String,
    pub event: &'static str,
    pub entity_type: &'static str,
    pub entity_id: String,
    pub created: u64,
    /// Peer id.
    pub sender: String,
    /// `UNSEEN`, `SEEN` or `DONE`.
    pub state: &'static str,
    /// The upstream metadata object, with its GraphQL type name.
    pub metadata: Value,
}

/// Every notification this person has, newest first.
pub fn all(data: &Data) -> Vec<Notification> {
    let me = data.me().0;
    let seen = data.states("seen");
    let done = data.states("done");
    let read = data.states("read");
    let state = |id: &str, entity: &str, created: u64| {
        if done.contains_key(id) {
            "DONE"
        } else if seen.contains_key(id)
            || read.get(entity).and_then(Value::as_u64).is_some_and(|at| at >= created)
        {
            "SEEN"
        } else {
            "UNSEEN"
        }
    };
    let mut out = Vec::new();
    for channel in data.items(&["channel"]) {
        let messages = channels::messages(data, &channel.id);
        let direct =
            data.store.space(&channel.space).is_some_and(|s| s.kind == SpaceKind::Direct);
        let mine: HashSet<&str> = messages
            .iter()
            .filter(|m| m.sender == me)
            .flat_map(|m| [Some(m.id.as_str()), m.thread.as_deref()])
            .flatten()
            .collect();
        for m in messages.iter().filter(|m| m.sender != me && m.deleted.is_none()) {
            let mentioned = m
                .mentions
                .iter()
                .any(|x| peer_of(x["entity_id"].as_str().unwrap_or_default()) == me);
            let replied = m.thread.as_deref().is_some_and(|t| mine.contains(t));
            let (event, typename) = if mentioned {
                ("channel_mention", "GraphqlChannelMentionMetadata")
            } else if replied {
                ("channel_message_reply", "GraphqlChannelReplyMetadata")
            } else if direct {
                ("channel_message_send", "GraphqlChannelMessageSendMetadata")
            } else {
                continue;
            };
            let id = format!("n-{}", m.id);
            let name = data.name_of(&m.sender);
            out.push(Notification {
                state: state(&id, &channel.id, m.created),
                id,
                event,
                entity_type: "CHANNEL",
                entity_id: channel.id.clone(),
                created: m.created,
                sender: m.sender.clone(),
                metadata: json!({
                    "__typename": typename,
                    "sender": cowork_core::user_id(&m.sender),
                    "senderDisplayName": name,
                    "messageContent": m.content,
                    "messageId": m.id,
                    "threadId": m.thread,
                    "hasAttachments": !m.attachments.is_empty(),
                    "channelType": if direct { "DIRECT_MESSAGE" } else { "PRIVATE" },
                    "channelName": channel.text("name").unwrap_or(&name),
                }),
            });
        }
    }
    for task in data.items(&["task"]) {
        let owner = task.text("owner").unwrap_or_default().to_owned();
        let assigned = task
            .props()
            .get(ASSIGNEES)
            .and_then(|v| v["value"].as_array())
            .is_some_and(|a| a.iter().any(|r| peer_of(r["entity_id"].as_str().unwrap_or_default()) == me));
        if !assigned || owner == me || task.trashed().is_some() {
            continue;
        }
        let id = format!("n-task-{}", task.id);
        let created = task.updated();
        out.push(Notification {
            state: state(&id, &task.id, created),
            id,
            event: "task_assigned",
            entity_type: "DOCUMENT",
            entity_id: task.id.clone(),
            created,
            sender: owner.clone(),
            metadata: json!({
                "__typename": "GraphqlTaskAssignedMetadata",
                "taskId": task.id,
                "taskName": task.name(),
                "assignedBy": cowork_core::user_id(&owner),
            }),
        });
    }
    out.sort_by(|a, b| b.created.cmp(&a.created));
    out
}
