//! MCP at `/mcp`: the person's agents (Claude Code, Claude Desktop, Codex, Cursor) read and do
//! what the person can in Cowork. The app's door lets a request in only with the agents' token.

use anyhow::{Result, anyhow, bail};
use axum::body::Bytes;
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use axum::{Json, Router};
use base64::Engine;
use cowork_core::{peer_of, user_id};
use serde_json::{Value, json};

use crate::account::{people, team_space};
use crate::data::{Data, ITEM_KINDS, Item, PERSONAL, new_id, parse_time, time};
use crate::documents::{self, New};
use crate::properties::{ASSIGNEES, Definitions, PRIORITY, STATUS};
use crate::{Shared, body, channels, databases, items, lexdoc, messaging};

const VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];
const DUE_DATE: &str = "00000001-0000-0000-0000-000000000004";
/// The most of a text file handed back in one answer.
const READ_CHARS: usize = 200_000;

const INSTRUCTIONS: &str = "Octropy Cowork is a shared workspace app; this server is the person's \
own copy, running on their computer. It holds documents and tasks (their text is markdown), \
files, folders, channels and direct messages, canvases and databases (read and change those with \
the database tools). Wherever a tool asks for an item give \
its id, or its name when no other item has it. Start with `about`, then `search` or `list_items`, \
then `read_item`. To change a document prefer `edit_document` (quote words as read_item showed \
them) over `write_document`, which replaces the whole text and drops formatting markdown cannot \
hold. What you write in a shared place (a team, a shared folder, a channel, a direct message) is \
seen by the other people there, under the person's name: send messages only when asked to.";

fn tool(name: &str, description: &str, reads: bool, properties: Value, required: &[&str]) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": { "type": "object", "properties": properties, "required": required },
        "annotations": { "readOnlyHint": reads, "openWorldHint": false },
    })
}

fn tools() -> Vec<Value> {
    let item = json!({ "type": "string", "description": "Item id, or its name when unique." });
    let text = |d: &str| json!({ "type": "string", "description": d });
    let number = json!({ "type": "integer", "minimum": 1 });
    let status = json!({ "type": "string", "enum": ["Backlog", "Not Started", "In Progress", "In Review", "Completed", "Canceled", "Duplicate"] });
    let priority = json!({ "type": "string", "enum": ["Low", "Medium", "High", "Urgent", "None"] });
    let due = text("Due date as YYYY-MM-DD, or empty to clear it.");
    let assignees = json!({ "type": "array", "items": { "type": "string" }, "description": "Names or ids of people; \"me\" is the person." });
    let folder = text("Folder id or name to put it in.");
    [
        tool("about", "Who the person is, the people they know, their team, and how much is here.", true, json!({}), &[]),
        tool("list_items", "Lists items, newest change first.", true, json!({
            "kind": { "type": "string", "enum": ["document", "task", "file", "folder", "channel", "call", "database"] },
            "folder": folder, "limit": number,
        }), &[]),
        tool("search", "Finds words in names, documents, tasks and messages.", true, json!({ "query": text("What to look for."), "limit": number }), &["query"]),
        tool("read_item", "Reads one item: a document or task as markdown (with its task fields), a channel's recent messages, a text file's text, a canvas as JSON, a folder's contents.", true, json!({ "item": item, "limit": number }), &["item"]),
        tool("create_document", "Writes a new document.", false, json!({ "name": text("Title."), "markdown": text("Its text."), "folder": folder }), &["name"]),
        tool("write_document", "Replaces the text of a document or task, or adds to its end.", false, json!({ "item": item, "markdown": text("Markdown."), "append": { "type": "boolean" } }), &["item", "markdown"]),
        tool("edit_document", "Replaces words that appear once in a document or task, keeping everything else.", false, json!({ "item": item, "old": text("Exact words now there."), "new": text("What to put instead.") }), &["item", "old", "new"]),
        tool("create_task", "Makes a task.", false, json!({ "name": text("Title."), "markdown": text("Details."), "status": status, "priority": priority, "due": due, "assignees": assignees, "folder": folder }), &["name"]),
        tool("update_task", "Changes a task's status, priority, due date, people or name.", false, json!({ "item": item, "status": status, "priority": priority, "due": due, "assignees": assignees, "name": text("New title.") }), &["item"]),
        tool("create_folder", "Makes a folder.", false, json!({ "name": text("Name."), "folder": folder }), &["name"]),
        tool("organize", "Renames an item, moves it, or moves it to the trash and back. Moving into a shared folder shares it, which cannot be undone.", false, json!({ "item": item, "name": text("New name."), "folder": text("Folder to move into; empty for the top."), "trashed": { "type": "boolean" } }), &["item"]),
        tool("upload_file", "Adds a file from text or base64 data.", false, json!({ "name": text("File name with its extension."), "text": text("Text content."), "base64": text("Or the bytes in base64."), "folder": folder }), &["name"]),
        tool("send_message", "Sends a message to a channel or a person. Other people see it.", false, json!({ "to": text("Channel id or name, or a person's name."), "text": text("The message, markdown."), "reply_to": text("Message id to answer in its thread.") }), &["to", "text"]),
        tool("react", "Adds or removes the person's emoji reaction on a message.", false, json!({ "channel": text("Channel id or name."), "message": text("Message id."), "emoji": text("The emoji."), "remove": { "type": "boolean" } }), &["channel", "message", "emoji"]),
        tool("create_channel", "Makes a channel, with people or for the whole team.", false, json!({ "name": text("Name."), "people": assignees, "team": { "type": "boolean" } }), &["name"]),
    ]
    .into_iter()
    .chain(databases::agents::tools(tool))
    .collect()
}

