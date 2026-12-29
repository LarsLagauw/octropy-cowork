//! Properties (status, priority, assignees, due date and people's own). The built-in ones have
//! upstream's fixed ids; people's own are `property` documents. A value set on an item is kept in
//! the item in upstream's form `{"type": "SelectOption", "value": [...]}`.

use std::collections::BTreeMap;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::routing::{delete, get, post};
use serde_json::{Map, Value, json};

use crate::data::{Data, Item, time};
use crate::{Answer, Fail, Shared, body, ok};

macro_rules! system {
    ($n:literal) => {
        concat!("00000001-0000-0000-0000-0000000000", $n)
    };
}

pub const ASSIGNEES: &str = system!("01");
pub const STATUS: &str = system!("02");
pub const PRIORITY: &str = system!("03");
pub const EFFORT: &str = system!("08");
pub const PROJECT: &str = system!("14");
pub const DEPENDS_ON: &str = system!("07");
pub const COMPLETED: &str = "00000001-0000-0000-0002-000000000004";
const CANCELED: &str = "00000001-0000-0000-0002-000000000005";
const DUPLICATE: &str = "00000001-0000-0000-0002-000000000007";

/// (id, name, data type, several values, kind of thing referred to)
const SYSTEM: [(&str, &str, &str, bool, Option<&str>); 15] = [
    (ASSIGNEES, "Assignees", "ENTITY", true, Some("USER")),
    (STATUS, "Status", "SELECT_STRING", false, None),
    (PRIORITY, "Priority", "SELECT_STRING", false, None),
    (system!("04"), "Due Date", "DATE", false, None),
    (system!("05"), "Parent Task", "ENTITY", false, Some("TASK")),
    (system!("06"), "Subtasks", "ENTITY", true, Some("TASK")),
    (system!("07"), "Depends On", "ENTITY", true, Some("TASK")),
    (EFFORT, "Effort", "SELECT_STRING", false, None),
    (system!("09"), "Story Points", "NUMBER", false, None),
    (system!("0a"), "Relevant Docs", "ENTITY", true, Some("DOCUMENT")),
    (system!("0b"), "Source", "ENTITY", false, None),
    (PROJECT, "Project", "ENTITY", false, Some("INITIATIVE")),
    (system!("15"), "Start Date", "DATE", false, None),
    (system!("16"), "Time Logged", "NUMBER", false, None),
    (system!("17"), "Blocking", "ENTITY", true, Some("TASK")),
];

fn system_options(definition: &str) -> &'static [(&'static str, &'static str)] {
    match definition {
        STATUS => &[
            ("00000001-0000-0000-0002-000000000006", "Backlog"),
            ("00000001-0000-0000-0002-000000000001", "Not Started"),
            ("00000001-0000-0000-0002-000000000002", "In Progress"),
            ("00000001-0000-0000-0002-000000000003", "In Review"),
            (COMPLETED, "Completed"),
            (CANCELED, "Canceled"),
            (DUPLICATE, "Duplicate"),
        ],
        PRIORITY => &[
            ("00000001-0000-0000-0003-000000000001", "Low"),
            ("00000001-0000-0000-0003-000000000002", "Medium"),
            ("00000001-0000-0000-0003-000000000003", "High"),
            ("00000001-0000-0000-0003-000000000004", "Urgent"),
        ],
        EFFORT => &[
            ("00000001-0000-0000-0008-000000000001", "Small"),
            ("00000001-0000-0000-0008-000000000002", "Medium"),
            ("00000001-0000-0000-0008-000000000003", "Large"),
        ],
        _ => &[],
    }
}

#[derive(Clone)]
pub struct Opt {
    pub id: String,
    /// A string or a number.
    pub value: Value,
    pub order: f64,
    pub color: Option<String>,
}

#[derive(Clone)]
pub struct Definition {
    pub id: String,
    pub name: String,
    pub data_type: String,
    pub multi: bool,
    pub entity: Option<String>,
    pub system: bool,
    pub options: Vec<Opt>,
    pub owner: Value,
    pub created: u64,
}

