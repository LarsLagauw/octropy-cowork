//! Channels, direct messages and the discussions on documents and tasks: upstream's messages and
//! channels APIs. A watcher tells the open page about every message that appears or changes,
//! whoever wrote it (this page, an agent, or a friend).

use std::collections::{BTreeSet, HashMap};

use anyhow::anyhow;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::routing::{delete, get, patch, post};
use axum::Router;
use cowork_core::{SpaceKind, now_ms, peer_of, user_id};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::account::team_space;
use crate::channels::{self, Message};
use crate::data::{Data, Item, PERSONAL, new_id, parse_time, time};
use crate::soup::View;
use crate::{done, Answer, Fail, Shared, body, gateway, ok};

fn parent_of(item: &Item) -> Value {
    let kind = if item.kind == "channel" { "channel" } else { "document" };
    json!({ "type": kind, "id": item.id })
}

/// Everyone who reacted, by emoji, for each message.
fn counted(data: &Data, item: &Item) -> HashMap<String, Vec<Value>> {
    let mut by_message: HashMap<String, Vec<(String, BTreeSet<String>)>> = HashMap::new();
    for (message, emoji, peer) in channels::reactions(data, &item.id) {
        let list = by_message.entry(message).or_default();
        match list.iter_mut().find(|(e, _)| *e == emoji) {
            Some((_, users)) => {
                users.insert(user_id(&peer));
            }
            None => list.push((emoji, BTreeSet::from([user_id(&peer)]))),
        }
    }
    by_message
        .into_iter()
        .map(|(id, list)| {
            let list = list.into_iter().map(|(emoji, users)| json!({ "emoji": emoji, "users": users })).collect();
            (id, list)
        })
        .collect()
}

fn message_json(item: &Item, m: &Message, reactions: &HashMap<String, Vec<Value>>) -> Value {
    let gone = m.deleted.is_some();
    let attachments: Vec<Value> = m
        .attachments
        .iter()
        .filter(|_| !gone)
        .map(|a| {
            let mut a = a.clone();
            a["created_at"] = json!(time(m.created));
            if a["id"].is_null() {
                a["id"] = json!(format!("{}-{}", m.id, a["entity_id"].as_str().unwrap_or_default()));
            }
            a
        })
        .collect();
    json!({
        "id": m.id,
        "parent": parent_of(item),
        "sender_id": user_id(&m.sender),
        "content": if gone { "" } else { m.content.as_str() },
        "created_at": time(m.created),
        "updated_at": time(m.edited.or(m.deleted).unwrap_or(m.created)),
        "edited_at": m.edited.map(time),
        "deleted_at": m.deleted.map(time),
        "thread_id": m.thread,
        "attachments": attachments,
        "mentions": if gone { json!([]) } else { json!(m.mentions) },
        "reactions": reactions.get(&m.id).cloned().unwrap_or_default(),
        "kind": "message",
    })
}

/// Everything about one item's conversation, read once.
struct Talk {
    item: Item,
    messages: Vec<Message>,
    reactions: HashMap<String, Vec<Value>>,
}

impl Talk {
    fn read(data: &Data, id: &str) -> Result<Talk, Fail> {
        let item = data.item(id).ok_or_else(Fail::not_found)?;
        let messages = channels::messages(data, id);
        let reactions = counted(data, &item);
        Ok(Talk { item, messages, reactions })
    }

    fn json(&self, m: &Message) -> Value {
        message_json(&self.item, m, &self.reactions)
    }

    fn find(&self, id: &str) -> Result<&Message, Fail> {
        self.messages.iter().find(|m| m.id == id).ok_or_else(Fail::not_found)
    }

    fn replies<'a>(&'a self, root: &'a str) -> impl Iterator<Item = &'a Message> {
        self.messages.iter().filter(move |m| m.thread.as_deref() == Some(root))
    }

