//! The database tools agents get over MCP: columns and values by their names, not their ids.

use anyhow::{Result, anyhow, bail};
use axum::http::StatusCode;
use cowork_core::user_id;
use databases_types::{
    CellValue, CellWrite, ColumnChange, ColumnId, ColumnKind, DatabaseOp, EntityKind, EntityRef, NewColumn,
    NewOption, OptionId, OptionRef, RowChange, RowChanges, RowId, RowsChange, TableChange, TableId,
};
use serde_json::{Map, Value, json};

use super::values::{self, Read};
use super::{Db, create, key, load, parse, run};
use crate::data::{Data, time};
use crate::mcp::{find, folder_of, person};
use crate::Shared;

const TYPES: [&str; 10] =
    ["text", "number", "percentage", "checkbox", "date", "date_range", "link", "select", "multi_select", "person"];

pub fn tools(tool: fn(&str, &str, bool, Value, &[&str]) -> Value) -> Vec<Value> {
    let item = json!({ "type": "string", "description": "Database id, or its name when unique." });
    let table = json!({ "type": "string", "description": "Table name; the first table when left out." });
    let columns = json!({ "type": "array", "items": { "type": "object", "properties": {
        "name": { "type": "string" }, "type": { "type": "string", "enum": TYPES },
        "options": { "type": "array", "items": { "type": "string" }, "description": "For select and multi_select." },
    }, "required": ["name"] } });
    let rows = json!({ "type": "array", "items": { "type": "object" },
        "description": "One object per row, from column name to value. Dates are YYYY-MM-DD; a date_range is \"start/end\"; choices are their labels (new ones are added); people are names or \"me\"." });
    vec![
        tool("read_database", "Reads a database: its tables, their columns, and rows of one table.", true, json!({
            "item": item, "table": table, "limit": { "type": "integer", "minimum": 1 }, "offset": { "type": "integer", "minimum": 0 },
        }), &["item"]),
        tool("create_database", "Makes a database. Its first column titles the rows.", false, json!({
            "name": { "type": "string" }, "columns": columns, "rows": rows,
            "folder": { "type": "string", "description": "Folder id or name to put it in." },
        }), &["name"]),
        tool("add_rows", "Adds rows to a database table.", false, json!({ "item": item, "table": table, "rows": rows }), &["item", "rows"]),
        tool("update_rows", "Changes cells of rows. Null empties a cell.", false, json!({
            "item": item, "table": table,
            "rows": { "type": "array", "items": { "type": "object", "properties": {
                "id": { "type": "string" }, "values": { "type": "object" } }, "required": ["id", "values"] } },
        }), &["item", "rows"]),
        tool("delete_rows", "Removes rows of a database table for good.", false, json!({
            "item": item, "table": table, "ids": { "type": "array", "items": { "type": "string" } },
        }), &["item", "ids"]),
        tool("change_columns", "Adds, renames and removes columns of a table, or adds a table. Removing a column loses its values.", false, json!({
            "item": item, "table": table, "new_table": { "type": "string", "description": "Add a table of this name and work on it." },
            "add": columns,
            "rename": { "type": "array", "items": { "type": "object", "properties": {
                "from": { "type": "string" }, "to": { "type": "string" } }, "required": ["from", "to"] } },
            "remove": { "type": "array", "items": { "type": "string" } },
        }), &["item"]),
    ]
}

fn database(data: &Data, args: &Value) -> Result<(String, Db)> {
    let wanted = args["item"].as_str().filter(|s| !s.is_empty()).ok_or_else(|| anyhow!("`item` is needed"))?;
    let item = find(data, wanted, &["database"])?;
    let db = load(data, &item.id)?;
    Ok((item.id, db))
}

fn table(db: &Db, args: &Value) -> Result<TableId> {
    let all = db.tables_in_order();
    let found = match args["table"].as_str().filter(|s| !s.is_empty()) {
        Some(name) => all.iter().find(|(id, t)| t.name.eq_ignore_ascii_case(name) || key(id) == name),
        None => all.first(),
    };
    found.map(|(id, _)| *id).ok_or_else(|| {
        anyhow!("no such table; there are: {}", all.iter().map(|(_, t)| t.name.as_str()).collect::<Vec<_>>().join(", "))
    })
}

fn column(db: &Db, table: TableId, name: &str) -> Result<ColumnId> {
    let all = db.columns_of(table);
    all.iter()
        .find(|(id, c)| c.name.eq_ignore_ascii_case(name) || key(id) == name)
        .map(|(id, _)| *id)
        .ok_or_else(|| {
            anyhow!("no column {name:?}; there are: {}", all.iter().map(|(_, c)| c.name.as_str()).collect::<Vec<_>>().join(", "))
        })
}

