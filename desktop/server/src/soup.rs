//! "Soup" is upstream's name for its mixed item lists (inbox, drive, tasks, search). This turns
//! stored items into its GraphQL items, applies its filter trees and pages the result.

use std::collections::{HashMap, HashSet};

use anyhow::Result;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::Datelike;
use cowork_core::{SpaceKind, peer_of, user_id};
use serde_json::{Value, json};

use crate::channels::{self, Message};
use crate::data::{Data, Item, PERSONAL, parse_time, time};
use crate::notify::{self, Notification};
use crate::{databases, properties};

/// Everything a list needs to know once, instead of once per item.
pub struct View<'a> {
    pub data: &'a Data,
    pub me: String,
    favorites: HashSet<String>,
    viewed: HashMap<String, u64>,
    pub notifications: HashMap<String, Vec<Notification>>,
    definitions: properties::Definitions,
}

impl<'a> View<'a> {
    pub fn new(data: &'a Data) -> Self {
        let mut notifications: HashMap<String, Vec<Notification>> = HashMap::new();
        for n in notify::all(data) {
            notifications.entry(n.entity_id.clone()).or_default().push(n);
        }
        Self {
            data,
            me: data.my_user_id(),
            favorites: data.states("favorites").into_iter().map(|(k, _)| k).collect(),
            viewed: data
                .states("viewed")
                .into_iter()
                .filter_map(|(k, v)| Some((k, v.as_u64()?)))
                .collect(),
            notifications,
            definitions: properties::Definitions::load(data),
        }
    }

    pub fn viewed(&self, id: &str) -> Option<u64> {
        self.viewed.get(id).copied()
    }

    pub fn is_favorite(&self, id: &str) -> bool {
        self.favorites.contains(id)
    }

