//! What the server keeps in the store, and who "I" am.
//!
//! Every item (document, task, file, folder, database, channel) is one document of that kind with
//! its facts in the root map `meta`. Personal things that are never shared (favorites, what has
//! been read, settings) are in one `state` document in the personal space.

use std::sync::Arc;

use anyhow::{Result, anyhow};
use chrono::{DateTime, SecondsFormat, Utc};
use cowork_core::{Ctx, DocMeta, SpaceInfo, SpaceKind, Store, now_ms, peer_of, user_id};
use loro::LoroValue;
use serde_json::{Map, Value, json};

pub const PERSONAL: &str = "personal";
const STATE: &str = "me-state";

/// The kinds of documents that are items a person sees in lists.
pub const ITEM_KINDS: [&str; 7] =
    ["document", "task", "file", "folder", "database", "channel", "call"];

pub struct Data {
    pub ctx: Ctx,
    pub store: Arc<Store>,
    /// When this app was started.
    pub started: u64,
}

#[derive(Clone)]
pub struct Item {
    pub id: String,
    pub space: String,
    pub kind: String,
    pub created: u64,
    pub meta: Map<String, Value>,
}

impl Item {
    pub fn text(&self, key: &str) -> Option<&str> {
        self.meta.get(key).and_then(Value::as_str)
    }

    pub fn number(&self, key: &str) -> Option<u64> {
        self.meta.get(key).and_then(Value::as_f64).map(|n| n as u64)
    }

    pub fn name(&self) -> &str {
        self.text("name").unwrap_or_default()
    }

    /// The person who made it, as the page names people.
    pub fn owner(&self) -> String {
        user_id(self.text("owner").unwrap_or_default())
    }

    pub fn updated(&self) -> u64 {
        self.number("updatedAt").unwrap_or(self.created)
    }

    pub fn parent(&self) -> Option<&str> {
        self.text("parent").filter(|p| !p.is_empty())
    }

    pub fn trashed(&self) -> Option<u64> {
        self.number("trashedAt").filter(|t| *t > 0)
    }

    /// The properties set on the item: definition id to value.
    pub fn props(&self) -> Map<String, Value> {
        self.meta.get("props").and_then(Value::as_object).cloned().unwrap_or_default()
    }
}

/// RFC 3339, the form the page reads times in.
pub fn time(ms: u64) -> String {
    DateTime::<Utc>::from_timestamp_millis(ms as i64)
        .unwrap_or_default()
        .to_rfc3339_opts(SecondsFormat::Millis, true)
}

pub fn parse_time(text: &str) -> Option<u64> {
    DateTime::parse_from_rfc3339(text).ok().map(|t| t.timestamp_millis().max(0) as u64)
}

pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn loro(value: &Value) -> LoroValue {
    LoroValue::from(value.clone())
}

impl Data {
    pub fn new(ctx: Ctx) -> Result<Self> {
        let store = ctx.store.clone();
        let data = Self { ctx, store, started: now_ms() };
        if data.store.meta(PERSONAL).is_none() {
            data.store.create_space(PERSONAL, "Personal", SpaceKind::Personal, &[])?;
        }
        if data.store.meta(STATE).is_none() {
            data.store.create(STATE, PERSONAL, "state")?;
        }
        Ok(data)
    }

    /// This person: peer id and name. Remembered, so the app knows itself while the network
    /// program is still starting.
    pub fn me(&self) -> (String, String) {
        let kept = self.state("identity", "me");
        if let Some(me) = self.ctx.link.me() {
            let now = json!({ "id": me.id, "name": me.name });
            if kept.as_ref() != Some(&now) {
                let _ = self.set_state("identity", "me", now);
            }
            return (me.id, me.name);
        }
        let kept = kept.unwrap_or_default();
        (
            kept["id"].as_str().unwrap_or("me").to_owned(),
            kept["name"].as_str().unwrap_or("Me").to_owned(),
        )
    }

    pub fn my_user_id(&self) -> String {
        user_id(&self.me().0)
    }