fn arg<'a>(args: &'a Value, name: &str) -> Option<&'a str> {
    args[name].as_str().filter(|s| !s.is_empty())
}

fn need<'a>(args: &'a Value, name: &str) -> Result<&'a str> {
    arg(args, name).ok_or_else(|| anyhow!("`{name}` is needed"))
}

/// An item by id or by a name only one has.
pub(crate) fn find(data: &Data, wanted: &str, kinds: &[&str]) -> Result<Item> {
    if let Some(item) = data.item(wanted).filter(|i| kinds.contains(&i.kind.as_str())) {
        return Ok(item);
    }
    let mut named: Vec<Item> = data
        .items(kinds)
        .into_iter()
        .filter(|i| i.trashed().is_none() && name_of(data, i).eq_ignore_ascii_case(wanted))
        .collect();
    match named.len() {
        1 => Ok(named.remove(0)),
        0 => bail!("nothing here is called {wanted:?}"),
        _ => bail!(
            "several items are called {wanted:?}; use an id: {}",
            named.iter().map(|i| i.id.as_str()).collect::<Vec<_>>().join(", ")
        ),
    }
}

pub(crate) fn folder_of(data: &Data, args: &Value) -> Result<Option<String>> {
    arg(args, "folder").map(|f| find(data, f, &["folder"]).map(|i| i.id)).transpose()
}

fn name_of(data: &Data, item: &Item) -> String {
    if item.kind == "channel" {
        crate::soup::View::new(data).channel_name(item)
    } else {
        item.name().to_owned()
    }
}

/// A person by "me", id or name.
pub(crate) fn person(data: &Data, wanted: &str) -> Result<String> {
    let all = people(data);
    if wanted.eq_ignore_ascii_case("me") {
        return Ok(data.me().0);
    }
    if let Some((id, _)) = all.iter().find(|(id, _)| id == peer_of(wanted)) {
        return Ok(id.clone());
    }
    let named: Vec<&String> = all
        .iter()
        .filter(|(_, name)| {
            name.eq_ignore_ascii_case(wanted)
                || name.split_whitespace().next().is_some_and(|f| f.eq_ignore_ascii_case(wanted))
        })
        .map(|(id, _)| id)
        .collect();
    match named[..] {
        [id] => Ok(id.clone()),
        [] => bail!("there is nobody called {wanted:?}; see `about`"),
        _ => bail!("more than one person is called {wanted:?}; use their id from `about`"),
    }
}

