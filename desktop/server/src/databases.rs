//! Databases: tables of typed columns, rows and views. One document of kind `database` holds one,
//! its facts in `meta` like every item and the rest in flat maps with one key per table, column,
//! option, view and cell, so that edits by different people merge.

pub mod agents;
mod api;
mod ops;
#[cfg(test)]
mod test;
mod values;

pub use api::{
    History, create, duplicate, router, row_item, rows, run, search_rows, view_rows, watch,
};
pub use ops::apply;

use std::collections::BTreeMap;

use anyhow::{Result, anyhow};
use databases_types::position::Position;
use databases_types::views::{DatabaseView, LaneKey};
use databases_types::{ColumnId, ColumnKind, Formula, OptionId, RowId, TableId, ViewId};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::{Map, Value, json};

use crate::data::Data;

const MAPS: [&str; 6] = ["tables", "columns", "options", "rows", "views", "positions"];

#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub struct Table {
    pub name: String,
    pub at: Position,
    /// Grows with every change to the table; what an open page compares.
    #[serde(default)]
    pub version: i64,
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub struct Column {
    pub table: TableId,
    pub name: String,
    pub at: Position,
    pub kind: ColumnKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub formula: Option<Formula>,
    /// Its first value may still settle what type it is.
    #[serde(default)]
    pub infer: bool,
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
pub struct Choice {
    /// A label, or a number for a column of numbers to choose from.
    pub value: Value,
    #[serde(default)]
    pub color: Option<String>,
    pub at: Position,
}

#[derive(Clone, PartialEq)]
pub struct Row {
    pub table: TableId,
    pub at: Position,
    pub created: u64,
    pub updated: u64,
    /// The peer who added it.
    pub by: String,
    /// Cells as upstream keeps property values: `{type, value}`.
    pub cells: BTreeMap<ColumnId, Value>,
}

/// One database, read from its document.
#[derive(Clone, Default, PartialEq)]
pub struct Db {
    pub tables: BTreeMap<TableId, Table>,
    pub columns: BTreeMap<ColumnId, Column>,
    pub options: BTreeMap<(ColumnId, OptionId), Choice>,
    pub rows: BTreeMap<RowId, Row>,
    pub views: BTreeMap<ViewId, DatabaseView>,
    /// Where a board's cards were put by hand.
    pub positions: BTreeMap<(ViewId, RowId), (LaneKey, Position)>,
}

/// An id as the text it is everywhere else.
pub fn key<T: Serialize>(id: &T) -> String {
    serde_json::to_value(id).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default()
}

pub fn parse<T: DeserializeOwned>(text: &str) -> Option<T> {
    serde_json::from_value(Value::String(text.to_owned())).ok()
}

fn read<T: DeserializeOwned>(value: &Value) -> Option<T> {
    serde_json::from_value(value.clone()).ok()
}

impl Db {
    pub fn tables_in_order(&self) -> Vec<(TableId, &Table)> {
        let mut all: Vec<_> = self.tables.iter().map(|(id, t)| (*id, t)).collect();
        all.sort_by(|a, b| (&a.1.at, a.0).cmp(&(&b.1.at, b.0)));
        all
    }

    pub fn columns_of(&self, table: TableId) -> Vec<(ColumnId, &Column)> {
        let mut all: Vec<_> =
            self.columns.iter().filter(|(_, c)| c.table == table).map(|(id, c)| (*id, c)).collect();
        all.sort_by(|a, b| (&a.1.at, a.0).cmp(&(&b.1.at, b.0)));
        all
    }

    pub fn choices(&self, column: ColumnId) -> Vec<(OptionId, &Choice)> {
        let mut all: Vec<_> = self
            .options
            .iter()
            .filter(|((c, _), _)| *c == column)
            .map(|((_, id), o)| (*id, o))
            .collect();
        all.sort_by(|a, b| (&a.1.at, a.0).cmp(&(&b.1.at, b.0)));
        all
    }

    pub fn rows_of(&self, table: TableId) -> Vec<(RowId, &Row)> {
        let mut all: Vec<_> =
            self.rows.iter().filter(|(_, r)| r.table == table).map(|(id, r)| (*id, r)).collect();
        all.sort_by(|a, b| (&a.1.at, a.0).cmp(&(&b.1.at, b.0)));
        all
    }

    pub fn views_of(&self, table: TableId) -> Vec<&DatabaseView> {
        let mut all: Vec<_> = self.views.values().filter(|v| v.table_id == table).collect();
        all.sort_by(|a, b| (&a.position, a.id).cmp(&(&b.position, b.id)));
        all
    }

    /// What a row is called: the text of its first column.
    pub fn title(&self, row: &Row, data: &Data) -> String {
        self.columns_of(row.table)
            .first()
            .and_then(|(id, _)| row.cells.get(id).map(|v| values::text(self, *id, v, data)))
            .unwrap_or_default()
    }

    /// The document's flat maps, as this database would be written.
    fn flat(&self) -> BTreeMap<(usize, String), Value> {
        let mut out = BTreeMap::new();
        for (id, t) in &self.tables {
            out.insert((0, key(id)), json!(t));
        }
        for (id, c) in &self.columns {
            out.insert((1, key(id)), json!(c));
        }
        for ((column, id), o) in &self.options {
            out.insert((2, format!("{}/{}", key(column), key(id))), json!(o));
        }
        for (id, row) in &self.rows {
            let id = key(id);
            out.insert((3, format!("{id}/table")), json!(row.table));
            out.insert((3, format!("{id}/at")), json!(row.at));
            out.insert((3, format!("{id}/created")), json!(row.created));
            out.insert((3, format!("{id}/updated")), json!(row.updated));
            out.insert((3, format!("{id}/by")), json!(row.by));
            for (column, value) in &row.cells {
                out.insert((3, format!("{id}/{}", key(column))), value.clone());
            }
        }
        for (id, view) in &self.views {
            out.insert((4, key(id)), json!(view));
        }
        for ((view, row), place) in &self.positions {
            out.insert((5, format!("{}/{}", key(view), key(row))), json!(place));
        }
        out
    }

    /// Reads the maps of a document's JSON. What cannot be read is left out.
    fn from_json(doc: &Value) -> Self {
        let empty = Map::new();
        let map = |name: &str| doc[name].as_object().unwrap_or(&empty);
        let mut db = Db::default();
        for (id, value) in map("tables") {
            if let (Some(id), Some(table)) = (parse(id), read(value)) {
                db.tables.insert(id, table);
            }
        }
        for (id, value) in map("columns") {
            if let (Some(id), Some(column)) = (parse::<ColumnId>(id), read::<Column>(value))
                && db.tables.contains_key(&column.table)
            {
                db.columns.insert(id, column);
            }
        }
        for (id, value) in map("options") {
            let Some((column, option)) = id.split_once('/') else { continue };
            if let (Some(column), Some(option), Some(choice)) = (parse(column), parse(option), read(value))
                && db.columns.contains_key(&column)
            {
                db.options.insert((column, option), choice);
            }
        }
        let mut cells: BTreeMap<&str, BTreeMap<&str, &Value>> = BTreeMap::new();
        for (id, value) in map("rows") {
            if let Some((row, field)) = id.split_once('/') {
                cells.entry(row).or_default().insert(field, value);
            }
        }
        for (id, fields) in cells {
            // A row somebody removed while another edited it has no table left: it stays gone.
            let (Some(id), Some(table), Some(at)) = (
                parse::<RowId>(id),
                fields.get("table").and_then(|v| read::<TableId>(v)),
                fields.get("at").and_then(|v| read::<Position>(v)),
            ) else {
                continue;
            };
            if !db.tables.contains_key(&table) {
                continue;
            }
            let number = |name: &str| fields.get(name).and_then(|v| v.as_u64()).unwrap_or(0);
            let row = Row {
                table,
                at,
                created: number("created"),
                updated: number("updated"),
                by: fields.get("by").and_then(|v| v.as_str()).unwrap_or_default().to_owned(),
                cells: fields
                    .iter()
                    .filter_map(|(field, value)| {
                        let column: ColumnId = parse(field)?;
                        db.columns.contains_key(&column).then(|| (column, (*value).clone()))
                    })
                    .collect(),
            };
            db.rows.insert(id, row);
        }
        for (id, value) in map("views") {
            if let (Some(id), Some(view)) = (parse(id), read::<DatabaseView>(value))
                && db.tables.contains_key(&view.table_id)
            {
                db.views.insert(id, view);
            }
        }
        for (id, value) in map("positions") {
            let Some((view, row)) = id.split_once('/') else { continue };
            if let (Some(view), Some(row), Some(place)) = (parse(view), parse(row), read(value))
                && db.views.contains_key(&view)
                && db.rows.contains_key(&row)
            {
                db.positions.insert((view, row), place);
            }
        }
        db
    }
}

/// The database with this id, if this person has it.
pub fn load(data: &Data, id: &str) -> Result<Db> {
    data.item(id).filter(|i| i.kind == "database").ok_or_else(|| anyhow!("no such database"))?;
    Ok(Db::from_json(&data.store.json(id)?))
}

/// Writes what changed between `before` and `after`, in one commit.
pub fn save(data: &Data, id: &str, before: &Db, after: &Db) -> Result<()> {
    let (old, new) = (before.flat(), after.flat());
    if old == new {
        return Ok(());
    }
    data.store.write(id, |doc| {
        for (map, k) in old.keys().filter(|k| !new.contains_key(k)) {
            doc.get_map(MAPS[*map]).delete(k)?;
        }
        for (k, value) in new.iter().filter(|(k, v)| old.get(k) != Some(v)) {
            doc.get_map(MAPS[k.0]).insert(&k.1, loro::LoroValue::from(value.clone()))?;
        }
        Ok(())
    })
}