    fn state(&self, data: &Data, root: &Message) -> Value {
        let kept = channels::thread(data, &self.item.id, &root.id);
        let updated = kept["updated"].as_u64().unwrap_or(root.created);
        json!({
            "root_id": root.id,
            "user_id": user_id(&root.sender),
            "created_at": time(root.created),
            "updated_at": time(updated),
            "resolved": kept["resolved"].as_bool().unwrap_or(false),
            "anchor": kept["anchor"],
            "deleted_at": kept["deleted"].as_u64().map(time),
        })
    }

    /// A root message as the list shows it: with its discussion's state and latest replies.
    fn list_item(&self, data: &Data, root: &Message) -> Value {
        let replies: Vec<&Message> = self.replies(&root.id).filter(|m| m.deleted.is_none()).collect();
        let mut out = self.json(root);
        out["state"] = self.state(data, root);
        out["thread"] = json!({
            "reply_count": replies.len(),
            "latest_reply_at": replies.last().map(|m| time(m.created)),
            "preview": replies.iter().rev().take(3).rev().map(|m| self.json(m)).collect::<Vec<_>>(),
        });
        out
    }
}

#[derive(Deserialize)]
struct Selection {
    selection: Option<String>,
}

/// One page of root messages, newest first, with the cursors to the pages beside it.
fn page<'a>(data: &Data, talk: &'a Talk, selection: &Value) -> (Vec<&'a Message>, Value, Value) {
    let limit = selection["limit"].as_u64().unwrap_or(50).clamp(1, 100) as usize;
    let with_deleted = selection["include_deleted_threads"] == true;
    let wanted: Option<Vec<&str>> =
        selection["ids"].as_array().map(|ids| ids.iter().filter_map(Value::as_str).collect());
    let roots: Vec<&Message> = talk
        .messages
        .iter()
        .rev()
        .filter(|m| m.thread.is_none())
        .filter(|m| wanted.as_ref().is_none_or(|w| w.contains(&m.id.as_str())))
        .filter(|m| {
            let kept = channels::thread(data, &talk.item.id, &m.id);
            if let Some(anchored) = selection["anchored"].as_bool()
                && anchored == kept["anchor"].is_null()
            {
                return false;
            }
            with_deleted
                || (kept["deleted"].is_null()
                    && (m.deleted.is_none() || talk.replies(&m.id).any(|r| r.deleted.is_none())))
        })
        .collect();
    let at = |m: &Message| (m.created, m.id.clone());
    let cursor = selection["cursor"]["created_at"]
        .as_str()
        .and_then(parse_time)
        .map(|t| (t, selection["cursor"]["id"].as_str().unwrap_or_default().to_owned()));
    let around = selection["around"].as_str().and_then(|id| {
        let root = talk.messages.iter().find(|m| m.id == id).map(|m| m.thread.as_deref().unwrap_or(&m.id))?;
        roots.iter().position(|m| m.id == root)
    });
    // `roots` runs newest to oldest; the page is the slice from `start` to `end`.
    let (start, end) = match (around, cursor) {
        (Some(position), _) => {
            let start = position.saturating_sub(limit / 2);
            (start, (start + limit).min(roots.len()))
        }
        (None, Some(cursor)) if selection["direction"] == "newer" => {
            let end = roots.iter().position(|m| at(m) <= cursor).unwrap_or(roots.len());
            (end.saturating_sub(limit), end)
        }
        (None, Some(cursor)) => {
            let start = roots.iter().position(|m| at(m) < cursor).unwrap_or(roots.len());
            (start, (start + limit).min(roots.len()))
        }
        (None, None) => (0, limit.min(roots.len())),
    };
    let cursor_of = |m: &&Message| json!({ "created_at": time(m.created), "id": m.id });
    let slice = roots[start..end].to_vec();
    let next = if end < roots.len() { slice.last().map(cursor_of).unwrap_or_default() } else { Value::Null };
    let previous = if start > 0 { slice.first().map(cursor_of).unwrap_or_default() } else { Value::Null };
    (slice, next, previous)
}

