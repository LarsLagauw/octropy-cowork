//! What a person does with items: rename, move, trash, delete, copy, share, favorite.

use anyhow::{Result, anyhow, bail};
use cowork_core::{Origin, now_ms};
use serde_json::{Value, json};

use crate::data::{Data, Item, PERSONAL, new_id};

/// The document holding what is written in a markdown document or task.
pub fn content_id(id: &str) -> String {
    format!("{id}-c")
}

fn item(data: &Data, id: &str) -> Result<Item> {
    data.item(id).ok_or_else(|| anyhow!("no such item"))
}

pub fn rename(data: &Data, id: &str, name: &str) -> Result<()> {
    data.update(id, json!({ "name": name }))
}

/// The items filed directly in a folder.
pub fn children(data: &Data, folder: &str) -> Vec<Item> {
    data.items(&crate::data::ITEM_KINDS)
        .into_iter()
        .filter(|i| i.parent() == Some(folder))
        .collect()
}

/// Puts an item and everything in it into a space, so that its members get it.
pub fn share(data: &Data, id: &str, space: &str) -> Result<()> {
    let item = item(data, id)?;
    if item.space == space {
        return Ok(());
    }
    if space == PERSONAL {
        bail!("something shared cannot be made private again");
    }
    data.store.share(id, space)?;
    let content = content_id(id);
    if data.store.meta(&content).is_some() {
        data.store.share(&content, space)?;
    }
    if item.kind == "folder" {
        for child in children(data, id) {
            share(data, &child.id, space)?;
        }
    }
    Ok(())
}

/// Files an item in a folder, or at the top. Filing into a shared folder shares it.
pub fn move_to(data: &Data, id: &str, folder: Option<&str>) -> Result<()> {
    if let Some(folder) = folder {
        let target = item(data, folder)?;
        // A folder cannot go into itself or into something it holds.
        let mut up = Some(target.id.clone());
        while let Some(here) = up {
            if here == id {
                bail!("a folder cannot hold itself");
            }
            up = data.item(&here).and_then(|i| i.parent().map(str::to_owned));
        }
        if target.space != PERSONAL {
            share(data, id, &target.space)?;
        }
    }
    data.update(id, json!({ "parent": folder }))
}

pub fn trash(data: &Data, id: &str, on: bool) -> Result<()> {
    let at = on.then(now_ms);
    data.update(id, json!({ "trashedAt": at }))?;
    if item(data, id)?.kind == "folder" {
        for child in children(data, id) {
            trash(data, &child.id, on)?;
        }
    }
    Ok(())
}

pub fn delete(data: &Data, id: &str) -> Result<()> {
    let item = item(data, id)?;
    if item.kind == "folder" {
        for child in children(data, id) {
            delete(data, &child.id)?;
        }
    }
    let content = content_id(id);
    if data.store.meta(&content).is_some() {
        data.store.delete(&content, Origin::Local)?;
    }
    data.store.delete(id, Origin::Local)
}

/// A copy of one item (of a folder: the folder alone is not worth copying).
pub fn duplicate(data: &Data, id: &str, name: Option<&str>) -> Result<Item> {
    let original = item(data, id)?;
    let name = name.map(str::to_owned).unwrap_or_else(|| format!("{} (copy)", original.name()));
    copy_into(data, id, &name, &original.space)
}

fn copy_into(data: &Data, id: &str, name: &str, space: &str) -> Result<Item> {
    let original = item(data, id)?;
    if matches!(original.kind.as_str(), "folder" | "channel" | "call") {
        bail!("this cannot be copied");
    }
    // A database's rows live in its own document, under ids the copy must not share.
    if original.kind == "database" {
        return crate::databases::duplicate(data, id, name, space);
    }
    let mut facts = Value::Object(original.meta.clone());
    facts["name"] = json!(name);
    facts["owner"] = json!(data.me().0);
    facts["updatedAt"] = json!(now_ms());
    let copy_id = new_id();
    let copy = data.create(&copy_id, space, &original.kind, facts)?;
    if original.kind == "file" {
        let file = data.store.json(id)?["file"].clone();
        data.store.write(&copy_id, |doc| {
            let map = doc.get_map("file");
            for (k, v) in file.as_object().into_iter().flatten() {
                map.insert(k, loro::LoroValue::from(v.clone()))?;
            }
            Ok(())
        })?;
    }
    let content = content_id(id);
    if data.store.meta(&content).is_some() {
        let snapshot = data.store.snapshot(&content)?;
        data.store.create(&content_id(&copy_id), space, "content")?;
        data.store.import(&content_id(&copy_id), &snapshot, Origin::Local)?;
    }
    Ok(copy)
}

