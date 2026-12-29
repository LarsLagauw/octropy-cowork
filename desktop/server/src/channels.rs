//! Channels and the messages in them. A channel is one document: its messages and reactions are
//! flat maps (message id, and "message emoji person"), so two computers writing at once merge
//! without one overwriting the other.

use anyhow::{Result, anyhow};
use cowork_core::{SpaceKind, now_ms};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::items;
use crate::data::{Data, Item, new_id};

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Message {
    pub id: String,
    /// Peer id.
    pub sender: String,
    pub content: String,
    pub created: u64,
    pub edited: Option<u64>,
    pub deleted: Option<u64>,
    /// The message this one replies to.
    pub thread: Option<String>,
    /// People and items the text mentions, as the page sent them (entity type and id).
    pub mentions: Vec<Value>,
    /// As the page sent them (entity type and id).
    pub attachments: Vec<Value>,
}

pub fn messages(data: &Data, channel: &str) -> Vec<Message> {
    let Ok(value) = data.store.read(channel, |doc| doc.get_map("messages").get_deep_value()) else {
        return Vec::new();
    };
    let value = serde_json::to_value(value).unwrap_or_default();
    let mut all: Vec<Message> = value
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(_, m)| serde_json::from_value(m.clone()).ok())
        .collect();
    all.sort_by(|a, b| (a.created, &a.id).cmp(&(b.created, &b.id)));
    all
}

pub fn message(data: &Data, channel: &str, id: &str) -> Option<Message> {
    messages(data, channel).into_iter().find(|m| m.id == id)
}

pub fn save(data: &Data, channel: &str, message: &Message) -> Result<()> {
    let value = serde_json::to_value(message)?;
    data.store.write(channel, |doc| {
        doc.get_map("messages").insert(&message.id, loro::LoroValue::from(value))?;
        Ok(())
    })
}

/// Writes a new message of this person.
pub fn post(
    data: &Data,
    channel: &str,
    content: String,
    thread: Option<String>,
    mentions: Vec<Value>,
    attachments: Vec<Value>,
    id: Option<String>,
) -> Result<Message> {
    let space = data.item(channel).ok_or_else(|| anyhow!("nothing to write on"))?.space;
    // What a message attaches or mentions has to reach those who read it.
    let mut attachments = attachments;
    for attached in &mut attachments {
        let Some(id) = attached["entity_id"].as_str().map(str::to_owned) else { continue };
        let sent = items::hand_over(data, &id, &space, true)?;
        attached["entity_id"] = json!(sent);
    }
    for mention in &mentions {
        if let Some(id) = mention["entity_id"].as_str() {
            items::hand_over(data, id, &space, false)?;
        }
    }
    let message = Message {
        id: id.filter(|id| cowork_core::store::check_id(id).is_ok()).unwrap_or_else(new_id),
        sender: data.me().0,
        content,
        created: now_ms(),
        thread,
        mentions,
        attachments,
        ..Default::default()
    };
    save(data, channel, &message)?;
    Ok(message)
}

/// emoji to the peers who reacted with it, for one message.
pub fn reactions(data: &Data, channel: &str) -> Vec<(String, String, String)> {
    let Ok(value) = data.store.read(channel, |doc| doc.get_map("reactions").get_deep_value()) else {
        return Vec::new();
    };
    let value = serde_json::to_value(value).unwrap_or_default();
    value
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(_, on)| **on == json!(true))
        .filter_map(|(key, _)| {
            let mut parts = key.splitn(3, '\u{1}');
            Some((parts.next()?.to_owned(), parts.next()?.to_owned(), parts.next()?.to_owned()))
        })
        .collect()
}

pub fn react(data: &Data, channel: &str, message: &str, emoji: &str, on: bool) -> Result<()> {
    let key = format!("{message}\u{1}{emoji}\u{1}{}", data.me().0);
    data.store.write(channel, |doc| {
        let map = doc.get_map("reactions");
        if on {
            map.insert(&key, true)?;
        } else {
            map.delete(&key)?;
        }
        Ok(())
    })
}

/// `public`, `private`, `team` or `direct_message`.
pub fn channel_type(data: &Data, item: &Item) -> String {
    match data.store.space(&item.space).map(|s| s.kind) {
        Some(SpaceKind::Direct) => "direct_message".into(),
        _ => item.text("channelType").unwrap_or("private").to_owned(),
    }
}

/// Peer id and role of everyone in the channel: the members of its space.
pub fn participants(data: &Data, item: &Item) -> Vec<(String, &'static str)> {
    let me = data.me().0;
    let owner = item.text("owner").unwrap_or_default();
    match data.store.space(&item.space) {
        Some(space) if space.kind != SpaceKind::Personal => space
            .members
            .into_keys()
            .map(|id| {
                let role = if id == owner { "owner" } else { "member" };
                (id, role)
            })
            .collect(),
        _ => vec![(me, "owner")],
    }
}

/// The state of one discussion (a root message and its replies): resolved, where it is anchored.
pub fn thread(data: &Data, channel: &str, root: &str) -> Value {
    data.store
        .read(channel, |doc| doc.get_map("threads").get(root).map(|v| v.get_deep_value()))
        .ok()
        .flatten()
        .and_then(|v| serde_json::to_value(v).ok())
        .unwrap_or_else(|| json!({}))
}

pub fn set_thread(data: &Data, channel: &str, root: &str, key: &str, value: Value) -> Result<()> {
    let mut state = thread(data, channel, root);
    state[key] = value;
    state["updated"] = json!(now_ms());
    data.store.write(channel, |doc| {
        doc.get_map("threads").insert(root, loro::LoroValue::from(state))?;
        Ok(())
    })
}