fn set_task_fields(data: &Data, id: &str, args: &Value) -> Result<()> {
    let definitions = Definitions::load(data);
    for (field, property) in [("status", STATUS), ("priority", PRIORITY)] {
        let Some(wanted) = arg(args, field) else { continue };
        let value = if wanted.eq_ignore_ascii_case("none") {
            Value::Null
        } else {
            let option = definitions.0[property]
                .options
                .iter()
                .find(|o| o.value.as_str().is_some_and(|v| v.eq_ignore_ascii_case(wanted)))
                .ok_or_else(|| anyhow!("there is no {field} {wanted:?}"))?;
            json!({ "type": "SelectOption", "value": [option.id] })
        };
        data.set_property(id, property, value)?;
    }
    if let Some(due) = args["due"].as_str() {
        let value = if due.is_empty() {
            Value::Null
        } else {
            let day = format!("{due}T00:00:00.000Z");
            let at = parse_time(&day).ok_or_else(|| anyhow!("`due` is YYYY-MM-DD"))?;
            json!({ "type": "Date", "value": time(at), "has_time": false })
        };
        data.set_property(id, DUE_DATE, value)?;
    }
    if let Some(list) = args["assignees"].as_array() {
        let references = list
            .iter()
            .filter_map(Value::as_str)
            .map(|p| Ok(json!({ "entity_id": user_id(&person(data, p)?), "entity_type": "USER" })))
            .collect::<Result<Vec<_>>>()?;
        let value = if references.is_empty() {
            Value::Null
        } else {
            json!({ "type": "EntityReference", "value": references })
        };
        data.set_property(id, ASSIGNEES, value)?;
    }
    Ok(())
}

/// What a list or search shows of an item.
fn summary(data: &Data, item: &Item) -> Value {
    let mut out = json!({
        "id": item.id, "kind": item.kind, "name": name_of(data, item),
        "updated": time(item.updated()), "shared": item.space != PERSONAL,
    });
    if let Some(folder) = item.parent().and_then(|p| data.item(p)) {
        out["folder"] = json!(folder.name());
    }
    if let Some(file_type) = item.text("fileType").filter(|_| item.kind == "file" || item.kind == "document") {
        out["type"] = json!(file_type);
    }
    if item.kind == "task" {
        let definitions = Definitions::load(data);
        let props = item.props();
        for (label, property) in [("status", STATUS), ("priority", PRIORITY)] {
            let chosen = props.get(property).and_then(|v| v["value"][0].as_str());
            if let Some(option) = chosen.and_then(|c| definitions.0[property].options.iter().find(|o| o.id == c)) {
                out[label] = option.value.clone();
            }
        }
        if let Some(due) = props.get(DUE_DATE).and_then(|v| v["value"].as_str()) {
            out["due"] = json!(&due[..10.min(due.len())]);
        }
        let assigned: Vec<String> = props
            .get(ASSIGNEES)
            .and_then(|v| v["value"].as_array())
            .into_iter()
            .flatten()
            .filter_map(|r| r["entity_id"].as_str())
            .map(|id| data.name_of(id))
            .collect();
        if !assigned.is_empty() {
            out["assignees"] = json!(assigned);
        }
    }
    out
}

fn message_line(data: &Data, m: &channels::Message) -> Value {
    json!({
        "id": m.id, "from": data.name_of(&user_id(&m.sender)), "at": time(m.created),
        "text": m.content, "reply_to": m.thread, "attachments": m.attachments.len(),
    })
}