async fn list(State(server): State<Shared>, Path((_, id)): Path<(String, String)>, Query(q): Query<Selection>) -> Answer {
    let data = &server.data;
    let talk = Talk::read(data, &id)?;
    let selection: Value = q.selection.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    let (roots, next, previous) = page(data, &talk, &selection);
    let items: Vec<Value> = roots.iter().map(|m| talk.list_item(data, m)).collect();
    ok(json!({ "items": items, "next_cursor": next, "previous_cursor": previous }))
}

async fn timeline(State(server): State<Shared>, Path((_, id)): Path<(String, String)>, Query(q): Query<Selection>) -> Answer {
    let data = &server.data;
    let talk = Talk::read(data, &id)?;
    let selection: Value = q.selection.and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    let (roots, next, previous) = page(data, &talk, &selection);
    let entries: Vec<Value> = roots
        .iter()
        .map(|m| json!({ "type": "message", "message": talk.list_item(data, m) }))
        .collect();
    ok(json!({ "entries": entries, "next_cursor": next, "previous_cursor": previous }))
}

async fn one(State(server): State<Shared>, Path((_, id, message)): Path<(String, String, String)>) -> Answer {
    let talk = Talk::read(&server.data, &id)?;
    ok(talk.json(talk.find(&message)?))
}

async fn thread(State(server): State<Shared>, Path((_, id, root)): Path<(String, String, String)>) -> Answer {
    let data = &server.data;
    let talk = Talk::read(data, &id)?;
    let first = talk.find(&root)?;
    let replies: Vec<Value> = talk.replies(&root).map(|m| talk.json(m)).collect();
    ok(json!({ "root": talk.json(first), "replies": replies, "state": talk.state(data, first) }))
}

fn list_of(value: &Value) -> Vec<Value> {
    value.as_array().cloned().unwrap_or_default()
}

async fn post_message(State(server): State<Shared>, Path((_, id)): Path<(String, String)>, bytes: Bytes) -> Answer {
    let data = &server.data;
    let request = body(&bytes);
    let thread = request["thread_id"].as_str().filter(|t| !t.is_empty()).map(str::to_owned);
    let message = channels::post(
        data,
        &id,
        request["content"].as_str().unwrap_or_default().to_owned(),
        thread,
        list_of(&request["mentions"]),
        list_of(&request["attachments"]),
        request["id"].as_str().map(str::to_owned),
    )?;
    if !request["anchor"].is_null() {
        channels::set_thread(data, &id, &message.id, "anchor", request["anchor"].clone())?;
    }
    // What this person wrote, they have read.
    data.set_state("read", &id, json!(now_ms()))?;
    let talk = Talk::read(data, &id)?;
    ok(talk.json(&message))
}

/// Loads one of this person's own messages for a change.
fn own(data: &Data, channel: &str, id: &str) -> Result<Message, Fail> {
    data.item(channel).ok_or_else(Fail::not_found)?;
    let message = channels::message(data, channel, id).ok_or_else(Fail::not_found)?;
    if message.sender != data.me().0 {
        return Err(Fail(axum::http::StatusCode::FORBIDDEN, "not your message".into()));
    }
    Ok(message)
}

async fn edit(State(server): State<Shared>, Path((_, id, message)): Path<(String, String, String)>, bytes: Bytes) -> Answer {
    let data = &server.data;
    let request = body(&bytes);
    let mut message = own(data, &id, &message)?;
    if let Some(content) = request["content"].as_str() {
        message.content = content.to_owned();
        message.edited = Some(now_ms());
    }
    if let Some(mentions) = request["mentions"].as_array() {
        message.mentions = mentions.clone();
    }
    let change = &request["attachments"];
    match change["type"].as_str() {
        Some("replace") => message.attachments = list_of(&change["value"]),
        Some("delta") => {
            let remove = list_of(&change["value"]["remove"]);
            let prefix = message.id.clone();
            message.attachments.retain(|a| {
                let shown = a["id"].as_str().map(str::to_owned).unwrap_or_else(|| {
                    format!("{prefix}-{}", a["entity_id"].as_str().unwrap_or_default())
                });
                !remove.iter().any(|r| r.as_str() == Some(&shown))
            });
            message.attachments.extend(list_of(&change["value"]["add"]));
        }
        _ => {}
    }
    channels::save(data, &id, &message)?;
    let talk = Talk::read(data, &id)?;
    ok(talk.json(&message))
}