pub struct Definitions(pub BTreeMap<String, Definition>);

impl Definitions {
    pub fn load(data: &Data) -> Self {
        let mut all = BTreeMap::new();
        for (id, name, data_type, multi, entity) in SYSTEM {
            let options = system_options(id)
                .iter()
                .enumerate()
                .map(|(i, (id, label))| Opt {
                    id: (*id).into(),
                    value: json!(label),
                    order: i as f64,
                    color: None,
                })
                .collect();
            let definition = Definition {
                id: id.into(),
                name: name.into(),
                data_type: data_type.into(),
                multi,
                entity: entity.map(Into::into),
                system: true,
                options,
                owner: json!({ "scope": "system" }),
                created: 0,
            };
            all.insert(id.to_owned(), definition);
        }
        for item in data.items(&["property"]) {
            let options = item
                .meta
                .get("options")
                .and_then(Value::as_object)
                .into_iter()
                .flatten()
                .map(|(id, o)| Opt {
                    id: id.clone(),
                    value: o["value"].clone(),
                    order: o["order"].as_f64().unwrap_or(0.0),
                    color: o["color"].as_str().map(Into::into),
                })
                .collect::<Vec<_>>();
            let owner = if item.space == crate::data::PERSONAL {
                json!({ "scope": "user", "user_id": item.owner() })
            } else {
                json!({ "scope": "team", "team_id": item.space })
            };
            let mut definition = Definition {
                id: item.id.clone(),
                name: item.name().to_owned(),
                data_type: item.text("dataType").unwrap_or("STRING").to_owned(),
                multi: item.meta.get("multi").and_then(Value::as_bool).unwrap_or(false),
                entity: item.text("entityType").map(Into::into),
                system: false,
                options,
                owner,
                created: item.created,
            };
            definition.options.sort_by(|a, b| a.order.total_cmp(&b.order));
            all.insert(definition.id.clone(), definition);
        }
        Self(all)
    }

    /// The item's properties as GraphQL values.
    pub fn graphql(&self, item: &Item) -> Vec<Value> {
        item.props()
            .iter()
            .filter_map(|(id, value)| Some(graphql(self.0.get(id)?, &item.id, value)))
            .collect()
    }
}

pub fn graphql(definition: &Definition, entity: &str, value: &Value) -> Value {
    let inner = &value["value"];
    let typed = match value["type"].as_str().unwrap_or_default() {
        "Boolean" => json!({ "__typename": "GraphqlBooleanPropertyValue", "value": inner }),
        "Number" => json!({ "__typename": "GraphqlNumberPropertyValue", "value": inner }),
        "String" => json!({ "__typename": "GraphqlStringPropertyValue", "value": inner }),
        "Date" => json!({
            "__typename": "GraphqlDatePropertyValue", "value": inner,
            "hasTime": value["has_time"].as_bool().unwrap_or(false),
        }),
        "DateRange" => json!({
            "__typename": "GraphqlDateRangePropertyValue", "start": inner["start"], "end": inner["end"],
        }),
        "SelectOption" => {
            let ids: Vec<&str> = inner.as_array().into_iter().flatten().filter_map(Value::as_str).collect();
            let selected: Vec<Value> = definition
                .options
                .iter()
                .filter(|o| ids.contains(&o.id.as_str()))
                .map(|o| option_graphql(definition, o))
                .collect();
            json!({ "__typename": "GraphqlSelectOptionPropertyValue", "optionIds": ids, "selectedOptions": selected })
        }
        "EntityReference" => {
            let references: Vec<Value> = inner
                .as_array()
                .into_iter()
                .flatten()
                .map(|r| json!({
                    "entityId": r["entity_id"], "entityType": r["entity_type"],
                    "specificMessageId": r["specific_message_id"],
                }))
                .collect();
            json!({ "__typename": "GraphqlEntityReferencePropertyValue", "references": references })
        }
        "Link" => json!({ "__typename": "GraphqlLinkPropertyValue", "urls": inner }),
        _ => Value::Null,
    };
    json!({
        "__typename": "GraphqlProperty",
        "id": format!("{entity}:{}", definition.id),
        "propertyDefinitionId": definition.id,
        "displayName": definition.name,
        "dataType": definition.data_type,
        "isMultiSelect": definition.multi,
        "specificEntityType": definition.entity,
        "isSystem": definition.system,
        "isMetadata": false,
        "value": typed,
    })
}