    /// The GraphQL `__typename` an item of this kind is served as.
    pub fn typename(kind: &str) -> &'static str {
        match kind {
            "folder" => "GraphqlSoupProject",
            "channel" => "GraphqlSoupChannel",
            "database" => "GraphqlSoupDatabase",
            "row" => "GraphqlSoupDatabaseRow",
            "call" => "GraphqlSoupCall",
            _ => "GraphqlSoupDocument",
        }
    }

    pub fn entity_type(kind: &str) -> &'static str {
        match kind {
            "folder" => "PROJECT",
            "channel" => "CHANNEL",
            "call" => "CALL",
            "database" => "DATABASE",
            "row" => "DATABASE_ROW",
            _ => "DOCUMENT",
        }
    }

    pub fn permission(&self, item: &Item) -> Value {
        let level = if item.owner() == self.me || item.space == PERSONAL { "OWNER" } else { "EDIT" };
        json!({ "__typename": "GraphqlAccessLevelPermission", "accessLevel": level })
    }

    pub fn item(&self, item: &Item) -> Value {
        if item.kind == "channel" {
            return self.channel(item);
        }
        if item.kind == "call" {
            return self.call(item);
        }
        if item.kind == "row" {
            return databases::row_item(item);
        }
        let owner = item.owner();
        let created = time(item.created);
        let updated = time(item.updated());
        let viewed = self.viewed(&item.id).map(time);
        let trashed = item.trashed().map(time);
        let properties = self.definitions.graphql(item);
        let sub_type = (item.kind == "task").then(|| {
            json!({ "__typename": "GraphqlTaskSubType", "isCompleted": properties::is_completed(item) })
        });
        json!({
            "__typename": Self::typename(&item.kind),
            "id": item.id,
            "entityType": Self::entity_type(&item.kind),
            "displayName": item.name(),
            "name": item.name(),
            "ownerId": owner,
            "ownerType": "USER",
            "fileType": item.text("fileType"),
            "projectId": item.parent(),
            "parentId": item.parent(),
            "createdAt": created,
            "updatedAt": updated,
            "viewedAt": viewed,
            "deletedAt": trashed,
            "appearance": item.meta.get("appearance"),
            "subType": sub_type,
            "metadata": {
                "ownerId": owner, "ownerType": "USER", "createdAt": created,
                "updatedAt": updated, "viewedAt": viewed, "deletedAt": trashed,
            },
            "properties": properties,
            "isFavorited": self.is_favorite(&item.id),
            "viewerPermission": self.permission(item),
        })
    }

    /// A finished or running call, as the calls list shows it.
    fn call(&self, item: &Item) -> Value {
        let record = item.meta.get("record").cloned().unwrap_or_default();
        let channel = record["channelId"].as_str().unwrap_or_default();
        let name = self
            .data
            .item(channel)
            .map(|c| self.channel_name(&c))
            .unwrap_or_else(|| item.name().to_owned());
        let participants = record["participants"].as_array().cloned().unwrap_or_default();
        let ids: Vec<Value> = participants.iter().map(|p| p["userId"].clone()).collect();
        let status = self.call_status(item);
        let owner = item.owner();
        let created = time(item.created);
        // A call that was running when the app was last closed is over.
        let active = record["isActive"] == true && item.created >= self.data.started;
        json!({
            "__typename": "GraphqlSoupCall",
            "id": item.id, "entityType": "CALL", "displayName": name, "name": name,
            "channelId": channel, "channelName": name, "customName": null, "summary": null,
            "createdBy": owner, "startedAt": record["startedAt"].as_str().unwrap_or(&created),
            "endedAt": record["endedAt"], "durationMs": record["durationMs"], "isActive": active,
            "status": status, "attended": status == "ATTENDED",
            "participantCount": ids.len(), "participantIds": ids, "participants": participants,
            "guests": [], "properties": [],
            "metadata": {
                "ownerId": owner, "ownerType": "USER", "createdAt": created,
                "updatedAt": created, "viewedAt": null, "deletedAt": null,
            },
            "isFavorited": self.is_favorite(&item.id),
            "viewerPermission": self.permission(item),
        })
    }

    /// Whether this person was in a call: a call from one friend they missed is missed, one in a
    /// shared channel they stayed out of only unattended.
    fn call_status(&self, item: &Item) -> &'static str {
        let record = item.meta.get("record").cloned().unwrap_or_default();
        let attended = record["participants"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|p| p["userId"] == self.me.as_str());
        let direct = record["channelId"]
            .as_str()
            .and_then(|c| self.data.item(c))
            .and_then(|c| self.data.store.space(&c.space))
            .is_some_and(|s| s.kind == SpaceKind::Direct);
        match (attended, direct) {
            (true, _) => "ATTENDED",
            (false, true) => "MISSED",
            (false, false) => "UNATTENDED",
        }
    }

    fn call_literal(&self, item: &Item, key: &str, value: &Value) -> bool {
        let record = item.meta.get("record").cloned().unwrap_or_default();
        let text = value.as_str().unwrap_or_default();
        match key {
            "callId" => item.id == text,
            "channelId" => record["channelId"] == text,
            "status" => self.call_status(item) == text,
            "attended" => value.as_bool() == Some(self.call_status(item) == "ATTENDED"),
            "channelName" => item.name().to_lowercase().contains(&text.to_lowercase()),
            _ => false,
        }
    }

    /// A channel's name: what it was given, or in a conversation between two people the other.
    pub fn channel_name(&self, item: &Item) -> String {
        if let Some(name) = item.text("name").filter(|n| !n.is_empty()) {
            return name.to_owned();
        }
        let me = peer_of(&self.me).to_owned();
        self.data
            .store
            .space(&item.space)
            .and_then(|s| s.members.into_keys().find(|id| *id != me))
            .map(|id| self.data.name_of(&user_id(&id)))
            .unwrap_or_else(|| "Conversation".into())
    }

    fn channel(&self, item: &Item) -> Value {
        let participants = channels::participants(self.data, item);
        let messages = channels::messages(self.data, &item.id);
        let latest = messages.iter().filter(|m| m.deleted.is_none()).max_by_key(|m| m.created);
        let latest_top = messages
            .iter()
            .filter(|m| m.deleted.is_none() && m.thread.is_none())
            .max_by_key(|m| m.created);
        let preview = |m: &Message| {
            json!({
                "messageId": m.id, "channelId": item.id, "threadId": m.thread,
                "senderId": user_id(&m.sender), "content": m.content,
                "createdAt": time(m.created), "updatedAt": time(m.edited.unwrap_or(m.created)),
                "mentions": m.mentions,
            })
        };
        let updated = time(latest.map_or(item.updated(), |m| m.created.max(item.updated())));
        let created = time(item.created);
        let viewed = self.viewed(&item.id).map(time);
        let name = self.channel_name(item);
        let kind = channels::channel_type(self.data, item);
        let owner = item.owner();
        json!({
            "__typename": "GraphqlSoupChannel",
            "id": item.id,
            "entityType": "CHANNEL",
            "displayName": name,
            "name": name,
            "channelType": kind,
            "ownerId": owner,
            "teamId": (kind == "team").then(|| item.space.clone()),
            "createdAt": created,
            "updatedAt": updated,
            "viewedAt": viewed,
            "interactedAt": updated,
            "isParticipant": true,
            "participantCount": participants.len(),
            "participantIds": participants.iter().map(|p| user_id(&p.0)).collect::<Vec<_>>(),
            "participants": participants.iter().map(|(peer, role)| json!({
                "channelId": item.id, "userId": user_id(peer), "role": role, "joinedAt": created,
            })).collect::<Vec<_>>(),
            "latestMessage": latest.map(preview),
            "latestNonThreadMessage": latest_top.map(preview),
            "metadata": { "ownerId": owner, "createdAt": created, "updatedAt": updated, "viewedAt": viewed },
            "isFavorited": self.is_favorite(&item.id),
            "viewerPermission": {
                "__typename": "GraphqlChannelRolePermission",
                "role": if item.owner() == self.me { "OWNER" } else { "MEMBER" },
            },
        })
    }

    // ---- filtering ----

    /// Whether the filters of a request let an item through.
    fn matches(&self, item: &Item, filters: &Value) -> bool {
        let key = match item.kind.as_str() {
            "folder" => "projectFilter",
            "channel" => "channelFilter",
            "database" => "databaseFilter",
            "row" => "databaseRowFilter",
            "call" => "callFilter",
            _ => "documentFilter",
        };
        // Databases and their rows are listed only where a filter asks for them.
        if matches!(key, "databaseFilter" | "databaseRowFilter") && filters[key].is_null() {
            return false;
        }
        if filters["favoritesOnly"] == true && !self.is_favorite(&item.id) {
            return false;
        }
        tree(&filters[key], &|l| self.literal(item, l))
            && tree(&filters["propertiesFilter"], &|l| self.property(item, l))
    }

    fn property(&self, item: &Item, literal: &Value) -> bool {
        let Some(definition) = literal["propertyDefinitionId"].as_str() else { return true };
        properties::matches(&item.props(), definition, &literal["value"])
    }

    fn literal(&self, item: &Item, literal: &Value) -> bool {
        let Some((key, value)) = literal.as_object().and_then(|o| o.iter().next()) else {
            return true;
        };
        if item.kind == "call" && !matches!(key.as_str(), "include") {
            return self.call_literal(item, key, value);
        }
        let text = value.as_str().unwrap_or_default();
        let shared = item.space != PERSONAL;
        match key.as_str() {
            "id" | "channelId" => item.id == text,
            "projectId" => item.parent().unwrap_or_default() == text,
            "projectIdSelf" => item.id == text || item.parent() == Some(text),
            "owner" => item.owner() == text,
            "subType" => match text {
                "TASK" => item.kind == "task",
                "SNIPPET" => item.text("subType") == Some("snippet"),
                "SKILL" => false,
                _ => item.text("subType") == Some(text),
            },
            "fileType" => item.text("fileType").is_some_and(|t| t.eq_ignore_ascii_case(text)),
            "nameContains" => item.name().to_lowercase().contains(&text.to_lowercase()),
            "createdAt" => in_range(item.created, value),
            "updatedAt" => in_range(item.updated(), value),
            "importance" => value == true,
            "isParticipant" => value == true,
            "isEmailAttachment" => value == false,
            "include" => value == true,
            "trashed" => value.as_bool() == Some(item.trashed().is_some()),
            "hiddenInDrive" => value == false,
            "shareSource" => (text == "TEAM_OR_CHANNEL") == shared,
            "teamId" => item.space == text,
            "tableId" => item.text("tableId") == Some(text),
            "channelType" => {
                let kind = channels::channel_type(self.data, item);
                kind.eq_ignore_ascii_case(text)
            }
            "mention" | "sender" | "threadId" => {
                channels::messages(self.data, &item.id).iter().any(|m| match key.as_str() {
                    "mention" => m.mentions.iter().any(|x| x == text),
                    "sender" => user_id(&m.sender) == text,
                    _ => m.id == text || m.thread.as_deref() == Some(text),
                })
            }
            "notificationState" => self
                .notifications
                .get(&item.id)
                .is_some_and(|all| all.iter().any(|n| n.state == text)),
            "property" => self.property(item, value),
            "includeCbmAtmNc" => true,
            // Things this app does not have (CRM, mail attachments, agents).
            _ => false,
        }
    }

    // ---- paging ----

    fn sort_key(&self, item: &Item, method: &str, property: &str) -> Option<String> {
        let ms = |t: u64| format!("{t:020}");
        Some(match method {
            "CREATED_AT" => ms(item.created),
            "UPDATED_AT" => ms(item.updated()),
            "VIEWED_AT" => ms(self.viewed(&item.id).unwrap_or(0)),
            "NAME" => self.name_of_item(item).to_lowercase(),
            "NOTIFIED_AT" => {
                ms(self.notifications.get(&item.id)?.iter().map(|n| n.created).max()?)
            }
            "TOUCHED_BY_ME" => {
                if item.kind == "channel" {
                    let me = peer_of(&self.me);
                    let sent = channels::messages(self.data, &item.id)
                        .into_iter()
                        .filter(|m| m.sender == me)
                        .map(|m| m.created)
                        .max()?;
                    ms(sent)
                } else if item.owner() == self.me {
                    ms(item.updated())
                } else {
                    return None;
                }
            }
            "PROPERTY" => properties::sort_key(&item.props(), property),
            _ => ms(self.viewed(&item.id).unwrap_or(0).max(self.activity(item))),
        })
    }

    fn name_of_item(&self, item: &Item) -> String {
        if item.kind == "channel" { self.channel_name(item) } else { item.name().to_owned() }
    }

    fn activity(&self, item: &Item) -> u64 {
        if item.kind != "channel" {
            return item.updated();
        }
        channels::messages(self.data, &item.id)
            .iter()
            .map(|m| m.created)
            .max()
            .map_or(item.updated(), |t| t.max(item.updated()))
    }

    /// Items that pass `filters`, newest first unless asked otherwise.
    pub fn select(&self, filters: &Value, method: &str, property: &str, ascending: bool) -> Vec<(Item, String)> {
        // A trashed database is listed only where the filter asks for trashed ones.
        let trashed = filters["databaseFilter"].to_string().contains("\"trashed\":true");
        let trash_wanted = |i: &Item| i.kind == "database" && trashed;
        // A database's rows are listed only when a filter asks for rows.
        let database_rows = (!filters["databaseRowFilter"].is_null())
            .then(|| databases::rows(self.data, &filters["databaseRowFilter"]))
            .unwrap_or_default();
        let mut rows: Vec<(Item, String)> = self
            .data
            .items(&crate::data::ITEM_KINDS)
            .into_iter()
            .chain(database_rows)
            .filter(|i| i.trashed().is_none() || trash_wanted(i))
            .filter(|i| i.kind != "channel" || self.listed_channel(i))
            .filter(|i| self.matches(i, filters))
            .filter_map(|i| Some((self.sort_key(&i, method, property)?, i)))
            .map(|(k, i)| (i, k))
            .collect();
        rows.sort_by(|a, b| (&a.1, &a.0.id).cmp(&(&b.1, &b.0.id)));
        if !ascending {
            rows.reverse();
        }
        rows
    }

    /// A conversation with a friend nobody has written in yet is not listed.
    fn listed_channel(&self, item: &Item) -> bool {
        let direct =
            self.data.store.space(&item.space).is_some_and(|s| s.kind == SpaceKind::Direct);
        !direct || !channels::messages(self.data, &item.id).is_empty()
    }

    /// The answer to `user.soup(input:)`.
    pub fn page(&self, input: &Value) -> Result<Value> {
        let (initial, offset) = match input["continuation"]["cursor"].as_str() {
            Some(cursor) => {
                let kept: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(cursor)?)?;
                (kept["initial"].clone(), kept["offset"].as_u64().unwrap_or(0) as usize)
            }
            None => (input["initial"].clone(), 0),
        };
        let method = initial["sortMethod"].as_str().unwrap_or("VIEWED_UPDATED");
        let ascending = initial["sortDirection"] == "ASC";
        let property = initial["sortPropertyDefinitionId"].as_str().unwrap_or_default();
        let limit = initial["limit"].as_u64().unwrap_or(50).clamp(1, 500) as usize;
        // A mail view lists mail only, and there is none.
        let rows = if initial["emailView"].is_string() && only_mail(&initial["filters"]) {
            Vec::new()
        } else {
            self.select(&initial["filters"], method, property, ascending)
        };
        let next = (offset + limit < rows.len()).then(|| {
            URL_SAFE_NO_PAD.encode(json!({ "initial": initial, "offset": offset + limit }).to_string())
        });
        let page: Vec<_> = rows.into_iter().skip(offset).take(limit).collect();
        let stamps: Vec<Value> = page
            .iter()
            .filter_map(|(item, key)| {
                let stamp = time(key.parse().ok()?);
                let field = match method {
                    "TOUCHED_BY_ME" => "touchedAt",
                    "NOTIFIED_AT" => "notifiedAt",
                    _ => return None,
                };
                let mut out = json!({ "entityTypename": Self::typename(&item.kind), "entityId": item.id });
                out[field] = json!(stamp);
                Some(out)
            })
            .collect();
        Ok(json!({
            "items": page.iter().map(|(item, _)| self.item(item)).collect::<Vec<_>>(),
            "stamps": stamps,
            "nextCursor": next,
        }))
    }
}