/// Whether everyone in `space` is also in `other`.
fn reaches(data: &Data, space: &str, other: &str) -> bool {
    let members = |id: &str| data.store.space(id).map(|s| s.members).unwrap_or_default();
    let has = members(other);
    let wanted = members(space);
    !wanted.is_empty() && wanted.keys().all(|m| has.contains_key(m))
}

/// What a message carries goes to the people who can read it: a private item moves to their space,
/// and one already shared somewhere they are not is copied there. Returns the id to send.
pub fn hand_over(data: &Data, id: &str, space: &str, may_copy: bool) -> Result<String> {
    let Some(found) = data.item(id) else { return Ok(id.to_owned()) };
    let stays = space == PERSONAL
        || found.space == space
        || matches!(found.kind.as_str(), "channel" | "call")
        || (found.space != PERSONAL && reaches(data, space, &found.space));
    if stays {
        return Ok(id.to_owned());
    }
    if found.space == PERSONAL {
        share(data, id, space)?;
        return Ok(id.to_owned());
    }
    if may_copy && found.kind != "folder" {
        return Ok(copy_into(data, id, found.name(), space)?.id);
    }
    Ok(id.to_owned())
}

/// Upstream's share settings, as far as they make sense here: with the team or with the people of
/// a channel. There are no links for others, and nothing shared can be taken back.
pub fn set_sharing(data: &Data, id: &str, policy: &Value) -> Result<()> {
    let found = item(data, id)?;
    let mut to = Vec::new();
    if let Some(level) = policy.get("teamShareAccessLevel") {
        let team = crate::account::team_space(data);
        match (level.is_null(), team) {
            (false, Some(team)) => to.push(team.id),
            (false, None) => bail!("make a team first, in Settings, Team"),
            (true, Some(team)) if found.space == team.id => {
                bail!("something shared cannot be made private again")
            }
            (true, _) => {}
        }
    }
    for change in policy["channelSharePermissions"].as_array().into_iter().flatten() {
        if change["operation"].as_str().is_some_and(|o| o.eq_ignore_ascii_case("remove")) {
            bail!("something shared cannot be made private again");
        }
        let channel = change["channelId"].as_str().unwrap_or_default();
        to.push(item(data, channel)?.space);
    }
    if policy["linkShare"].is_object() || policy["linkShare"].is_string() {
        bail!("there are no share links here; share with a friend or the team");
    }
    for space in to {
        if space == PERSONAL || found.space == space || reaches(data, &space, &found.space) {
            continue;
        }
        if item(data, id)?.space != PERSONAL {
            bail!("this is already shared elsewhere; send it in a message to give others a copy");
        }
        share(data, id, &space)?;
    }
    Ok(())
}

// ---- favorites (personal) ----

/// Favorites in their order: entity id and what it is.
pub fn favorites(data: &Data) -> Vec<(String, Value)> {
    let mut all: Vec<_> = data.states("favorites").into_iter().collect();
    all.sort_by(|a, b| {
        let order = |v: &Value| v["order"].as_f64().unwrap_or(0.0);
        order(&a.1).total_cmp(&order(&b.1))
    });
    all
}

pub fn set_favorite(data: &Data, id: &str, entity_type: &str, on: bool) -> Result<()> {
    let value = if on {
        let order = favorites(data).last().and_then(|f| f.1["order"].as_f64()).unwrap_or(0.0) + 1.0;
        json!({ "entityType": entity_type, "order": order, "created": now_ms() })
    } else {
        Value::Null
    };
    data.set_state("favorites", id, value)
}

pub fn reorder_favorites(data: &Data, ids: &[String]) -> Result<()> {
    for (order, id) in ids.iter().enumerate() {
        if let Some(mut value) = data.state("favorites", id) {
            value["order"] = json!(order as f64);
            data.set_state("favorites", id, value)?;
        }
    }
    Ok(())
}
