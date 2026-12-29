//! The search view and the command menu's search, over what is on this computer: names, the text
//! of documents and tasks, messages. Every word typed has to appear.

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Query, State};
use axum::routing::post;
use cowork_core::user_id;
use serde_json::{Value, json};

use crate::data::{Data, Item, time};
use crate::soup::View;
use crate::{Answer, Shared, body, channels, documents, ok};

/// The id upstream asks for when it wants none of a kind.
const NONE: &str = "00000000-0000-0000-0000-000000000000";

#[derive(serde::Deserialize)]
struct Page {
    page_size: Option<usize>,
    cursor: Option<String>,
}

struct Words(Vec<String>);

impl Words {
    fn all_in(&self, text: &str) -> bool {
        let lower = text.to_lowercase();
        self.0.iter().all(|w| lower.contains(w))
    }

    /// The text around the first match, every match marked the way the page reads it.
    fn mark(&self, text: &str) -> String {
        let chars: Vec<char> = text.chars().collect();
        // Character by character, so that positions stay those of the original.
        let lower: Vec<char> = chars.iter().map(|c| c.to_lowercase().next().unwrap_or(*c)).collect();
        let needles: Vec<Vec<char>> = self.0.iter().map(|w| w.chars().collect()).collect();
        let at = |i: usize| needles.iter().filter(|n| !n.is_empty() && lower[i..].starts_with(n)).map(Vec::len).max();
        let first = (0..lower.len()).find(|i| at(*i).is_some()).unwrap_or(0);
        let (from, to) = (first.saturating_sub(60), (first + 160).min(chars.len()));
        let mut out = String::new();
        let mut i = from;
        while i < to {
            match at(i) {
                Some(length) => {
                    out.push_str("<cowork_em>");
                    out.extend(&chars[i..i + length]);
                    out.push_str("</cowork_em>");
                    i += length;
                }
                None => {
                    out.push(if chars[i] == '\n' { ' ' } else { chars[i] });
                    i += 1;
                }
            }
        }
        out
    }
}

/// The kinds a `type:` in the query narrows the search to.
fn kind_named(word: &str) -> Option<&'static str> {
    Some(match word {
        "doc" | "docs" | "document" | "documents" => "document",
        "task" | "tasks" => "task",
        "channel" | "channels" => "channel",
        "call" | "calls" => "call",
        "folder" | "folders" => "folder",
        "file" | "files" => "file",
        _ => return None,
    })
}

fn list<'a>(filters: &'a Value, group: &str, key: &str) -> Vec<&'a str> {
    filters[group][key].as_array().into_iter().flatten().filter_map(Value::as_str).collect()
}

/// Whether the request's filters leave room for this item.
fn wanted(filters: &Value, item: &Item) -> bool {
    let (group, id_key) = match item.kind.as_str() {
        "channel" => ("channel_filters", "channel_ids"),
        "folder" => ("project_filters", "project_ids"),
        "call" => ("call_filters", "call_ids"),
        _ => ("document_filters", "document_ids"),
    };
    let ids = list(filters, group, id_key);
    if ids == [NONE] {
        return false;
    }
    match group {
        "document_filters" => {
            let types = list(filters, group, "file_types");
            let subs = list(filters, group, "sub_types");
            let folders = list(filters, group, "project_ids");
            (ids.is_empty() || ids.contains(&item.id.as_str()))
                && (types.is_empty() || item.text("fileType").is_some_and(|t| types.contains(&t)))
                && (subs.is_empty() || (item.kind == "task" && subs.contains(&"task")))
                && (folders.is_empty() || item.parent().is_some_and(|p| folders.contains(&p)))
        }
        "call_filters" => {
            let channels = list(filters, group, "channel_ids");
            channels != [NONE]
        }
        _ => ids.is_empty() || ids.contains(&item.id.as_str()),
    }
}