pub fn option_graphql(definition: &Definition, o: &Opt) -> Value {
    let value = if let Some(n) = o.value.as_f64() {
        json!({ "__typename": "GraphqlNumberPropertyOptionValue", "value": n })
    } else {
        json!({ "__typename": "GraphqlStringPropertyOptionValue", "value": o.value })
    };
    json!({
        "__typename": "GraphqlPropertyOption",
        "id": o.id,
        "propertyDefinitionId": definition.id,
        "displayOrder": o.order as i64,
        "value": value,
        "color": o.color,
        "createdAt": time(definition.created),
        "updatedAt": time(definition.created),
    })
}

/// The definition in the form of the REST API.
pub fn rest_definition(d: &Definition) -> Value {
    json!({
        "id": d.id,
        "owner": d.owner,
        "display_name": d.name,
        "data_type": d.data_type,
        "is_multi_select": d.multi,
        "specific_entity_type": d.entity,
        "is_system": d.system,
        "is_metadata": false,
        "created_at": time(d.created),
        "updated_at": time(d.created),
    })
}

pub fn rest_option(definition: &Definition, o: &Opt) -> Value {
    let kind = if o.value.is_number() { "number" } else { "string" };
    json!({
        "id": o.id,
        "property_definition_id": definition.id,
        "display_order": o.order as i64,
        "value": { "type": kind, "value": o.value },
        "color": o.color,
        "created_at": time(definition.created),
        "updated_at": time(definition.created),
    })
}

/// The item's properties in the form of the REST API.
pub fn rest_properties(definitions: &Definitions, item: &Item, entity_type: &str) -> Vec<Value> {
    item.props()
        .iter()
        .filter_map(|(id, value)| {
            let d = definitions.0.get(id)?;
            Some(json!({
                "property": {
                    "id": format!("{}:{id}", item.id),
                    "entity_id": item.id,
                    "entity_type": entity_type,
                    "property_definition_id": id,
                    "created_at": time(item.created),
                    "updated_at": time(item.updated()),
                },
                "definition": rest_definition(d),
                "value": value,
                "options": d.options.iter().map(|o| rest_option(d, o)).collect::<Vec<_>>(),
            }))
        })
        .collect()
}

/// Upstream's `SetPropertyValue` request as the stored form (`None` clears the property).
pub fn from_set(value: &Value) -> Option<Value> {
    let reference = |r: &Value| json!({
        "entity_id": r["entity_id"], "entity_type": r["entity_type"],
        "specific_message_id": r["specific_message_id"],
    });
    let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
    Some(match value["type"].as_str()? {
        "boolean" => json!({ "type": "Boolean", "value": value["value"] }),
        "number" => json!({ "type": "Number", "value": value["value"] }),
        "string" => json!({ "type": "String", "value": value["value"] }),
        "date" => json!({ "type": "Date", "value": value["value"], "has_time": value["has_time"] }),
        "date_range" => json!({ "type": "DateRange", "value": value["value"] }),
        "select_option" => json!({ "type": "SelectOption", "value": [value["option_id"]] }),
        "multi_select_option" => json!({ "type": "SelectOption", "value": list(&value["option_ids"]) }),
        "entity_reference" => json!({ "type": "EntityReference", "value": [reference(&value["reference"])] }),
        "multi_entity_reference" => json!({
            "type": "EntityReference",
            "value": list(&value["references"]).iter().map(reference).collect::<Vec<_>>(),
        }),
        "link" => json!({ "type": "Link", "value": [value["url"]] }),
        "multi_link" => json!({ "type": "Link", "value": list(&value["urls"]) }),
        _ => return None,
    })
}