    /// The name of a person named by user id.
    pub fn name_of(&self, user: &str) -> String {
        let peer = peer_of(user);
        let (me, my_name) = self.me();
        if peer == me {
            return my_name;
        }
        self.ctx
            .link
            .friends()
            .into_iter()
            .find(|f| f.id == peer)
            .map(|f| f.name)
            .or_else(|| {
                self.store.spaces().into_iter().find_map(|s| s.members.get(peer).cloned())
            })
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "Unknown".into())
    }

    /// Whether this person can see a space: their own, or one that names them.
    pub fn mine(&self, space: &str) -> bool {
        space == PERSONAL
            || self.store.space(space).is_some_and(|s| s.members.contains_key(&self.me().0))
    }

    /// The spaces shared with others that this person is in.
    pub fn shared_spaces(&self) -> Vec<SpaceInfo> {
        let me = self.me().0;
        self.store
            .spaces()
            .into_iter()
            .filter(|s| s.kind != SpaceKind::Personal && s.members.contains_key(&me))
            .collect()
    }

    pub fn item(&self, id: &str) -> Option<Item> {
        let meta = self.store.meta(id)?;
        if meta.deleted.is_some() || !self.mine(&meta.space) {
            return None;
        }
        Some(self.load(meta))
    }

    fn load(&self, meta: DocMeta) -> Item {
        let map = |name: &str| {
            self.store
                .read(&meta.id, |doc| doc.get_map(name).get_deep_value())
                .ok()
                .and_then(|v| serde_json::to_value(v).ok())
                .and_then(|v| v.as_object().cloned())
                .unwrap_or_default()
        };
        let mut facts = map("meta");
        // A call's record is kept by the calls part, in a map of its own.
        if meta.kind == "call"
            && let Some(record) = map("call")
                .get("record")
                .and_then(Value::as_str)
                .and_then(|r| serde_json::from_str::<Value>(r).ok())
        {
            facts.entry("owner").or_insert_with(|| json!(peer_of(record["createdBy"].as_str().unwrap_or_default())));
            facts.entry("name").or_insert_with(|| record["channelName"].clone());
            facts.insert("record".into(), record);
        }
        Item { id: meta.id, space: meta.space, kind: meta.kind, created: meta.created, meta: facts }
    }

    /// Every item of these kinds that this person can see, trashed ones included. The files that
    /// only sit inside other things (`static`) are not items in that sense.
    pub fn items(&self, kinds: &[&str]) -> Vec<Item> {
        let mut all = self.of_kinds(kinds);
        all.retain(|i| i.meta.get("static") != Some(&Value::Bool(true)));
        all
    }

    /// Every file, the ones inside other things included.
    pub fn all_files(&self) -> Vec<Item> {
        self.of_kinds(&["file"])
    }

    fn of_kinds(&self, kinds: &[&str]) -> Vec<Item> {
        kinds
            .iter()
            .flat_map(|kind| self.store.of_kind(kind))
            .filter(|meta| self.mine(&meta.space))
            .map(|meta| self.load(meta))
            .collect()
    }

    /// The folder an item is filed in, if it is still there.
    pub fn space_for_parent(&self, parent: Option<&str>) -> String {
        parent
            .and_then(|p| self.item(p))
            .map(|p| p.space)
            .unwrap_or_else(|| PERSONAL.into())
    }

    pub fn create(&self, id: &str, space: &str, kind: &str, facts: Value) -> Result<Item> {
        let meta = self.store.create(id, space, kind)?;
        let now = now_ms();
        let mut facts = facts.as_object().cloned().unwrap_or_default();
        facts.entry("owner").or_insert_with(|| json!(self.me().0));
        facts.entry("updatedAt").or_insert_with(|| json!(now));
        self.store.write(id, |doc| {
            let map = doc.get_map("meta");
            for (key, value) in &facts {
                if !value.is_null() {
                    map.insert(key, loro(value))?;
                }
            }
            Ok(())
        })?;
        Ok(self.load(meta))
    }

    /// Changes facts of an item and stamps it as updated. `null` removes a fact.
    pub fn update(&self, id: &str, facts: Value) -> Result<()> {
        let item = self.item(id).ok_or_else(|| anyhow!("no such item"))?;
        let mut facts = facts.as_object().cloned().unwrap_or_default();
        facts.entry("updatedAt").or_insert_with(|| json!(now_ms()));
        self.store.write(&item.id, |doc| {
            let map = doc.get_map("meta");
            for (key, value) in &facts {
                if value.is_null() {
                    map.delete(key)?;
                } else {
                    map.insert(key, loro(value))?;
                }
            }
            Ok(())
        })
    }

    /// Sets or clears one property of an item.
    pub fn set_property(&self, id: &str, definition: &str, value: Value) -> Result<()> {
        let item = self.item(id).ok_or_else(|| anyhow!("no such item"))?;
        let mut props = item.props();
        if value.is_null() {
            props.remove(definition);
        } else {
            props.insert(definition.to_owned(), value);
        }
        self.update(id, json!({ "props": props }))
    }

    // ---- personal state: never leaves this computer ----

    pub fn state(&self, table: &str, key: &str) -> Option<Value> {
        self.store
            .read(STATE, |doc| doc.get_map(table).get(key).map(|v| v.get_deep_value()))
            .ok()
            .flatten()
            .and_then(|v| serde_json::to_value(v).ok())
    }

    pub fn states(&self, table: &str) -> Map<String, Value> {
        self.store
            .read(STATE, |doc| doc.get_map(table).get_deep_value())
            .ok()
            .and_then(|v| serde_json::to_value(v).ok())
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default()
    }

    pub fn set_state(&self, table: &str, key: &str, value: Value) -> Result<()> {
        self.store.write(STATE, |doc| {
            let map = doc.get_map(table);
            if value.is_null() {
                map.delete(key)?;
            } else {
                map.insert(key, loro(&value))?;
            }
            Ok(())
        })
    }
}