fn read_item(data: &Data, args: &Value) -> Result<Value> {
    let item = find(data, need(args, "item")?, &ITEM_KINDS)?;
    let mut out = summary(data, &item);
    let limit = args["limit"].as_u64().unwrap_or(50).clamp(1, 500) as usize;
    match item.kind.as_str() {
        "folder" => {
            out["items"] = items::children(data, &item.id)
                .iter()
                .filter(|i| i.trashed().is_none())
                .map(|i| summary(data, i))
                .collect();
        }
        "channel" => {
            let all: Vec<_> = channels::messages(data, &item.id).into_iter().filter(|m| m.deleted.is_none()).collect();
            let skip = all.len().saturating_sub(limit);
            out["messages"] = all.iter().skip(skip).map(|m| message_line(data, m)).collect();
            out["older_messages"] = json!(skip);
        }
        "file" => {
            let facts = documents::file_facts(data, &item.id);
            out["size"] = facts["size"].clone();
            let hash = facts["hash"].as_str().unwrap_or_default();
            match data.store.blob(hash).ok().flatten().map(String::from_utf8) {
                Some(Ok(text)) => out["text"] = json!(text.chars().take(READ_CHARS).collect::<String>()),
                Some(Err(_)) => out["note"] = json!("not a text file"),
                None => out["note"] = json!("its bytes are not on this computer yet"),
            }
        }
        _ if item.text("fileType") == Some("canvas") => {
            out["canvas"] = data.store.json(&items::content_id(&item.id)).unwrap_or_default();
        }
        _ => {
            out["markdown"] = json!(documents::markdown(data, &item.id));
            let comments: Vec<Value> = channels::messages(data, &item.id)
                .iter()
                .filter(|m| m.deleted.is_none())
                .map(|m| message_line(data, m))
                .collect();
            if !comments.is_empty() {
                out["discussion"] = json!(comments);
            }
        }
    }
    Ok(out)
}

fn search(data: &Data, args: &Value) -> Result<Value> {
    let query = need(args, "query")?.to_lowercase();
    let limit = args["limit"].as_u64().unwrap_or(20).clamp(1, 100) as usize;
    let around = |text: &str| -> Option<String> {
        let at = text.to_lowercase().find(&query)?;
        // Byte positions of the lowercased text may differ: count characters instead.
        let skip = text.to_lowercase()[..at].chars().count().saturating_sub(60);
        Some(text.chars().skip(skip).take(200).collect())
    };
    let mut found = Vec::new();
    let mut all = data.items(&ITEM_KINDS);
    all.sort_by_key(|i| std::cmp::Reverse(i.updated()));
    for item in all.iter().filter(|i| i.trashed().is_none()) {
        if found.len() >= limit {
            break;
        }
        let in_name = name_of(data, item).to_lowercase().contains(&query);
        let in_text = matches!(item.kind.as_str(), "document" | "task")
            .then(|| around(&documents::markdown(data, &item.id)))
            .flatten();
        let messages: Vec<Value> = channels::messages(data, &item.id)
            .iter()
            .rev()
            .filter(|m| m.deleted.is_none() && m.content.to_lowercase().contains(&query))
            .take(5)
            .map(|m| message_line(data, m))
            .collect();
        if in_name || in_text.is_some() || !messages.is_empty() {
            let mut hit = summary(data, item);
            if let Some(text) = in_text {
                hit["text"] = json!(text);
            }
            if !messages.is_empty() {
                hit["messages"] = json!(messages);
            }
            found.push(hit);
        }
    }
    Ok(json!(found))
}

fn about(data: &Data) -> Value {
    let (me, name) = data.me();
    let mut counts = serde_json::Map::new();
    for kind in ITEM_KINDS {
        let n = data.items(&[kind]).iter().filter(|i| i.trashed().is_none()).count();
        if n > 0 {
            counts.insert(kind.into(), json!(n));
        }
    }
    json!({
        "me": { "id": me, "name": name },
        "people": people(data).into_iter().filter(|p| p.0 != me).map(|(id, name)| json!({ "id": id, "name": name })).collect::<Vec<_>>(),
        "team": team_space(data).map(|t| json!({ "name": t.name, "members": t.members.values().collect::<Vec<_>>() })),
        "counts": counts,
    })
}

/// The channel meant by `to`: a channel's id or name, or a person.
fn conversation(data: &Data, to: &str) -> Result<String> {
    match find(data, to, &["channel"]) {
        Ok(channel) => Ok(channel.id),
        Err(not_a_channel) => match person(data, to) {
            Ok(id) => Ok(messaging::direct(data, &user_id(&id))?.0),
            Err(_) => Err(not_a_channel),
        },
    }
}