// ---- grouping ----

/// The groups an item falls in, for one way of grouping.
fn group_keys(item: &Item, group: &Value) -> Vec<String> {
    let unset = || vec![String::new()];
    let value_of = |definition: &str| item.props().get(definition).cloned().unwrap_or_default();
    let values = |value: &Value| -> Vec<String> {
        let list = value["value"].as_array().cloned().unwrap_or_else(|| vec![value["value"].clone()]);
        list.iter()
            .filter_map(|v| v["entity_id"].as_str().or_else(|| v.as_str()).map(str::to_owned))
            .collect()
    };
    match group["field"].as_str().unwrap_or_default() {
        "ENTITY_TYPE" => vec![
            match item.kind.as_str() {
                "folder" => "project",
                "channel" => "channel",
                "call" => "call",
                _ => "document",
            }
            .to_owned(),
        ],
        "DATE" => vec![date_bucket(item.updated()).to_owned()],
        "PROJECT" => {
            let found = values(&value_of(properties::PROJECT));
            if found.is_empty() { unset() } else { found }
        }
        _ => {
            let value = value_of(group["propertyDefinitionId"].as_str().unwrap_or_default());
            let bucketing = &group["bucketing"];
            if !bucketing.is_null() {
                let at = value["value"].as_str().and_then(parse_time);
                let found = at.and_then(|at| {
                    bucketing["ranges"].as_array()?.iter().find(|r| {
                        let range = if r["range"].is_object() { &r["range"] } else { *r };
                        let bound = |k: &str| range[k].as_str().and_then(parse_time);
                        bound("start").is_none_or(|t| at >= t) && bound("end").is_none_or(|t| at < t)
                    })
                });
                return vec![found
                    .and_then(|r| r["key"].as_str())
                    .or_else(|| bucketing["missingValueBucketKey"].as_str())
                    .unwrap_or_default()
                    .to_owned()];
            }
            let found = values(&value);
            if found.is_empty() { unset() } else { found }
        }
    }
}