/// The GraphQL `GraphqlSetPropertyValue` (one field names the kind) as the stored form.
fn from_graphql(value: &Value) -> Option<Value> {
    let (kind, inner) = value.as_object()?.iter().find(|(_, v)| !v.is_null())?;
    let reference = |r: &Value| json!({
        "entity_id": r["entityId"], "entity_type": r["entityType"],
        "specific_message_id": r["specificMessageId"],
    });
    let list = || inner.as_array().cloned().unwrap_or_default();
    Some(match kind.as_str() {
        "boolean" => json!({ "type": "Boolean", "value": inner }),
        "number" => json!({ "type": "Number", "value": inner }),
        "string" => json!({ "type": "String", "value": inner }),
        "date" => json!({ "type": "Date", "value": inner, "has_time": false }),
        "dateWithTime" => json!({ "type": "Date", "value": inner, "has_time": true }),
        "dateRange" => json!({ "type": "DateRange", "value": inner }),
        "selectOption" => json!({ "type": "SelectOption", "value": [inner] }),
        "multiSelectOption" => json!({ "type": "SelectOption", "value": inner }),
        "entityReference" => json!({ "type": "EntityReference", "value": [reference(inner)] }),
        "multiEntityReference" => json!({ "type": "EntityReference", "value": list().iter().map(reference).collect::<Vec<_>>() }),
        "link" => json!({ "type": "Link", "value": [inner] }),
        "multiLink" => json!({ "type": "Link", "value": inner }),
        _ => return None,
    })
}

/// Applies a property change in either of upstream's forms: a new value, or ids to add to and
/// remove from a list of referred things.
pub fn set(data: &Data, item: &str, definition: &str, request: &Value) -> anyhow::Result<()> {
    let value = &request["value"];
    let add = request["add_ids"].as_array().or_else(|| request["addIds"].as_array());
    let remove = request["remove_ids"].as_array().or_else(|| request["removeIds"].as_array());
    if add.is_some() || remove.is_some() {
        let current = data.item(item).map(|i| i.props()).unwrap_or_default();
        let mut list = current
            .get(definition)
            .and_then(|v| v["value"].as_array().cloned())
            .unwrap_or_default();
        list.retain(|r| !remove.is_some_and(|x| x.contains(&r["entity_id"])));
        for id in add.into_iter().flatten() {
            if !list.iter().any(|r| r["entity_id"] == *id) {
                list.push(json!({ "entity_id": id, "entity_type": "TASK" }));
            }
        }
        return data.set_property(item, definition, json!({ "type": "EntityReference", "value": list }));
    }
    let stored = if value.is_null() {
        Value::Null
    } else {
        let converted = if value["type"].is_string() { from_set(value) } else { from_graphql(value) };
        converted.ok_or_else(|| anyhow::anyhow!("not a property value"))?
    };
    data.set_property(item, definition, stored)
}

/// Adds and removes options of a several-choice property.
pub fn change_options(
    data: &Data,
    item: &str,
    definition: &str,
    add: &Value,
    remove: &Value,
) -> anyhow::Result<()> {
    let current = data.item(item).map(|i| i.props()).unwrap_or_default();
    let mut list = current
        .get(definition)
        .and_then(|v| v["value"].as_array().cloned())
        .unwrap_or_default();
    let none = Vec::new();
    list.retain(|v| !remove.as_array().unwrap_or(&none).contains(v));
    for id in add.as_array().into_iter().flatten() {
        if !list.contains(id) {
            list.push(id.clone());
        }
    }
    let value = if list.is_empty() { Value::Null } else { json!({ "type": "SelectOption", "value": list }) };
    data.set_property(item, definition, value)
}

pub fn is_completed(item: &Item) -> bool {
    item.props()
        .get(STATUS)
        .and_then(|v| v["value"].as_array())
        .is_some_and(|ids| ids.iter().any(|id| id == COMPLETED || id == CANCELED || id == DUPLICATE))
}