fn found(data: &Data, request: &Value) -> Vec<(u64, Value)> {
    let filters = &request["filters"];
    let mut words = Vec::new();
    let mut kinds = Vec::new();
    for word in request["query"].as_str().unwrap_or_default().split_whitespace() {
        let word = word.trim_matches('"').to_lowercase();
        match word.split_once(':') {
            Some(("type", named)) => kinds.extend(kind_named(named)),
            _ => words.push(word),
        }
    }
    let words = Words(words);
    if words.0.is_empty() {
        return Vec::new();
    }
    let on = request["search_on"].as_str().unwrap_or("content");
    let (in_names, in_text) = (on != "content", on != "name");
    let view = View::new(data);
    let mut out = Vec::new();
    for item in data.items(&["document", "task", "file", "folder", "channel", "call"]) {
        if item.trashed().is_some() || !wanted(filters, &item) {
            continue;
        }
        if !kinds.is_empty() && !kinds.contains(&item.kind.as_str()) {
            continue;
        }
        let name = if item.kind == "channel" { view.channel_name(&item) } else { item.name().to_owned() };
        let name_hit = in_names && words.all_in(&name);
        let owner = item.owner();
        let created = time(item.created);
        let updated = time(item.updated());
        match item.kind.as_str() {
            "channel" => {
                let kind = channels::channel_type(data, &item);
                if name_hit {
                    out.push((item.updated(), json!({
                        "type": "channel", "id": item.id, "channel_id": item.id, "channel_type": kind,
                        "owner_id": owner, "highlight": { "name": words.mark(&name) },
                        "metadata": { "created_at": created, "updated_at": updated },
                    })));
                }
            }
            "folder" => {
                if name_hit {
                    out.push((item.updated(), json!({
                        "type": "project", "id": item.id, "name": name, "owner_id": owner,
                        "created_at": created, "updated_at": updated,
                        "project_search_results": [{ "highlight": { "name": words.mark(&name) } }],
                        "metadata": { "created_at": created, "updated_at": updated, "parent_project_id": item.parent() },
                    })));
                }
            }
            "call" => {
                if name_hit {
                    let record = item.meta.get("record").cloned().unwrap_or_default();
                    out.push((item.created, json!({
                        "type": "call", "id": item.id, "call_id": item.id, "name": name, "owner_id": owner,
                        "channel_id": record["channelId"], "participant_ids": [], "call_search_results": [],
                    })));
                }
            }
            _ => {
                let text = (in_text && item.kind != "file").then(|| documents::markdown(data, &item.id));
                let text_hit = text.as_deref().filter(|t| words.all_in(t));
                if name_hit || text_hit.is_some() {
                    let results: Vec<Value> = text_hit
                        .map(|t| json!({ "highlight": { "content": [words.mark(t)] } }))
                        .into_iter()
                        .collect();
                    out.push((item.updated(), json!({
                        "type": "document", "id": item.id, "document_id": item.id, "name": name,
                        "document_name": name, "owner_id": owner, "file_type": item.text("fileType"),
                        "sub_type": (item.kind == "task").then_some("task"),
                        "document_search_results": results,
                        "metadata": {
                            "created_at": created, "updated_at": updated, "project_id": item.parent(),
                            "viewed_at": view.viewed(&item.id).map(time),
                        },
                    })));
                }
            }
        }
        // Messages: in channels, and in the discussion under a document or task.
        if !in_text || item.kind != "channel" {
            continue;
        }
        for m in channels::messages(data, &item.id) {
            if m.deleted.is_some() || !words.all_in(&m.content) {
                continue;
            }
            let at = time(m.created);
            out.push((m.created, json!({
                "type": "channelMessage", "id": item.id, "channel_id": item.id, "channel_name": name,
                "channel_type": channels::channel_type(data, &item), "message_id": m.id,
                "thread_id": m.thread, "sender_id": user_id(&m.sender), "owner_id": null,
                "created_at": at, "updated_at": at, "highlight": { "content": [words.mark(&m.content)] },
            })));
        }
    }
    out.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
    out
}

async fn search(State(server): State<Shared>, Query(page): Query<Page>, bytes: Bytes) -> Answer {
    let size = page.page_size.unwrap_or(50).clamp(1, 200);
    let offset: usize = page.cursor.and_then(|c| c.parse().ok()).unwrap_or(0);
    let all = found(&server.data, &body(&bytes));
    let next = (offset + size < all.len()).then(|| (offset + size).to_string());
    let results: Vec<Value> = all.into_iter().skip(offset).take(size).map(|(_, r)| r).collect();
    ok(json!({ "results": results, "next_cursor": next }))
}

pub(crate) fn router() -> Router<Shared> {
    Router::new().route("/dss/search", post(search))
}

#[cfg(test)]
mod tests {
    use super::Words;

    #[test]
    fn marks_each_word_around_the_first() {
        let words = Words(vec!["plan".into(), "éte".into()]);
        assert!(words.all_in("Plan for été: ÉTE"));
        assert_eq!(words.mark("the Plan\nnow"), "the <cowork_em>Plan</cowork_em> now");
    }
}
