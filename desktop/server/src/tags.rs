//! Tags and properties a person makes themselves. Each is a `property` document in the space of
//! its owner: the person's own, or the team's, whose members then all have it.

use anyhow::{Result, anyhow, bail};
use cowork_core::Origin;
use serde_json::{Map, Value, json};

use crate::account::team_space;
use crate::data::{Data, PERSONAL, new_id};

/// The space a scope means.
pub fn space_of(data: &Data, scope: &str) -> Result<String> {
    match scope {
        "TEAM" => team_space(data).map(|t| t.id).ok_or_else(|| anyhow!("make a team first")),
        _ => Ok(PERSONAL.to_owned()),
    }
}

/// The id of the tag set of a space: the same for everybody in it.
pub fn tag_set_id(data: &Data, space: &str) -> String {
    if space == PERSONAL { format!("tags-{}", data.me().0) } else { format!("tags-{space}") }
}

pub fn ensure_tag_set(data: &Data, scope: &str) -> Result<String> {
    let space = space_of(data, scope)?;
    let id = tag_set_id(data, &space);
    if data.item(&id).is_none() {
        data.create(&id, &space, "property", json!({ "name": "Tags", "dataType": "TAG", "multi": true, "options": {} }))?;
    }
    Ok(id)
}

fn options(data: &Data, definition: &str) -> Result<Map<String, Value>> {
    let item = data.item(definition).filter(|i| i.kind == "property").ok_or_else(|| anyhow!("no such property"))?;
    Ok(item.meta.get("options").and_then(Value::as_object).cloned().unwrap_or_default())
}

/// A stored value from upstream's "string or number" input.
fn plain(value: &Value) -> Value {
    value.get("string").or_else(|| value.get("number")).cloned().unwrap_or_else(|| value.clone())
}

pub fn add_option(data: &Data, definition: &str, input: &Value) -> Result<String> {
    let mut all = options(data, definition)?;
    let id = input["id"].as_str().map(str::to_owned).unwrap_or_else(new_id);
    let order = input["displayOrder"].as_f64().unwrap_or(all.len() as f64);
    all.insert(id.clone(), json!({ "value": plain(&input["value"]), "order": order, "color": input["color"] }));
    data.update(definition, json!({ "options": all }))?;
    Ok(id)
}

pub fn change_option(data: &Data, definition: &str, option: &str, input: &Value) -> Result<()> {
    let mut all = options(data, definition)?;
    let Some(found) = all.get_mut(option) else { bail!("no such option") };
    for (from, to) in [("value", "value"), ("color", "color"), ("displayOrder", "order")] {
        if !input[from].is_null() {
            found[to] = input[from].clone();
        }
    }
    data.update(definition, json!({ "options": all }))
}

pub fn remove_option(data: &Data, definition: &str, option: &str) -> Result<()> {
    let mut all = options(data, definition)?;
    all.remove(option);
    data.update(definition, json!({ "options": all }))
}

pub fn create_definition(data: &Data, input: &Value) -> Result<String> {
    let space = space_of(data, input["scope"].as_str().unwrap_or_default())?;
    let id = new_id();
    let options: Map<String, Value> = input["options"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|o| (new_id(), json!({ "value": plain(&o["value"]), "order": o["displayOrder"] })))
        .collect();
    data.create(
        &id,
        &space,
        "property",
        json!({
            "name": input["displayName"], "dataType": input["dataType"],
            "multi": input["isMultiSelect"], "entityType": input["specificEntityType"], "options": options,
        }),
    )?;
    Ok(id)
}

/// Removes a property somebody made; the system's own stay.
pub fn delete_definition(data: &Data, definition: &str) -> Result<()> {
    data.item(definition).filter(|i| i.kind == "property").ok_or_else(|| anyhow!("no such property"))?;
    Ok(data.store.delete(definition, Origin::Local)?)
}