/// A list filter's match on one property.
pub fn matches(props: &Map<String, Value>, definition: &str, wanted: &Value) -> bool {
    let empty = json!([]);
    let values = props.get(definition).map(|v| &v["value"]).unwrap_or(&empty);
    let list = values.as_array().cloned().unwrap_or_default();
    if let Some(option) = wanted["selectOption"].as_str() {
        list.iter().any(|v| v == option)
    } else if let Some(entity) = wanted["entityRef"].as_str() {
        list.iter().any(|v| v["entity_id"] == entity)
    } else {
        true
    }
}

/// Sorts items by one property's value.
pub fn sort_key(props: &Map<String, Value>, definition: &str) -> String {
    let Some(value) = props.get(definition) else { return String::new() };
    let first = value["value"].as_array().and_then(|a| a.first()).unwrap_or(&value["value"]);
    first.as_str().map(str::to_owned).unwrap_or_else(|| first.to_string())
}

// ---- the REST API the page uses beside GraphQL ----

fn entity(server: &Shared, id: &str) -> Value {
    let definitions = Definitions::load(&server.data);
    let properties = server
        .data
        .item(id)
        .map(|item| {
            let kind = if item.kind == "task" { "TASK" } else { "DOCUMENT" };
            rest_properties(&definitions, &item, kind)
        })
        .unwrap_or_default();
    json!({ "entity_id": id, "properties": properties })
}

async fn entity_properties(State(server): State<Shared>, Path((_, id)): Path<(String, String)>) -> Answer {
    ok(entity(&server, &id))
}

async fn many(State(server): State<Shared>, bytes: Bytes) -> Answer {
    let all: Map<String, Value> = body(&bytes)["entities"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| e["entity_id"].as_str())
        .map(|id| (id.to_owned(), entity(&server, id)))
        .collect();
    ok(Value::Object(all))
}

/// Upstream names a value `<entity>:<definition>`.
async fn remove_value(State(server): State<Shared>, Path(value): Path<String>) -> Answer {
    let (item, definition) = value.split_once(':').ok_or_else(Fail::not_found)?;
    server.data.set_property(item, definition, Value::Null)?;
    ok(json!({}))
}

async fn add_option(
    State(server): State<Shared>,
    Path((_, id, definition, option)): Path<(String, String, String, String)>,
) -> Answer {
    change_options(&server.data, &id, &definition, &json!([option]), &Value::Null)?;
    ok(json!({}))
}

async fn remove_option(
    State(server): State<Shared>,
    Path((_, id, definition, option)): Path<(String, String, String, String)>,
) -> Answer {
    change_options(&server.data, &id, &definition, &Value::Null, &json!([option]))?;
    ok(json!({}))
}

async fn change_many(
    State(server): State<Shared>,
    Path((_, id)): Path<(String, String)>,
    bytes: Bytes,
) -> Answer {
    let mut done = Vec::new();
    for change in body(&bytes)["properties"].as_array().into_iter().flatten() {
        let Some(definition) = change["property_id"].as_str() else { continue };
        change_options(&server.data, &id, definition, &change["add_option_ids"], &change["remove_option_ids"])?;
        let now = server.data.item(&id).map(|i| i.props()).unwrap_or_default();
        done.push(json!({ "property_id": definition, "option_ids": now.get(definition).map(|v| v["value"].clone()).unwrap_or(json!([])) }));
    }
    ok(json!({ "properties": done }))
}

pub(crate) fn router() -> Router<Shared> {
    Router::new()
        .route("/dss/properties/entities/bulk", post(many))
        .route("/dss/properties/entities/{kind}/{id}", get(entity_properties))
        .route("/dss/properties/entities/{kind}/{id}/options/bulk", post(change_many))
        .route(
            "/dss/properties/entities/{kind}/{id}/{definition}/options/{option}",
            post(add_option).delete(remove_option),
        )
        .route("/dss/properties/entity_properties/{value}", delete(remove_value))
        .route(
            "/dss/properties/task_settings",
            get(|| async {
                ok(json!({ "personal": { "can_edit": false, "prevent_completing_blocked_tasks": false, "scope": "personal" } }))
            }),
        )
}
