//! The GraphQL endpoint and its live socket (`graphql-transport-ws`).

use std::collections::HashMap;

use anyhow::{Result, anyhow, bail};
use axum::body::Bytes;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::response::Response;
use axum::routing::{get, post};
use axum::Router;
use cowork_core::{Change, now_ms, peer_of, user_id};
use serde_json::{Value, json};
use tokio::sync::broadcast::error::RecvError;

use crate::databases;
use crate::views;
use crate::tags;
use crate::channels;
use crate::data::{ITEM_KINDS, Item, new_id, time};
use crate::gql::{self, Request, Resolve};
use crate::soup::View;
use crate::{Answer, Server, Shared, account, body, items, notify, ok, properties};

struct Resolver<'a> {
    server: &'a Server,
    view: View<'a>,
    /// For a subscription: what its field answers.
    event: Option<(&'static str, Value)>,
}

fn entity_type(item: &Item) -> &'static str {
    View::entity_type(&item.kind)
}

impl Resolver<'_> {
    fn favorite(&self, id: &str, value: &Value) -> Option<Value> {
        let item = self.server.data.item(id);
        let entity = value["entityType"].as_str().unwrap_or("DOCUMENT");
        item.as_ref().filter(|i| i.trashed().is_none())?;
        let item = item?;
        Some(json!({
            "__typename": "GraphqlFavorite",
            "id": format!("fav:{id}"),
            "entityType": entity,
            "entityId": id,
            "sortOrder": value["order"],
            "createdAt": time(value["created"].as_u64().unwrap_or(0)),
            "fileType": item.text("fileType"),
            "documentSubType": (item.kind == "task").then_some("TASK"),
            "channelType": (item.kind == "channel").then(|| crate::channels::channel_type(&self.server.data, &item)),
            "channelId": (item.kind == "channel").then_some(id),
        }))
    }

    fn favorites(&self, filter: &Value) -> Vec<Value> {
        let types = filter["entityTypes"].as_array();
        let ids = filter["entityIds"].as_array();
        let wanted = |list: Option<&Vec<Value>>, x: &str| {
            list.is_none_or(|l| l.is_empty() || l.iter().any(|v| v == x))
        };
        items::favorites(&self.server.data)
            .iter()
            .filter(|(id, v)| wanted(types, v["entityType"].as_str().unwrap_or_default()) && wanted(ids, id))
            .filter_map(|(id, v)| self.favorite(id, v))
            .collect()
    }

    fn contacts(&self) -> Vec<Value> {
        let data = &self.server.data;
        let me = data.me().0;
        account::people(data)
            .into_iter()
            .filter(|(id, _)| *id != me)
            .map(|(id, name)| {
                json!({
                    "__typename": "GraphqlContact",
                    "id": user_id(&id),
                    "userId": user_id(&id),
                    "email": format!("{id}@cowork.local"),
                    "name": name,
                    "lists": [],
                })
            })
            .collect()
    }

    fn contact_page(&self, args: &Value) -> Value {
        let search = args["search"].as_str().unwrap_or_default().to_lowercase();
        let nodes: Vec<Value> = self
            .contacts()
            .into_iter()
            .filter(|c| c["name"].as_str().unwrap_or_default().to_lowercase().contains(&search))
            .collect();
        json!({ "nodes": nodes, "nextCursor": null })
    }

    fn notification(&self, n: &notify::Notification) -> Value {
        json!({
            "__typename": "GraphqlNotification",
            "id": n.id,
            "eventType": n.event,
            "entityType": n.entity_type,
            "targetEntityType": n.entity_type,
            "entityId": n.entity_id,
            "sent": true,
            "state": n.state,
            "createdAt": time(n.created),
            "updatedAt": time(n.created),
            "viewedAt": (n.state != "UNSEEN").then(|| time(n.created)),
            "senderId": user_id(&n.sender),
            "metadata": n.metadata,
        })
    }

    fn entity_notifications(&self, id: &str, args: &Value) -> Vec<Value> {
        let states = args["filter"]["states"].as_array();
        let limit = args["limit"].as_u64().unwrap_or(100) as usize;
        self.view
            .notifications
            .get(id)
            .into_iter()
            .flatten()
            .filter(|n| states.is_none_or(|s| s.is_empty() || s.iter().any(|x| x == n.state)))
            .take(limit)
            .map(|n| self.notification(n))
            .collect()
    }

    /// Marks notifications and returns them as they are now.
    fn update_notifications(&self, ids: &[String], operation: &str) -> Result<Vec<Value>> {
        let data = &self.server.data;
        for id in ids {
            let (table, value) = match operation {
                "MARK_SEEN" | "SEEN" => ("seen", json!(now_ms())),
                "MARK_UNSEEN" | "UNSEEN" => ("seen", Value::Null),
                "MARK_DONE" | "DONE" => ("done", json!(now_ms())),
                "MARK_UNDONE" | "UNDONE" => ("done", Value::Null),
                other => bail!("cannot {other} a notification"),
            };
            data.set_state(table, id, value)?;
        }
        let view = View::new(data);
        Ok(view
            .notifications
            .values()
            .flatten()
            .filter(|n| ids.contains(&n.id))
            .map(|n| self.notification(n))
            .collect())
    }

    fn item(&self, entity: &Value) -> Result<Item> {
        let id = entity["id"].as_str().or_else(|| entity["entityId"].as_str()).unwrap_or_default();
        self.server.data.item(id).ok_or_else(|| anyhow!("no such item"))
    }

    fn updated(&self, id: &str) -> Value {
        match self.server.data.item(id) {
            Some(item) => json!({ "__typename": "SoupUpdated", "item": View::new(&self.server.data).item(&item) }),
            None => json!({ "__typename": "GraphqlCacheDeletion", "graphqlTypeName": "GraphqlSoupDocument", "entityId": id }),
        }
    }

    /// Runs one entity mutation, answering in upstream's per-entity result form.
    fn outcome(&self, run: impl FnOnce() -> Result<Value>) -> Value {
        match run() {
            Ok(effect) => json!({ "__typename": "GraphqlMutationSuccess", "effects": [effect] }),
            Err(e) => json!({ "__typename": "GraphqlMutationError", "errorCode": "INTERNAL", "message": e.to_string() }),
        }
    }

    fn each(&self, list: &Value, run: impl Fn(&Value) -> Result<Value>) -> Value {
        let results: Vec<Value> =
            list.as_array().into_iter().flatten().map(|x| self.outcome(|| run(x))).collect();
        json!({ "results": results })
    }

    fn mutation(&self, name: &str, args: &Value) -> Result<Value> {
        let data = &self.server.data;
        Ok(match name {
            "renameEntities" => self.each(&args["inputs"], |i| {
                let item = self.item(&i["entity"])?;
                items::rename(data, &item.id, i["displayName"].as_str().unwrap_or_default())?;
                Ok(self.updated(&item.id))
            }),
            "moveEntities" => self.each(&args["inputs"], |i| {
                let item = self.item(&i["entity"])?;
                items::move_to(data, &item.id, i["projectId"].as_str())?;
                Ok(self.updated(&item.id))
            }),
            "trashEntities" | "restoreEntities" => self.each(&args["entities"], |e| {
                let item = self.item(e)?;
                items::trash(data, &item.id, name == "trashEntities")?;
                Ok(self.updated(&item.id))
            }),
            "deleteEntitiesPermanently" => self.each(&args["entities"], |e| {
                let item = self.item(e)?;
                items::delete(data, &item.id)?;
                Ok(json!({
                    "__typename": "GraphqlCacheDeletion",
                    "graphqlTypeName": View::typename(&item.kind),
                    "entityId": item.id,
                }))
            }),
            "duplicateEntities" => self.each(&args["inputs"], |i| {
                let item = self.item(&i["entity"])?;
                let copy = items::duplicate(data, &item.id, i["displayName"].as_str())?;
                Ok(self.updated(&copy.id))
            }),
            "updateEntitySharePolicies" => self.each(&args["inputs"], |i| {
                let item = self.item(&i["entity"])?;
                items::set_sharing(data, &item.id, &i["policy"])?;
                Ok(self.updated(&item.id))
            }),
            "markWorkFeedItemsDone" => {
                let ids: Vec<&str> = args["input"]["items"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|i| i["id"].as_str())
                    .collect();
                for id in &ids {
                    data.set_state("done", &format!("feed:{id}"), json!(now_ms()))?;
                }
                json!({ "itemIds": ids, "undoToken": ids.join(" ") })
            }
            "undoWorkFeedItemsDone" => {
                for id in args["input"]["undoToken"].as_str().unwrap_or_default().split_whitespace() {
                    data.set_state("done", &format!("feed:{id}"), Value::Null)?;
                }
                json!({ "patches": [{ "__typename": "WorkFeedInvalidated", "refresh": true }] })
            }
            "ensureTagSet" => {
                let scope = args["scope"].as_str().unwrap_or_default();
                let id = tags::ensure_tag_set(data, scope)?;
                let definitions = properties::Definitions::load(data);
                self.tag_set(scope, &definitions.0[&id])
            }
            "addPropertyOption" | "updatePropertyOption" => {
                let input = &args["input"];
                let definition = input["propertyDefinitionId"].as_str().unwrap_or_default();
                let option = if name == "addPropertyOption" {
                    tags::add_option(data, definition, input)?
                } else {
                    let option = input["optionId"].as_str().unwrap_or_default().to_owned();
                    tags::change_option(data, definition, &option, input)?;
                    option
                };
                let definitions = properties::Definitions::load(data);
                let found = definitions.0.get(definition).ok_or_else(|| anyhow!("no such property"))?;
                let option = found.options.iter().find(|o| o.id == option).ok_or_else(|| anyhow!("no such option"))?;
                properties::option_graphql(found, option)
            }
            "deletePropertyOption" => {
                let definition = args["propertyDefinitionId"].as_str().unwrap_or_default();
                let option = args["optionId"].as_str().unwrap_or_default();
                tags::remove_option(data, definition, option)?;
                json!({ "__typename": "GraphqlCacheDeletion", "graphqlTypeName": "GraphqlPropertyOption", "entityId": option })
            }
            "createPropertyDefinition" => {
                let id = tags::create_definition(data, &args["input"])?;
                let definitions = properties::Definitions::load(data);
                self.definition(&definitions.0[&id])
            }
            "deletePropertyDefinition" => {
                let id = args["propertyDefinitionId"].as_str().unwrap_or_default();
                tags::delete_definition(data, id)?;
                json!({ "__typename": "GraphqlCacheDeletion", "graphqlTypeName": "GraphqlPropertyDefinition", "entityId": id })
            }
            "createSavedView" => views::create(data, &args["input"])?,
            "updateSavedView" => views::update(data, &args["input"])?,
            "deleteSavedView" => views::delete(data, &args["input"])?,
            "reorderSavedViews" => views::reorder(data, &args["input"])?,
            "setEntityAccessInheritance" => self.inheritance(&args["entity"]),
            "setEntityFavorite" => self.outcome(|| {
                let item = self.item(&args["entity"])?;
                items::set_favorite(data, &item.id, entity_type(&item), args["favorite"] == true)?;
                Ok(self.updated(&item.id))
            }),
            "setFavorite" => {
                let item = self.item(&args["entity"])?;
                let kind = args["entity"]["type"].as_str().unwrap_or_else(|| entity_type(&item));
                items::set_favorite(data, &item.id, kind, args["favorite"] == true)?;
                let favorite = data.state("favorites", &item.id).and_then(|v| self.favorite(&item.id, &v));
                json!({ "result": self.outcome(|| Ok(self.updated(&item.id))), "favorite": favorite })
            }
            "reorderFavorites" => {
                let ids: Vec<String> = args["input"]["favorites"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|e| e["id"].as_str().map(str::to_owned))
                    .collect();
                items::reorder_favorites(data, &ids)?;
                json!(self.favorites(&Value::Null))
            }
            "setEntityProperty" | "setTaskProperty" => {
                let input = &args["input"];
                let id = input["entityId"].as_str().unwrap_or_default();
                let definition = input["propertyDefinitionId"].as_str().unwrap_or_default();
                properties::set(data, id, definition, input)?;
                let property = self.property(id, definition)?;
                if name == "setEntityProperty" {
                    property
                } else {
                    json!({ "property": property, "affectedTasks": [], "item": self.updated(id)["item"] })
                }
            }
            "updateEntityPropertyOptions" | "updateSoupEntityPropertyOptions" => {
                let input = &args["input"];
                let id = input["entityId"].as_str().unwrap_or_default();
                let mut changed = Vec::new();
                for delta in input["properties"].as_array().into_iter().flatten() {
                    let definition = delta["propertyDefinitionId"].as_str().unwrap_or_default();
                    properties::change_options(data, id, definition, &delta["addOptionIds"], &delta["removeOptionIds"])?;
                    changed.push(self.property(id, definition)?);
                }
                if name == "updateEntityPropertyOptions" {
                    json!(changed)
                } else {
                    json!({ "properties": changed, "item": self.updated(id)["item"] })
                }
            }
            "deleteEntityProperty" => {
                let id = args["entityId"].as_str().unwrap_or_default();
                let property = args["entityPropertyId"].as_str().unwrap_or_default();
                let definition = property.rsplit(':').next().unwrap_or_default();
                data.set_property(id, definition, Value::Null)?;
                json!({ "graphqlTypeName": "GraphqlProperty", "entityId": property })
            }
            "updateNotifications" => {
                let input = &args["input"];
                let ids: Vec<String> = serde_json::from_value(input["notificationIds"].clone())?;
                json!(self.update_notifications(&ids, input["operation"].as_str().unwrap_or_default())?)
            }
            "updateNotificationsForEntity" => {
                let input = &args["input"];
                let wanted: Vec<&str> = input["entities"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|e| e["id"].as_str().or_else(|| e["entityId"].as_str()))
                    .collect();
                let ids: Vec<String> = wanted
                    .iter()
                    .filter_map(|id| self.view.notifications.get(*id))
                    .flatten()
                    .map(|n| n.id.clone())
                    .collect();
                json!(self.update_notifications(&ids, input["operation"].as_str().unwrap_or_default())?)
            }
            "recordChannelActivity" => {
                let channel = args["input"]["channelId"].as_str().unwrap_or_default();
                data.set_state("read", channel, json!(now_ms()))?;
                data.set_state("viewed", channel, json!(now_ms()))?;
                json!({ "id": channel, "channelId": channel, "viewedAt": time(now_ms()), "interactedAt": time(now_ms()) })
            }
            other => bail!("this app cannot {other}"),
        })
    }

    /// Home: what was worked on lately and what waits for this person, newest first.
    fn work_feed(&self, input: &Value) -> Value {
        let data = &self.server.data;
        let attention = input["scope"]["mode"] == "ATTENTION";
        let types = input["scope"]["types"].as_array().filter(|t| !t.is_empty());
        let done_wanted = input["state"] == "DONE";
        let mut entries: Vec<(u64, Value)> = Vec::new();
        for item in data.items(&["document", "task", "file", "folder", "channel"]) {
            let kind = match item.kind.as_str() {
                "task" => "TASK",
                "folder" => "PROJECT",
                "channel" => "CHANNEL",
                _ => "DOCUMENT",
            };
            if item.trashed().is_some() || types.is_some_and(|t| !t.iter().any(|x| x == kind)) {
                continue;
            }
            let notified = self.view.notifications.get(&item.id).map(Vec::as_slice).unwrap_or_default();
            let waiting: Vec<&notify::Notification> = notified.iter().filter(|n| n.state != "DONE").collect();
            let said = (item.kind == "channel")
                .then(|| channels::messages(data, &item.id).iter().map(|m| m.created).max())
                .flatten();
            // A channel nobody has written in is not work.
            if item.kind == "channel" && said.is_none() {
                continue;
            }
            if attention && waiting.is_empty() {
                continue;
            }
            let at = said
                .into_iter()
                .chain(waiting.iter().map(|n| n.created))
                .chain([item.updated()])
                .max()
                .unwrap_or_default();
            let done = data.state("done", &format!("feed:{}", item.id)).and_then(|v| v.as_u64());
            if done.is_some_and(|d| d >= at) != done_wanted {
                continue;
            }
            let unseen = waiting.iter().filter(|n| n.state == "UNSEEN").count();
            let stacks: Vec<Value> = if waiting.is_empty() {
                Vec::new()
            } else {
                let stack = match item.kind.as_str() {
                    "channel" if waiting.iter().any(|n| n.event == "channel_mention") => "CHANNEL_MENTION",
                    "channel" => "CHANNEL_MESSAGES",
                    _ => "EVENT",
                };
                vec![json!({
                    "__typename": "WorkFeedStack", "kind": stack, "threadId": null,
                    "latestAt": time(waiting.iter().map(|n| n.created).max().unwrap_or(at)),
                    "unseen": unseen > 0, "count": waiting.len(),
                    "notifications": waiting.iter().take(100).map(|n| self.notification(n)).collect::<Vec<_>>(),
                })]
            };
            let entry = json!({
                "__typename": "WorkFeedEntry",
                "sortAt": time(at),
                "touchedAt": time(at),
                "revision": at.to_string(),
                "primaryReason": if waiting.is_empty() { "OWN_WORK" } else { "ATTENTION" },
                "primaryStackIndex": (!stacks.is_empty()).then_some(0),
                "item": {
                    "__typename": "WorkFeedItem", "id": item.id,
                    "entity": self.view.item(&item),
                    "state": if done_wanted { "DONE" } else if unseen > 0 { "UNSEEN" } else { "SEEN" },
                    "attentionAt": waiting.iter().map(|n| n.created).max().map(time),
                    "unseenCount": unseen, "stacks": stacks,
                },
            });
            entries.push((at, entry));
        }
        entries.sort_by(|a, b| b.0.cmp(&a.0));
        let limit = input["limit"].as_u64().unwrap_or(50).clamp(1, 200) as usize;
        let offset: usize = input["cursor"].as_str().and_then(|c| c.parse().ok()).unwrap_or(0);
        let next = (offset + limit < entries.len()).then(|| (offset + limit).to_string());
        let page: Vec<Value> = entries.into_iter().skip(offset).take(limit).map(|e| e.1).collect();
        json!({ "__typename": "WorkFeedPage", "entries": page, "nextCursor": next, "nextPosition": null })
    }

    fn tag_set(&self, scope: &str, definition: &properties::Definition) -> Value {
        json!({
            "__typename": "GraphqlTagSet",
            "scope": scope,
            "definition": self.definition(definition),
            "options": definition.options.iter().map(|o| properties::option_graphql(definition, o)).collect::<Vec<_>>(),
        })
    }

    /// Whoever has a folder has what is in it.
    fn inheritance(&self, entity: &Value) -> Value {
        let data = &self.server.data;
        let parent = self
            .item(entity)
            .ok()
            .and_then(|i| i.parent().map(str::to_owned))
            .and_then(|p| data.item(&p));
        json!({
            "inheritsParentAccess": true,
            "parentContainerId": parent.as_ref().map(|p| p.id.clone()),
            "parentContainerName": parent.as_ref().map(|p| p.name().to_owned()),
            "parentInitiativeId": null,
        })
    }

    /// One item, a task with what it waits for and what waits for it.
    fn entity(&self, id: &str) -> Value {
        let data = &self.server.data;
        let Some(item) = data.item(id) else {
            let row = databases::rows(data, &Value::Null).into_iter().find(|r| r.id == id);
            return row.map_or(Value::Null, |r| self.view.item(&r));
        };
        let mut node = self.view.item(&item);
        if item.kind == "task" {
            let tasks = data.items(&["task"]);
            let blockers = |t: &Item| -> Vec<String> {
                t.props()
                    .get(properties::DEPENDS_ON)
                    .and_then(|v| v["value"].as_array())
                    .into_iter()
                    .flatten()
                    .filter_map(|r| r["entity_id"].as_str().map(str::to_owned))
                    .collect()
            };
            let state = |t: &Item| {
                let visible: Vec<String> = blockers(t).into_iter().filter(|b| tasks.iter().any(|x| &x.id == b)).collect();
                let open: Vec<&String> = visible
                    .iter()
                    .filter(|b| tasks.iter().any(|x| &x.id == *b && !properties::is_completed(x)))
                    .collect();
                json!({
                    "__typename": "GraphqlTaskDependencyState", "id": t.id,
                    "isBlocked": !open.is_empty(), "openBlockerIds": open, "visibleBlockerIds": visible,
                    "completionPolicyEnabled": false,
                    "properties": self.view.item(t)["properties"],
                })
            };
            let mine = blockers(&item);
            node["taskDependencies"] = state(&item);
            node["blockerTasks"] = tasks.iter().filter(|t| mine.contains(&t.id)).map(state).collect();
            node["dependentTasks"] = tasks.iter().filter(|t| blockers(t).iter().any(|b| b == id)).map(state).collect();
        } else if node["__typename"] == "GraphqlSoupDocument" {
            node["taskDependencies"] = Value::Null;
            node["blockerTasks"] = json!([]);
            node["dependentTasks"] = json!([]);
        }
        node
    }

    fn property(&self, id: &str, definition: &str) -> Result<Value> {
        let item = self.server.data.item(id).ok_or_else(|| anyhow!("no such item"))?;
        let definitions = properties::Definitions::load(&self.server.data);
        let d = definitions.0.get(definition).ok_or_else(|| anyhow!("no such property"))?;
        let value = item.props().get(definition).cloned().unwrap_or(Value::Null);
        Ok(properties::graphql(d, id, &value))
    }

    fn query(&self, parent: &str, object: &Value, name: &str, args: &Value) -> Option<Result<Value>> {
        let data = &self.server.data;
        Some(Ok(match (parent, name) {
            ("SoupQueryRoot", "user") => json!({}),
            ("GraphqlUser", "id") => json!(self.view.me),
            ("GraphqlUser", "soup") => return Some(self.view.page(&args["input"])),
            ("GraphqlUser", "accessInheritance") => self.inheritance(&args["entity"]),
            ("GraphqlUser", "workFeed") => self.work_feed(&args["input"]),
            ("GraphqlUser", "soupEntity") => self.entity(args["input"]["entityId"].as_str().unwrap_or_default()),
            ("GraphqlUser", "groupSoup") => return Some(self.view.grouped(&args["input"])),
            ("GraphqlUser", "databaseViewRows") => {
                let database = args["databaseId"].as_str().unwrap_or_default();
                return Some(databases::view_rows(data, database, &args["input"]));
            }
            ("GraphqlUser", "searchDatabaseRows") => json!(databases::search_rows(
                data,
                args["query"].as_str().unwrap_or_default(),
                args["limit"].as_u64().unwrap_or(20) as usize,
            )),
            ("GraphqlUser", "favorites") => json!(self.favorites(&args["filter"])),
            ("GraphqlUser", "contacts") => self.contact_page(args),
            ("GraphqlUser", "contactsNamedBy") => self.contact_page(args)["nodes"].clone(),
            ("GraphqlUser", "contactsByUserIds") => {
                let wanted = args["userIds"].as_array().cloned().unwrap_or_default();
                json!(self.contacts().into_iter().filter(|c| wanted.contains(&c["userId"])).collect::<Vec<_>>())
            }
            ("GraphqlUser", "directMessageChannelId") => {
                let peer = peer_of(args["userId"].as_str().unwrap_or_default()).to_owned();
                let chat = format!("{}-chat", cowork_sync::direct_id(&data.me().0, &peer));
                json!(data.item(&chat).map(|c| c.id))
            }
            ("GraphqlUser", "channelViewedAt") => {
                let channel = args["channelId"].as_str().unwrap_or_default();
                json!(self.view.viewed(channel).map(time))
            }
            ("GraphqlUser", "folders") => json!(
                data.items(&["folder"])
                    .iter()
                    .filter(|f| f.trashed().is_none())
                    .map(|f| self.view.item(f))
                    .collect::<Vec<_>>()
            ),
            ("GraphqlUser", "tagSets") => {
                let definitions = properties::Definitions::load(data);
                let sets: Vec<Value> = ["USER", "TEAM"]
                    .iter()
                    .filter_map(|scope| {
                        let space = tags::space_of(data, scope).ok()?;
                        let definition = definitions.0.get(&tags::tag_set_id(data, &space))?;
                        Some(self.tag_set(scope, definition))
                    })
                    .collect();
                json!(sets)
            }
            ("GraphqlUser", "propertyDefinitions") => {
                let definitions = properties::Definitions::load(data);
                json!(definitions.0.values().map(|d| self.definition(d)).collect::<Vec<_>>())
            }
            ("GraphqlUser", "propertyOptions") => {
                let definitions = properties::Definitions::load(data);
                let id = args["propertyDefinitionId"].as_str().unwrap_or_default();
                let options = definitions.0.get(id).map(|d| {
                    d.options.iter().map(|o| properties::option_graphql(d, o)).collect::<Vec<_>>()
                });
                json!(options.unwrap_or_default())
            }
            ("GraphqlUser", "savedViews") => {
                json!({ "nodes": views::list(data, args["kind"].as_str()), "nextCursor": null })
            }
            ("GraphqlUser", "savedView") => views::get(data, args["id"].as_str().unwrap_or_default()),
            ("GraphqlUser", "timeTracking") => {
                json!({ "id": self.view.me, "runningTimer": null, "serverNow": time(now_ms()) })
            }
            (_, "notifications") if parent.starts_with("GraphqlSoup") => {
                json!(self.entity_notifications(object["id"].as_str().unwrap_or_default(), args))
            }
            _ => return None,
        }))
    }

    fn definition(&self, d: &properties::Definition) -> Value {
        json!({
            "__typename": "GraphqlPropertyDefinition",
            "id": d.id,
            "owner": {
                "scope": d.owner["scope"].as_str().unwrap_or("system").to_uppercase(),
                "principalId": d.owner["user_id"].as_str().or_else(|| d.owner["team_id"].as_str()),
            },
            "displayName": d.name,
            "dataType": d.data_type,
            "isMultiSelect": d.multi,
            "specificEntityType": d.entity,
            "isSystem": d.system,
            "isMetadata": false,
            "createdAt": time(d.created),
            "updatedAt": time(d.created),
            "options": d.options.iter().map(|o| properties::option_graphql(d, o)).collect::<Vec<_>>(),
        })
    }
}