async fn remove(State(server): State<Shared>, Path((_, id, message)): Path<(String, String, String)>) -> Answer {
    let data = &server.data;
    let mut message = own(data, &id, &message)?;
    message.deleted = Some(now_ms());
    message.content.clear();
    message.attachments.clear();
    message.mentions.clear();
    channels::save(data, &id, &message)?;
    let talk = Talk::read(data, &id)?;
    ok(talk.json(&message))
}

async fn react(State(server): State<Shared>, Path((_, id, message)): Path<(String, String, String)>, bytes: Bytes) -> Answer {
    let data = &server.data;
    let request = body(&bytes);
    let emoji = request["emoji"].as_str().ok_or_else(|| anyhow!("no emoji"))?;
    data.item(&id).ok_or_else(Fail::not_found)?;
    channels::react(data, &id, &message, emoji, request["add"] != false)?;
    let talk = Talk::read(data, &id)?;
    ok(talk.json(talk.find(&message)?))
}

async fn patch_thread(State(server): State<Shared>, Path((_, id, root)): Path<(String, String, String)>, bytes: Bytes) -> Answer {
    let data = &server.data;
    let request = body(&bytes);
    data.item(&id).ok_or_else(Fail::not_found)?;
    if let Some(resolved) = request["resolved"].as_bool() {
        channels::set_thread(data, &id, &root, "resolved", json!(resolved))?;
    }
    if request["detach_anchor"] == true {
        channels::set_thread(data, &id, &root, "anchor", Value::Null)?;
    }
    let talk = Talk::read(data, &id)?;
    ok(talk.state(data, talk.find(&root)?))
}

async fn delete_thread(State(server): State<Shared>, Path((_, id, root)): Path<(String, String, String)>) -> Answer {
    let data = &server.data;
    data.item(&id).ok_or_else(Fail::not_found)?;
    channels::set_thread(data, &id, &root, "deleted", json!(now_ms()))?;
    let talk = Talk::read(data, &id)?;
    ok(talk.state(data, talk.find(&root)?))
}

// ---- channels ----

/// A shared space for one group of people, made for one channel. Not a team: it is marked so.
fn group(data: &Data, name: &str, people: &[String]) -> anyhow::Result<String> {
    let id = new_id();
    let mut members = vec![data.me()];
    for person in people {
        let peer = peer_of(person).to_owned();
        let name = data.name_of(person);
        members.push((peer, name));
    }
    data.store.create_space(&id, name, SpaceKind::Team, &members)?;
    data.store.write(&id, |doc| Ok(doc.get_map("space").insert("group", true)?))?;
    Ok(id)
}

fn channel(data: &Data, space: &str, name: &str, channel_type: &str) -> anyhow::Result<String> {
    let id = new_id();
    data.create(&id, space, "channel", json!({ "name": name, "channelType": channel_type }))?;
    Ok(id)
}

/// A channel with these people: the team's, or private with a group of its own.
pub(crate) fn new_channel(data: &Data, name: &str, people: &[String], kind: &str) -> anyhow::Result<String> {
    let me = data.me().0;
    let others: Vec<String> = people.iter().filter(|p| peer_of(p) != me).cloned().collect();
    let (space, kind) = match team_space(data) {
        Some(team) if kind == "team" => (team.id, "team"),
        // Without a team or anybody else, the channel is the person's own until people are added.
        _ if others.is_empty() => (PERSONAL.to_owned(), "private"),
        _ => (group(data, name, &others)?, "private"),
    };
    channel(data, &space, name, kind)
}

async fn create_channel(State(server): State<Shared>, bytes: Bytes) -> Answer {
    let request = body(&bytes);
    let people: Vec<String> = list_of(&request["participants"])
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    let id = new_channel(
        &server.data,
        request["name"].as_str().unwrap_or_default(),
        &people,
        request["channel_type"].as_str().unwrap_or("private"),
    )?;
    ok(json!({ "id": id }))
}