fn date_bucket(at: u64) -> &'static str {
    let day = |t: u64| {
        chrono::DateTime::from_timestamp_millis(t as i64)
            .unwrap_or_default()
            .with_timezone(&chrono::Local)
            .date_naive()
    };
    let (then, now) = (day(at), day(cowork_core::now_ms()));
    let days = (now - then).num_days();
    let week = |d: chrono::NaiveDate| (d.iso_week().year(), d.iso_week().week());
    let month = |d: chrono::NaiveDate| (d.year(), d.month());
    if days <= 0 {
        "today"
    } else if days == 1 {
        "yesterday"
    } else if week(then) == week(now) {
        "this_week"
    } else if week(then) == week(now - chrono::Duration::days(7)) {
        "last_week"
    } else if month(then) == month(now) {
        "this_month"
    } else if month(then) == month(now - chrono::Duration::days(i64::from(now.day()))) {
        "last_month"
    } else {
        "older"
    }
}

impl View<'_> {
    /// The answer to `user.groupSoup(input:)`: the items in bins.
    pub fn grouped(&self, input: &Value) -> Result<Value> {
        // Continuing a bin: its cursor carries the query it came from.
        let (initial, only, offset) = match input["continuation"]["cursor"].as_str() {
            Some(cursor) => {
                let kept: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(cursor)?)?;
                let key = input["continuation"]["groupKey"].as_str().unwrap_or_default().to_owned();
                (kept["initial"].clone(), Some(key), kept["offset"].as_u64().unwrap_or(0) as usize)
            }
            None => (input["initial"].clone(), None, 0),
        };
        let method = initial["sortMethod"].as_str().unwrap_or("VIEWED_UPDATED");
        let ascending = initial["sortDirection"] == "ASC";
        let property = initial["sortPropertyDefinitionId"].as_str().unwrap_or_default();
        let limit = initial["limit"].as_u64().unwrap_or(20).clamp(1, 500) as usize;
        let group = &initial["groupBy"];
        let definition = group["propertyDefinitionId"]
            .as_str()
            .and_then(|id| self.definitions.0.get(id));
        let mut bins: Vec<(String, Vec<Item>)> = Vec::new();
        for (item, _) in self.select(&initial["filters"], method, property, ascending) {
            for key in group_keys(&item, group) {
                match bins.iter_mut().find(|(k, _)| *k == key) {
                    Some((_, items)) => items.push(item.clone()),
                    None => bins.push((key, vec![item.clone()])),
                }
            }
        }
        let bins: Vec<Value> = bins
            .into_iter()
            .filter(|(key, _)| only.as_ref().is_none_or(|o| o == key))
            .map(|(key, items)| {
                let option = definition.and_then(|d| d.options.iter().find(|o| o.id == key));
                let label = option
                    .map(|o| o.value.as_str().map(str::to_owned).unwrap_or_else(|| o.value.to_string()))
                    .or_else(|| key.starts_with("cowork|").then(|| self.data.name_of(&key)))
                    .or_else(|| self.data.item(&key).map(|i| i.name().to_owned()));
                let next = (offset + limit < items.len()).then(|| {
                    URL_SAFE_NO_PAD
                        .encode(json!({ "initial": initial, "offset": offset + limit }).to_string())
                });
                json!({
                    "key": key,
                    "label": label,
                    "displayOrder": option.map(|o| o.order as i64),
                    "totalCount": items.len(),
                    "nextCursor": next,
                    "items": items.iter().skip(offset).take(limit).map(|i| self.item(i)).collect::<Vec<_>>(),
                })
            })
            .collect();
        Ok(json!({ "bins": bins }))
    }
}