fn kind_name(kind: ColumnKind) -> String {
    match kind {
        ColumnKind::Boolean => "checkbox".into(),
        ColumnKind::Select { multi: false } => "select".into(),
        ColumnKind::Select { multi: true } | ColumnKind::Tag => "multi_select".into(),
        ColumnKind::DateRange => "date_range".into(),
        ColumnKind::Entity { target: EntityKind::User, .. } => "person".into(),
        other => other.to_string(),
    }
}

fn kind_named(name: &str) -> Result<ColumnKind> {
    Ok(match name {
        "" | "text" => ColumnKind::Text,
        "number" => ColumnKind::Number,
        "percentage" => ColumnKind::Percentage,
        "checkbox" => ColumnKind::Boolean,
        "date" => ColumnKind::Date,
        "date_range" => ColumnKind::DateRange,
        "link" => ColumnKind::Link,
        "select" => ColumnKind::Select { multi: false },
        "multi_select" => ColumnKind::Select { multi: true },
        "person" => ColumnKind::Entity { target: EntityKind::User, multi: true },
        other => bail!("there is no column type {other:?}; use one of {}", TYPES.join(", ")),
    })
}

/// Applies ops the way the page does, so that undo and live updates work alike.
fn apply(server: &Shared, id: &str, ops: &[DatabaseOp]) -> Result<Value> {
    if ops.is_empty() {
        return Ok(json!({}));
    }
    let (status, answer) = run(server, id, ops, &Value::Null)?;
    if status != StatusCode::OK {
        bail!("{}", answer["message"].as_str().unwrap_or("refused"));
    }
    Ok(answer)
}