pub(crate) fn direct(data: &Data, person: &str) -> anyhow::Result<(String, bool)> {
    let me = data.me();
    let peer = peer_of(person);
    if peer == me.0 {
        // A conversation with yourself: your own notes.
        let id = format!("self-{}", me.0).chars().take(120).collect::<String>();
        if data.store.meta(&id).is_some() {
            return Ok((id, false));
        }
        data.create(&id, PERSONAL, "channel", json!({ "name": "Notes to self", "channelType": "private" }))?;
        return Ok((id, true));
    }
    let space = cowork_sync::direct_id(&me.0, peer);
    let chat = format!("{space}-chat");
    let new = data.store.meta(&chat).is_none();
    let name = data.name_of(person);
    cowork_sync::spaces::ensure_direct(&data.store, (&me.0, &me.1), (peer, &name))?;
    Ok((chat, new))
}

async fn get_or_create_dm(State(server): State<Shared>, bytes: Bytes) -> Answer {
    let request = body(&bytes);
    let person = request["recipient_id"].as_str().ok_or_else(|| anyhow!("no recipient"))?;
    let (id, new) = direct(&server.data, person)?;
    ok(json!({ "channel_id": id, "action": if new { "create" } else { "get" } }))
}

async fn get_or_create_private(State(server): State<Shared>, bytes: Bytes) -> Answer {
    let data = &server.data;
    let request = body(&bytes);
    let me = data.me().0;
    let mut others: Vec<String> = list_of(&request["recipients"])
        .iter()
        .filter_map(Value::as_str)
        .filter(|p| peer_of(p) != me)
        .map(str::to_owned)
        .collect();
    others.sort();
    others.dedup();
    if let [person] = &others[..] {
        let (id, new) = direct(data, person)?;
        return ok(json!({ "channel_id": id, "action": if new { "create" } else { "get" } }));
    }
    let mut wanted: BTreeSet<String> = others.iter().map(|p| peer_of(p).to_owned()).collect();
    wanted.insert(me);
    let existing = data.items(&["channel"]).into_iter().find(|c| {
        c.name().is_empty()
            && channels::participants(data, c).into_iter().map(|p| p.0).collect::<BTreeSet<_>>() == wanted
    });
    if let Some(existing) = existing {
        return ok(json!({ "channel_id": existing.id, "action": "get" }));
    }
    let space = group(data, "", &others)?;
    ok(json!({ "channel_id": channel(data, &space, "", "private")?, "action": "create" }))
}

fn channel_item(data: &Data, id: &str) -> Result<Item, Fail> {
    data.item(id).filter(|c| c.kind == "channel").ok_or_else(Fail::not_found)
}

async fn patch_channel(State(server): State<Shared>, Path(id): Path<String>, bytes: Bytes) -> Answer {
    let data = &server.data;
    let request = body(&bytes);
    channel_item(data, &id)?;
    if let Some(name) = request["channel_name"].as_str() {
        data.update(&id, json!({ "name": name }))?;
    }
    ok(json!({ "message": "ok" }))
}

async fn participants(State(server): State<Shared>, Path(id): Path<String>) -> Answer {
    let data = &server.data;
    let item = channel_item(data, &id)?;
    let joined = time(item.created);
    let all: Vec<Value> = channels::participants(data, &item)
        .into_iter()
        .map(|(peer, role)| json!({ "channel_id": id, "user_id": user_id(&peer), "role": role, "joined_at": joined }))
        .collect();
    ok(json!(all))
}