impl Resolve for Resolver<'_> {
    fn field(&self, parent: &str, object: &Value, name: &str, args: &Value) -> Option<Result<Value>> {
        match parent {
            "CompleteMutationRoot" => Some(self.mutation(name, args)),
            "CompleteSubscriptionRoot" => Some(Ok(match &self.event {
                Some((field, value)) if *field == name => value.clone(),
                _ => Value::Null,
            })),
            _ => self.query(parent, object, name, args),
        }
    }
}

fn run(server: &Server, request: &Value, event: Option<(&'static str, Value)>) -> Value {
    let resolver = Resolver { server, view: View::new(&server.data), event };
    let answer = gql::execute(
        &server.schema,
        Request {
            query: request["query"].as_str().unwrap_or_default(),
            operation: request["operationName"].as_str(),
            variables: &request["variables"],
        },
        &resolver,
    );
    if let Some(errors) = answer.get("errors") {
        tracing::warn!("graphql {}: {errors}", request["operationName"]);
    }
    answer
}

async fn query(State(server): State<Shared>, bytes: Bytes) -> Answer {
    let request = body(&bytes);
    let answer = tokio::task::spawn_blocking(move || run(&server, &request, None)).await?;
    ok(answer)
}

/// The patches a change to the store means for open lists.
fn patches(server: &Server, change: &Change) -> Vec<Value> {
    if !ITEM_KINDS.contains(&change.kind.as_str()) {
        return Vec::new();
    }
    let data = &server.data;
    match data.item(&change.doc) {
        Some(item) if item.trashed().is_none() => {
            vec![json!({ "__typename": "SoupUpdated", "item": View::new(data).item(&item) })]
        }
        _ => vec![json!({
            "__typename": "GraphqlCacheDeletion",
            "graphqlTypeName": View::typename(&change.kind),
            "entityId": change.doc,
        })],
    }
}

async fn socket(State(server): State<Shared>, upgrade: WebSocketUpgrade) -> Response {
    upgrade.protocols(["graphql-transport-ws"]).on_upgrade(move |socket| subscriptions(server, socket))
}

async fn subscriptions(server: Shared, mut socket: WebSocket) {
    let mut changes = server.data.store.subscribe();
    let mut open: HashMap<String, Value> = HashMap::new();
    loop {
        tokio::select! {
            incoming = socket.recv() => {
                let Some(Ok(message)) = incoming else { return };
                let Message::Text(text) = message else { continue };
                let message: Value = serde_json::from_str(&text).unwrap_or_default();
                let id = message["id"].as_str().map(str::to_owned).unwrap_or_else(new_id);
                let reply = match message["type"].as_str() {
                    Some("connection_init") => Some(json!({ "type": "connection_ack" })),
                    Some("ping") => Some(json!({ "type": "pong" })),
                    Some("subscribe") => {
                        open.insert(id, message["payload"].clone());
                        None
                    }
                    Some("complete") => {
                        open.remove(&id);
                        None
                    }
                    _ => None,
                };
                if let Some(reply) = reply
                    && socket.send(Message::Text(reply.to_string().into())).await.is_err()
                {
                    return;
                }
            }
            change = changes.recv() => {
                let change = match change {
                    Ok(change) => change,
                    Err(RecvError::Lagged(_)) => continue,
                    Err(RecvError::Closed) => return,
                };
                for (id, request) in &open {
                    let Some((name, "subscription")) = gql::operation_name(
                        request["query"].as_str().unwrap_or_default(),
                        request["operationName"].as_str(),
                    ) else { continue };
                    let update = if name.starts_with("Soup") {
                        let patches = patches(&server, &change);
                        if patches.is_empty() {
                            continue;
                        }
                        ("soupUpdates", json!(patches))
                    } else if name == "WorkFeedUpdates" && crate::data::ITEM_KINDS.contains(&change.kind.as_str()) {
                        // Home reads its feed again.
                        ("workFeedUpdates", json!([{ "__typename": "WorkFeedInvalidated", "refresh": true }]))
                    } else {
                        continue;
                    };
                    let payload = run(&server, request, Some(update));
                    let next = json!({ "type": "next", "id": id, "payload": payload });
                    if socket.send(Message::Text(next.to_string().into())).await.is_err() {
                        return;
                    }
                }
            }
        }
    }
}

pub(crate) fn router() -> Router<Shared> {
    Router::new()
        .route("/dss/items/soup/graphql", post(query))
        .route("/dss/items/soup/graphql/ws", get(socket))
}