/// Whether a mail view's filters leave every other kind of item out (upstream does that with
/// ids that cannot exist).
fn only_mail(filters: &Value) -> bool {
    let nothing = "00000000-0000-0000-0000-000000000000";
    ["documentFilter", "channelFilter", "projectFilter"]
        .iter()
        .all(|key| filters[*key].to_string().contains(nothing))
}

/// Evaluates an `and` / `or` / `not` / `literal` filter tree. No tree lets everything through.
pub fn tree(node: &Value, literal: &dyn Fn(&Value) -> bool) -> bool {
    if let Some(and) = node.get("and").filter(|v| !v.is_null()) {
        tree(&and["left"], literal) && tree(&and["right"], literal)
    } else if let Some(or) = node.get("or").filter(|v| !v.is_null()) {
        tree(&or["left"], literal) || tree(&or["right"], literal)
    } else if let Some(not) = node.get("not").filter(|v| !v.is_null()) {
        !tree(not, literal)
    } else if let Some(l) = node.get("literal").filter(|v| !v.is_null()) {
        literal(l)
    } else {
        true
    }
}

fn in_range(at: u64, range: &Value) -> bool {
    let bound = |k: &str| range[k].as_str().and_then(parse_time);
    bound("gt").is_none_or(|t| at > t)
        && bound("gte").is_none_or(|t| at >= t)
        && bound("lt").is_none_or(|t| at < t)
        && bound("lte").is_none_or(|t| at <= t)
}