async fn add_participants(State(server): State<Shared>, Path(id): Path<String>, bytes: Bytes) -> Answer {
    let data = &server.data;
    let request = body(&bytes);
    let item = channel_item(data, &id)?;
    let people: Vec<String> = list_of(&request["participants"]).iter().filter_map(Value::as_str).map(str::to_owned).collect();
    let space = data.store.space(&item.space).ok_or_else(Fail::not_found)?;
    match space.kind {
        SpaceKind::Personal => {
            let space = group(data, item.name(), &people)?;
            data.store.share(&id, &space)?;
        }
        SpaceKind::Team => {
            let names: Vec<(String, String)> = people.iter().map(|p| (peer_of(p).to_owned(), data.name_of(p))).collect();
            data.store.write(&item.space, |doc| {
                let members = doc.get_map("members");
                for (peer, name) in &names {
                    members.insert(peer, name.as_str())?;
                }
                Ok(())
            })?;
        }
        SpaceKind::Direct => return Err(Fail(axum::http::StatusCode::BAD_REQUEST, "a conversation between two people stays so".into())),
    }
    ok(json!({ "message": "ok" }))
}

/// Leaving or removing somebody: only for a channel with its own group, not for a team's.
async fn remove_participants(State(server): State<Shared>, Path(id): Path<String>, bytes: Bytes) -> Answer {
    let data = &server.data;
    let request = body(&bytes);
    let item = channel_item(data, &id)?;
    let people: Vec<String> = list_of(&request["participants"]).iter().filter_map(Value::as_str).map(|p| peer_of(p).to_owned()).collect();
    remove_members(data, &item, &people)?;
    ok(json!({ "message": "ok" }))
}

fn remove_members(data: &Data, item: &Item, people: &[String]) -> Result<(), Fail> {
    let grouped = data.store.read(&item.space, |doc| doc.get_map("space").get("group").is_some()).unwrap_or(false);
    if !grouped {
        return Err(Fail(axum::http::StatusCode::BAD_REQUEST, "everybody in the team is in its channels".into()));
    }
    data.store.write(&item.space, |doc| {
        let members = doc.get_map("members");
        for peer in people {
            members.delete(peer)?;
        }
        Ok(())
    })?;
    Ok(())
}

async fn leave(State(server): State<Shared>, Path(id): Path<String>) -> Answer {
    let data = &server.data;
    let item = channel_item(data, &id)?;
    remove_members(data, &item, &[data.me().0])?;
    ok(json!({ "message": "ok" }))
}

async fn attachments(State(server): State<Shared>, Path(id): Path<String>) -> Answer {
    let data = &server.data;
    let item = channel_item(data, &id)?;
    let channel = item.id.as_str();
    let items: Vec<Value> = channels::messages(data, channel)
        .iter()
        .rev()
        .filter(|m| m.deleted.is_none())
        .flat_map(|m| {
            m.attachments.iter().map(move |a| {
                json!({
                    "id": format!("{}-{}", m.id, a["entity_id"].as_str().unwrap_or_default()),
                    "channel_id": channel, "message_id": m.id, "sender_id": user_id(&m.sender),
                    "entity_type": a["entity_type"], "entity_id": a["entity_id"],
                    "width": a["width"], "height": a["height"], "created_at": time(m.created),
                })
            })
        })
        .collect();
    ok(json!({ "items": items, "next_cursor": null }))
}

/// Names for channels mentioned or linked elsewhere in the page.
async fn previews(State(server): State<Shared>, bytes: Bytes) -> Answer {
    let data = &server.data;
    let view = View::new(data);
    let previews: Vec<Value> = list_of(&body(&bytes)["channel_ids"])
        .iter()
        .filter_map(Value::as_str)
        .map(|id| match channel_item(data, id) {
            Ok(item) => json!({
                "type": "access", "channel_id": id, "channel_name": view.channel_name(&item),
                "channel_type": channels::channel_type(data, &item),
            }),
            Err(_) => json!({ "type": "does_not_exist", "channel_id": id }),
        })
        .collect();
    ok(json!({ "previews": previews }))
}

// ---- telling the page ----

/// What the page has been told about each message, so only changes are sent.
type Seen = HashMap<String, HashMap<String, (Message, Vec<Value>)>>;

fn current(data: &Data, id: &str) -> Option<(Item, HashMap<String, (Message, Vec<Value>)>)> {
    let item = data.item(id)?;
    let reactions = counted(data, &item);
    let now = channels::messages(data, id)
        .into_iter()
        .map(|m| {
            let r = reactions.get(&m.id).cloned().unwrap_or_default();
            (m.id.clone(), (m, r))
        })
        .collect();
    Some((item, now))
}