fn call(server: &Shared, name: &str, args: &Value) -> Result<Value> {
    if let Some(done) = databases::agents::call(server, name, args) {
        return done;
    }
    let data = &server.data;
    Ok(match name {
        "about" => about(data),
        "list_items" => {
            let kinds: Vec<&str> = match arg(args, "kind") {
                Some(kind) => vec![kind],
                None => ITEM_KINDS.to_vec(),
            };
            let folder = folder_of(data, args)?;
            let mut all = data.items(&kinds);
            all.retain(|i| i.trashed().is_none() && (folder.is_none() || i.parent() == folder.as_deref()));
            all.sort_by_key(|i| std::cmp::Reverse(i.updated()));
            let limit = args["limit"].as_u64().unwrap_or(100).clamp(1, 1000) as usize;
            json!(all.iter().take(limit).map(|i| summary(data, i)).collect::<Vec<_>>())
        }
        "search" => search(data, args)?,
        "read_item" => read_item(data, args)?,
        "create_document" => {
            let folder = folder_of(data, args)?;
            let new = New { name: need(args, "name")?, file_type: "md", folder: folder.as_deref(), sub_type: None };
            let item = documents::create_text(data, "document", new, arg(args, "markdown").unwrap_or_default())?;
            summary(data, &item)
        }
        "write_document" => {
            let item = find(data, need(args, "item")?, &["document", "task"])?;
            let markdown = args["markdown"].as_str().ok_or_else(|| anyhow!("`markdown` is needed"))?;
            documents::write_markdown(data, &item.id, markdown, args["append"] == true)?;
            json!({ "written": item.id })
        }
        "edit_document" => {
            let item = find(data, need(args, "item")?, &["document", "task"])?;
            let old = need(args, "old")?;
            let new = args["new"].as_str().ok_or_else(|| anyhow!("`new` is needed"))?;
            let content = documents::ensure_content(data, &item.id)?;
            match data.store.write(&content, |doc| lexdoc::replace(doc, old, new))? {
                1 => {}
                0 => bail!("those words are not in one piece of this document; quote a shorter run of equal formatting from read_item"),
                n => bail!("those words appear {n} times; quote more of the sentence"),
            }
            data.update(&item.id, json!({}))?;
            json!({ "edited": item.id })
        }
        "create_task" => {
            let folder = folder_of(data, args)?;
            let new = New { name: need(args, "name")?, file_type: "md", folder: folder.as_deref(), sub_type: Some("task") };
            let item = documents::create_text(data, "task", new, arg(args, "markdown").unwrap_or_default())?;
            let mut fields = args.clone();
            if fields["status"].is_null() {
                fields["status"] = json!("Not Started");
            }
            set_task_fields(data, &item.id, &fields)?;
            // As in the app, a task starts out in the team.
            if folder.is_none() && let Some(team) = team_space(data) {
                items::share(data, &item.id, &team.id)?;
            }
            summary(data, &find(data, &item.id, &["task"])?)
        }
        "update_task" => {
            let item = find(data, need(args, "item")?, &["task"])?;
            set_task_fields(data, &item.id, args)?;
            if let Some(name) = arg(args, "name") {
                items::rename(data, &item.id, name)?;
            }
            summary(data, &find(data, &item.id, &["task"])?)
        }
        "create_folder" => {
            let folder = folder_of(data, args)?;
            let space = data.space_for_parent(folder.as_deref());
            let item = data.create(&new_id(), &space, "folder", json!({ "name": need(args, "name")?, "parent": folder }))?;
            summary(data, &item)
        }
        "organize" => {
            let item = find(data, need(args, "item")?, &ITEM_KINDS)?;
            if let Some(name) = arg(args, "name") {
                items::rename(data, &item.id, name)?;
            }
            if let Some(folder) = args["folder"].as_str() {
                let folder = (!folder.is_empty()).then(|| find(data, folder, &["folder"])).transpose()?;
                items::move_to(data, &item.id, folder.as_ref().map(|f| f.id.as_str()))?;
            }
            if let Some(trashed) = args["trashed"].as_bool() {
                items::trash(data, &item.id, trashed)?;
            }
            json!({ "changed": item.id })
        }
        "upload_file" => {
            let name = need(args, "name")?;
            let bytes = match arg(args, "base64") {
                Some(b) => base64::engine::general_purpose::STANDARD.decode(b.trim())?,
                None => args["text"].as_str().ok_or_else(|| anyhow!("give `text` or `base64`"))?.as_bytes().to_vec(),
            };
            let (stem, extension) = documents::split_name(name, "");
            let folder = folder_of(data, args)?;
            let space = data.space_for_parent(folder.as_deref());
            let id = new_id();
            let kind = if extension == "md" { "document" } else { "file" };
            data.create(&id, &space, kind, json!({ "name": stem, "fileType": (!extension.is_empty()).then_some(&extension), "parent": folder }))?;
            documents::keep(data, &id, &bytes)?;
            summary(data, &find(data, &id, &[kind])?)
        }
        "send_message" => {
            let channel = conversation(data, need(args, "to")?)?;
            let message = channels::post(
                data,
                &channel,
                need(args, "text")?.to_owned(),
                arg(args, "reply_to").map(str::to_owned),
                Vec::new(),
                Vec::new(),
                None,
            )?;
            json!({ "sent": message.id, "channel": channel })
        }
        "react" => {
            let channel = conversation(data, need(args, "channel")?)?;
            let message = need(args, "message")?;
            channels::message(data, &channel, message).ok_or_else(|| anyhow!("no such message"))?;
            channels::react(data, &channel, message, need(args, "emoji")?, args["remove"] != true)?;
            json!({ "done": true })
        }
        "create_channel" => {
            let others = args["people"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .map(|p| Ok(user_id(&person(data, p)?)))
                .collect::<Result<Vec<_>>>()?;
            let kind = if args["team"] == true { "team" } else { "private" };
            if kind == "team" && team_space(data).is_none() {
                bail!("there is no team yet; make one in Settings, Team");
            }
            json!({ "id": messaging::new_channel(data, need(args, "name")?, &others, kind)? })
        }
        other => bail!("there is no tool called {other}"),
    })
}

/// The answer to one message; `None` for a notification, which gets none.
fn answer(server: &Shared, message: &Value) -> Option<Value> {
    let id = message.get("id")?.clone();
    let method = message["method"].as_str().unwrap_or_default();
    let params = &message["params"];
    let result = match method {
        "initialize" => {
            let asked = params["protocolVersion"].as_str().filter(|v| VERSIONS.contains(v));
            json!({
                "protocolVersion": asked.unwrap_or(VERSIONS[0]),
                "capabilities": { "tools": { "listChanged": false } },
                "serverInfo": { "name": "cowork", "title": "Octropy Cowork", "version": env!("CARGO_PKG_VERSION") },
                "instructions": INSTRUCTIONS,
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({ "tools": tools() }),
        "tools/call" => {
            let name = params["name"].as_str().unwrap_or_default();
            let (text, failed) = match call(server, name, &params["arguments"]) {
                Ok(value) => (serde_json::to_string_pretty(&value).unwrap_or_default(), false),
                Err(e) => (e.to_string(), true),
            };
            json!({ "content": [{ "type": "text", "text": text }], "isError": failed })
        }
        _ => {
            return Some(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": "unknown method" } }));
        }
    };
    Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

async fn handle(State(server): State<Shared>, bytes: Bytes) -> Response {
    let message = body(&bytes);
    let answers: Vec<Value> = match &message {
        Value::Array(batch) => batch.iter().filter_map(|m| answer(&server, m)).collect(),
        Value::Object(_) => answer(&server, &message).into_iter().collect(),
        _ => {
            let error = json!({ "jsonrpc": "2.0", "id": null, "error": { "code": -32700, "message": "not JSON" } });
            return (StatusCode::BAD_REQUEST, Json(error)).into_response();
        }
    };
    match (message.is_array(), answers.len()) {
        (_, 0) => StatusCode::ACCEPTED.into_response(),
        (false, _) => Json(answers[0].clone()).into_response(),
        (true, _) => Json(answers).into_response(),
    }
}

pub fn router() -> Router<Shared> {
    Router::new().route("/mcp", post(handle))
}
