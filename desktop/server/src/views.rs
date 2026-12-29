//! Saved views: named sets of filters, the person's own.

use anyhow::{Result, anyhow, bail};
use cowork_core::now_ms;
use serde_json::{Value, json};

use crate::data::{Data, time};

const TABLE: &str = "views";

/// The views of one kind (all when `None`), in the order they were given, then oldest first.
pub fn list(data: &Data, kind: Option<&str>) -> Vec<Value> {
    let mut all: Vec<Value> = data
        .states(TABLE)
        .into_values()
        .filter(|v| kind.is_none_or(|k| v["config"]["kind"] == k))
        .collect();
    all.sort_by_key(|v| (v["position"].as_u64().unwrap_or(u64::MAX), v["createdAt"].as_str().map(str::to_owned)));
    all.iter().map(shown).collect()
}

fn shown(view: &Value) -> Value {
    let mut view = view.clone();
    view["__typename"] = json!("GraphqlSavedView");
    view
}

pub fn get(data: &Data, id: &str) -> Value {
    data.state(TABLE, id).map(|v| shown(&v)).unwrap_or(Value::Null)
}

pub fn create(data: &Data, input: &Value) -> Result<Value> {
    let id = input["id"].as_str().filter(|i| !i.is_empty()).ok_or_else(|| anyhow!("a view needs an id"))?;
    let now = time(now_ms());
    let view = json!({
        "id": id, "ownerId": data.my_user_id(), "name": input["name"], "config": input["config"],
        "sharedTeamId": null, "revision": 1, "appearance": input["appearance"],
        "createdAt": now, "updatedAt": now,
    });
    data.set_state(TABLE, id, view)?;
    Ok(get(data, id))
}

fn current(data: &Data, input: &Value) -> Result<Value> {
    let id = input["id"].as_str().unwrap_or_default();
    let view = data.state(TABLE, id).ok_or_else(|| anyhow!("no such view"))?;
    if input["expectedRevision"].as_u64().is_some_and(|r| Some(r) != view["revision"].as_u64()) {
        bail!("the view changed in another window");
    }
    Ok(view)
}

pub fn update(data: &Data, input: &Value) -> Result<Value> {
    let mut view = current(data, input)?;
    for key in ["name", "config", "appearance"] {
        if !input[key].is_null() {
            view[key] = input[key].clone();
        }
    }
    view["revision"] = json!(view["revision"].as_u64().unwrap_or(1) + 1);
    view["updatedAt"] = json!(time(now_ms()));
    let id = view["id"].as_str().unwrap_or_default().to_owned();
    data.set_state(TABLE, &id, view)?;
    Ok(get(data, &id))
}

pub fn delete(data: &Data, input: &Value) -> Result<Value> {
    let view = current(data, input)?;
    data.set_state(TABLE, view["id"].as_str().unwrap_or_default(), Value::Null)?;
    Ok(view["id"].clone())
}

pub fn reorder(data: &Data, input: &Value) -> Result<Value> {
    for (position, id) in input["ids"].as_array().into_iter().flatten().filter_map(Value::as_str).enumerate() {
        if let Some(mut view) = data.state(TABLE, id) {
            view["position"] = json!(position);
            data.set_state(TABLE, id, view)?;
        }
    }
    Ok(json!(list(data, input["kind"].as_str())))
}