fn tell(server: &Shared, seen: &mut Seen, id: &str) {
    let Some((item, now)) = current(&server.data, id) else { return };
    if now.is_empty() && !seen.contains_key(id) {
        return;
    }
    let before = seen.insert(id.to_owned(), now.clone()).unwrap_or_default();
    let mut changed: Vec<_> = now.values().collect();
    changed.sort_by_key(|(m, _)| m.created);
    for (message, reactions) in changed {
        let change = match before.get(&message.id) {
            None => "posted",
            Some((old, _)) if old.deleted.is_none() && message.deleted.is_some() => "message_deleted",
            Some((old, _)) if old.content != message.content || old.attachments != message.attachments => "edited",
            Some((_, old)) if old != reactions => "reaction_changed",
            Some(_) => continue,
        };
        let by_id = HashMap::from([(message.id.clone(), reactions.clone())]);
        gateway::event(
            server,
            "message_update",
            json!({
                "actor": user_id(&message.sender),
                "parent": parent_of(&item),
                "change": {
                    "type": change,
                    "message": message_json(&item, message, &by_id),
                    "mentions": message.mentions,
                    "notification_policy": "normal",
                    "previous_attachments": [],
                    "added": true,
                    "emoji": "",
                },
            }),
        );
    }
}

/// Follows the store and tells the page about messages. Runs as long as the app.
pub async fn watch(server: Shared) {
    let mut changes = server.data.store.subscribe();
    let mut seen: Seen = server
        .data
        .items(&["channel", "document", "task", "file"])
        .into_iter()
        .filter_map(|item| {
            let (_, now) = current(&server.data, &item.id)?;
            (!now.is_empty()).then_some((item.id, now))
        })
        .collect();
    loop {
        match changes.recv().await {
            Ok(change) if crate::data::ITEM_KINDS.contains(&change.kind.as_str()) => {
                tell(&server, &mut seen, &change.doc);
            }
            Ok(_) => {}
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                let ids: Vec<String> = server.data.items(&["channel"]).into_iter().map(|c| c.id).collect();
                for id in ids {
                    tell(&server, &mut seen, &id);
                }
            }
            Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
        }
    }
}

pub fn router() -> Router<Shared> {
    Router::new()
        .route("/dss/messages/{kind}/{id}", get(list).post(post_message))
        .route("/dss/messages/{kind}/{id}/timeline", get(timeline))
        .route("/dss/messages/{kind}/{id}/typing", post(|| async { ok(json!({})) }))
        .route("/dss/messages/{kind}/{id}/items/{message}", get(one).patch(edit).delete(remove))
        .route("/dss/messages/{kind}/{id}/items/{message}/reactions", post(react))
        .route("/dss/messages/{kind}/{id}/threads/{root}", get(thread).patch(patch_thread).delete(delete_thread))
        .route("/dss/channels", post(create_channel))
        .route("/dss/channels/preview", post(previews))
        .route("/dss/channels/get_or_create_dm", post(get_or_create_dm))
        .route("/dss/channels/get_or_create_private", post(get_or_create_private))
        .route("/dss/channels/{id}", patch(patch_channel))
        .route("/dss/channels/{id}/participants", get(participants).post(add_participants).delete(remove_participants))
        .route("/dss/channels/{id}/leave", post(leave))
        .route("/dss/channels/{id}/attachments", get(attachments))
        .route("/dss/channels/{id}/bots", get(|| async { ok(json!([])) }))
        .route("/dss/channels/{id}/access-requests/mine", get(|| async { ok(json!(null)) }))
        .route(
            "/dss/channels/attachments/{kind}/{id}/references",
            get(|| async { ok(json!({ "references": [] })) }),
        )
        .route("/dss/channels/mentions", post(|| async { ok(json!({ "id": new_id() })) }))
        .route("/dss/channels/mentions/{id}", delete(|| async { ok(done()) }))
}