fn add_column(table: TableId, spec: &Value) -> Result<DatabaseOp> {
    let name = spec["name"].as_str().ok_or_else(|| anyhow!("a column needs a name"))?;
    let kind = kind_named(spec["type"].as_str().unwrap_or_default())?;
    let options = spec["options"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(|label| NewOption { id: OptionId::generate(), label: label.to_owned() })
        .collect();
    Ok(DatabaseOp::Column {
        table,
        column: ColumnId::generate(),
        change: ColumnChange::Create {
            definition: NewColumn::New { name: name.to_owned(), kind, options, infer_type: false },
            after: None,
        },
    })
}

/// One value an agent gave, as the column holds it. Choices the column lacks are added by `new`.
fn value(
    data: &Data,
    db: &Db,
    id: ColumnId,
    given: &Value,
    new: &mut Vec<(ColumnId, String)>,
) -> Result<CellValue> {
    let column = &db.columns[&id];
    let texts = || -> Vec<String> {
        match given {
            Value::Array(all) => all.iter().filter_map(|v| v.as_str().map(str::to_owned)).collect(),
            Value::String(s) => vec![s.clone()],
            Value::Null => Vec::new(),
            other => vec![other.to_string()],
        }
    };
    if given.is_null() || given.as_str() == Some("") {
        return Ok(CellValue::Clear);
    }
    Ok(match column.kind {
        ColumnKind::Select { .. } | ColumnKind::SelectNumber { .. } | ColumnKind::Tag => {
            let labels = texts();
            for label in &labels {
                if values::option_named(db, id, label).is_none()
                    && !new.iter().any(|(c, l)| *c == id && l.eq_ignore_ascii_case(label))
                {
                    new.push((id, label.clone()));
                }
            }
            CellValue::Options(labels.into_iter().map(OptionRef::Label).collect())
        }
        ColumnKind::Entity { target: EntityKind::User, .. } => CellValue::Entities(
            texts()
                .iter()
                .map(|p| Ok(EntityRef { entity_type: EntityKind::User, entity_id: user_id(&person(data, p)?) }))
                .collect::<Result<_>>()?,
        ),
        ColumnKind::Entity { target, .. } => CellValue::Entities(
            texts().into_iter().map(|entity_id| EntityRef { entity_type: target, entity_id }).collect(),
        ),
        ColumnKind::Relation { .. } => CellValue::Rows(
            texts().iter().map(|r| parse::<RowId>(r).ok_or_else(|| anyhow!("{r:?} is not a row id"))).collect::<Result<_>>()?,
        ),
        kind => {
            let text = texts().join(" ");
            match values::read_text(&text, kind) {
                Some(Read::Value(value)) => value,
                _ => bail!("{text:?} does not fit \"{}\" ({})", column.name, kind_name(kind)),
            }
        }
    })
}

fn cells(
    data: &Data,
    db: &Db,
    table: TableId,
    given: &Value,
    new: &mut Vec<(ColumnId, String)>,
) -> Result<Vec<CellWrite>> {
    given
        .as_object()
        .ok_or_else(|| anyhow!("each row is an object from column name to value"))?
        .iter()
        .map(|(name, v)| {
            let id = column(db, table, name)?;
            Ok(CellWrite { column: id, value: value(data, db, id, v, new)? })
        })
        .collect()
}

/// Ops adding the choices `new` names, to run before the cells that use them.
fn options(table: TableId, new: Vec<(ColumnId, String)>) -> Vec<DatabaseOp> {
    new.into_iter()
        .map(|(column, label)| DatabaseOp::Column {
            table,
            column,
            change: ColumnChange::AddOptions { options: vec![NewOption { id: OptionId::generate(), label }] },
        })
        .collect()
}

fn insert(server: &Shared, id: &str, table: TableId, rows: &Value) -> Result<Vec<String>> {
    let data = &server.data;
    let db = load(data, id)?;
    let mut new = Vec::new();
    let rows: Vec<Vec<CellWrite>> = rows
        .as_array()
        .ok_or_else(|| anyhow!("`rows` is a list"))?
        .iter()
        .map(|row| cells(data, &db, table, row, &mut new))
        .collect::<Result<_>>()?;
    let ids: Vec<RowId> = rows.iter().map(|_| RowId::generate()).collect();
    let mut ops = options(table, new);
    ops.push(DatabaseOp::Rows { table, change: RowsChange::Insert { rows, ids: Some(ids.clone()) } });
    apply(server, id, &ops)?;
    Ok(ids.iter().map(key).collect())
}

fn read(data: &Data, id: &str, args: &Value) -> Result<Value> {
    let db = load(data, id)?;
    let chosen = table(&db, args)?;
    let limit = args["limit"].as_u64().unwrap_or(100).clamp(1, 1000) as usize;
    let offset = args["offset"].as_u64().unwrap_or(0) as usize;
    let tables: Vec<Value> = db
        .tables_in_order()
        .into_iter()
        .map(|(t, found)| {
            let columns: Vec<Value> = db
                .columns_of(t)
                .into_iter()
                .map(|(c, column)| {
                    let mut out = json!({ "name": column.name, "type": kind_name(column.kind) });
                    let choices: Vec<String> =
                        db.choices(c).iter().map(|(_, o)| values::option_label(&o.value)).collect();
                    if !choices.is_empty() {
                        out["options"] = json!(choices);
                    }
                    if column.formula.is_some() {
                        out["computed"] = json!(true);
                    }
                    out
                })
                .collect();
            json!({ "name": found.name, "rows": db.rows_of(t).len(), "columns": columns })
        })
        .collect();
    let computed = values::computed(&db, chosen);
    let columns = db.columns_of(chosen);
    let rows: Vec<Value> = db
        .rows_of(chosen)
        .into_iter()
        .skip(offset)
        .take(limit)
        .map(|(row_id, row)| {
            let mut kept = row.cells.clone();
            kept.extend(computed.get(&row_id).into_iter().flatten().cloned());
            let mut values_by_name = Map::new();
            for (c, column) in &columns {
                let Some(cell) = kept.get(c) else { continue };
                let shown = match values::cell(cell) {
                    Some(CellValue::Number(n)) => json!(n),
                    Some(CellValue::Boolean(b)) => json!(b),
                    Some(CellValue::Options(refs)) if refs.len() > 1 => json!(
                        values::text(&db, *c, cell, data).split(", ").collect::<Vec<_>>()
                    ),
                    _ => json!(values::text(&db, *c, cell, data)),
                };
                values_by_name.insert(column.name.clone(), shown);
            }
            json!({ "id": row_id, "values": values_by_name, "updated": time(row.updated) })
        })
        .collect();
    let item = data.item(id).ok_or_else(|| anyhow!("no such database"))?;
    Ok(json!({
        "id": id, "name": item.name(), "tables": tables,
        "table": db.tables.get(&chosen).map(|t| t.name.clone()), "rows": rows,
    }))
}

/// Runs a database tool; `None` for a name that is not one.
pub fn call(server: &Shared, name: &str, args: &Value) -> Option<Result<Value>> {
    if !matches!(
        name,
        "read_database" | "create_database" | "add_rows" | "update_rows" | "delete_rows" | "change_columns"
    ) {
        return None;
    }
    Some(dispatch(server, name, args))
}

fn dispatch(server: &Shared, name: &str, args: &Value) -> Result<Value> {
    let data = &server.data;
    Ok(match name {
        "read_database" => {
            let (id, _) = database(data, args)?;
            read(data, &id, args)?
        }
        "create_database" => {
            let title = args["name"].as_str().ok_or_else(|| anyhow!("`name` is needed"))?;
            let folder = folder_of(data, args)?;
            let made = create(data, None, title, None, folder.as_deref())?;
            let id = made["id"].as_str().unwrap_or_default().to_owned();
            let db = load(data, &id)?;
            let table = table(&db, &json!({}))?;
            if let Some(wanted) = args["columns"].as_array().filter(|c| !c.is_empty()) {
                // The first column given becomes the title column the database started with.
                let title_column = db.columns_of(table).first().map(|(c, _)| *c).ok_or_else(|| anyhow!("no column"))?;
                let mut ops = Vec::new();
                for (index, spec) in wanted.iter().enumerate() {
                    if index == 0 {
                        let name = spec["name"].as_str().ok_or_else(|| anyhow!("a column needs a name"))?.to_owned();
                        if name != "Name" {
                            ops.push(DatabaseOp::Column {
                                table,
                                column: title_column,
                                change: ColumnChange::Rename { name, previous_name: None },
                            });
                        }
                    } else {
                        ops.push(add_column(table, spec)?);
                    }
                }
                apply(server, &id, &ops)?;
            }
            if args["rows"].is_array() {
                insert(server, &id, table, &args["rows"])?;
            }
            read(data, &id, &json!({}))?
        }
        "add_rows" => {
            let (id, db) = database(data, args)?;
            let table = table(&db, args)?;
            json!({ "added": insert(server, &id, table, &args["rows"])? })
        }
        "update_rows" => {
            let (id, db) = database(data, args)?;
            let table = table(&db, args)?;
            let mut new = Vec::new();
            let rows: Vec<RowChange> = args["rows"]
                .as_array()
                .ok_or_else(|| anyhow!("`rows` is a list"))?
                .iter()
                .map(|r| {
                    let row = r["id"].as_str().and_then(parse).ok_or_else(|| anyhow!("each row needs its id"))?;
                    Ok(RowChange { row, cells: cells(data, &db, table, &r["values"], &mut new)? })
                })
                .collect::<Result<_>>()?;
            let count = rows.len();
            let mut ops = options(table, new);
            ops.push(DatabaseOp::Rows { table, change: RowsChange::Update { changes: RowChanges::PerRow { rows } } });
            apply(server, &id, &ops)?;
            json!({ "updated": count })
        }
        "delete_rows" => {
            let (id, db) = database(data, args)?;
            let table = table(&db, args)?;
            let rows: Vec<RowId> = args["ids"]
                .as_array()
                .ok_or_else(|| anyhow!("`ids` is a list"))?
                .iter()
                .map(|v| v.as_str().and_then(parse).ok_or_else(|| anyhow!("{v} is not a row id")))
                .collect::<Result<_>>()?;
            let count = rows.len();
            apply(server, &id, &[DatabaseOp::Rows { table, change: RowsChange::Delete { rows } }])?;
            json!({ "deleted": count })
        }
        _ => {
            let (id, db) = database(data, args)?;
            let (table, db) = match args["new_table"].as_str().filter(|s| !s.is_empty()) {
                Some(name) => {
                    let table = TableId::generate();
                    let ops = [
                        DatabaseOp::Table { table, change: TableChange::Create { name: name.to_owned() } },
                        add_column(table, &json!({ "name": "Name" }))?,
                    ];
                    apply(server, &id, &ops)?;
                    (table, load(data, &id)?)
                }
                None => (self::table(&db, args)?, db),
            };
            let mut ops = Vec::new();
            for spec in args["add"].as_array().into_iter().flatten() {
                ops.push(add_column(table, spec)?);
            }
            for rename in args["rename"].as_array().into_iter().flatten() {
                let from = column(&db, table, rename["from"].as_str().unwrap_or_default())?;
                let name = rename["to"].as_str().ok_or_else(|| anyhow!("`to` is needed"))?.to_owned();
                ops.push(DatabaseOp::Column {
                    table,
                    column: from,
                    change: ColumnChange::Rename { name, previous_name: None },
                });
            }
            for name in args["remove"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                ops.push(DatabaseOp::Column { table, column: column(&db, table, name)?, change: ColumnChange::Delete });
            }
            apply(server, &id, &ops)?;
            read(data, &id, &json!({ "table": key(&table), "limit": 1 }))?
        }
    })
}
