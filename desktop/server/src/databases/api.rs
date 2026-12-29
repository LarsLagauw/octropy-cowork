//! What the page asks of a database: upstream's `/databases` routes, the rows its lists and
//! query engine read, and undo.

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::Mutex;
use std::sync::atomic::{AtomicI64, Ordering};

use anyhow::{Result, anyhow, bail};
use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post, put};
use databases_types::cast::{Cast, CastKind, Contents, TARGETS, cast};
use databases_types::views::{FilterGroup, FilterNode, FilterTest, SortKey, eval};
use databases_types::{
    CellValue, ColumnChange, ColumnId, ColumnKind, DatabaseId, DatabaseOp, OptionRef, RowId, TableChange,
    TableId, ViewId,
};
use serde_json::{Value, json};

use super::values::{self, Read};
use super::{Column, Db, Row, Table, apply, key, load, parse, save};
use crate::data::{Data, Item, PERSONAL, new_id, time};
use crate::gateway;
use crate::properties::{self, Definition, Opt};
use crate::{Answer, Fail, Shared, account, body, items, ok};

/// The rows one change touched, before and after, for undoing it.
struct Change {
    id: i64,
    database: String,
    rows: BTreeMap<RowId, (Option<Row>, Option<Row>)>,
}

/// This person's latest changes. Kept while the app runs; nobody else's.
#[derive(Default)]
pub struct History {
    next: AtomicI64,
    changes: Mutex<VecDeque<Change>>,
}

impl History {
    fn keep(&self, database: &str, before: &Db, after: &Db) -> i64 {
        let id = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        let mut rows = BTreeMap::new();
        for row in before.rows.keys().chain(after.rows.keys()) {
            let (a, b) = (before.rows.get(row), after.rows.get(row));
            if a != b {
                rows.insert(*row, (a.cloned(), b.cloned()));
            }
        }
        let mut changes = self.changes.lock().unwrap();
        changes.push_back(Change { id, database: database.to_owned(), rows });
        while changes.len() > 200 {
            changes.pop_front();
        }
        id
    }
}

fn database_id(id: &str) -> Result<DatabaseId> {
    parse(id).ok_or_else(|| anyhow!("no such database"))
}

fn item(data: &Data, id: &str) -> Result<Item> {
    data.item(id).filter(|i| i.kind == "database").ok_or_else(|| anyhow!("no such database"))
}

fn database_json(item: &Item) -> Value {
    json!({
        "id": item.id, "name": item.name(), "owner_id": item.owner(), "project_id": item.parent(),
        "created_at": time(item.created), "trashed_at": item.trashed().map(time),
        "appearance": item.meta.get("appearance"),
    })
}

fn grant(data: &Data, item: &Item) -> &'static str {
    if item.space == PERSONAL || item.owner() == data.my_user_id() { "owner" } else { "edit" }
}

fn table_json(database: &str, id: TableId, table: &Table) -> Value {
    json!({ "id": id, "database_id": database, "name": table.name, "position": table.at, "version": table.version })
}

fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

fn data_type(kind: ColumnKind) -> (&'static str, bool, Option<String>) {
    match kind {
        ColumnKind::Text => ("STRING", false, None),
        ColumnKind::Number | ColumnKind::Percentage => ("NUMBER", false, None),
        ColumnKind::Boolean => ("BOOLEAN", false, None),
        ColumnKind::Date => ("DATE", false, None),
        ColumnKind::DateRange => ("DATE_RANGE", false, None),
        ColumnKind::Link => ("LINK", false, None),
        ColumnKind::Select { multi } => ("SELECT_STRING", multi, None),
        ColumnKind::SelectNumber { multi } => ("SELECT_NUMBER", multi, None),
        ColumnKind::Tag => ("TAG", true, None),
        ColumnKind::Entity { target, multi } => ("ENTITY", multi, Some(target.name().to_owned())),
        ColumnKind::Relation { .. } => ("ENTITY", true, None),
    }
}

/// A column in the terms of the property system, which is how the page reads types and options.
fn definition(database: &str, db: &Db, id: ColumnId, column: &Column, created: u64) -> Definition {
    let (data_type, multi, entity) = data_type(column.kind);
    Definition {
        id: key(&id),
        name: column.name.clone(),
        data_type: data_type.into(),
        multi,
        entity,
        system: false,
        options: db
            .choices(id)
            .into_iter()
            .enumerate()
            .map(|(order, (option, choice))| Opt {
                id: key(&option),
                value: choice.value.clone(),
                order: order as f64,
                color: choice.color.clone(),
            })
            .collect(),
        owner: json!({ "scope": "database", "database_id": database }),
        created,
    }
}

fn column_json(item: &Item, db: &Db, id: ColumnId, column: &Column) -> Value {
    let definition = definition(&item.id, db, id, column, item.created);
    let config = match (&column.kind, &column.formula) {
        (_, Some(formula)) => json!({ "kind": "derived", "formula": formula, "percentage": false }),
        (ColumnKind::Relation { database, table }, _) => {
            json!({ "kind": "link", "database_id": database, "table_id": table })
        }
        (ColumnKind::Percentage, _) => json!({ "kind": "percentage" }),
        _ => Value::Null,
    };
    json!({
        "column": {
            "id": id, "table_id": column.table, "property_definition_id": id, "display_name": column.name,
            "position": column.at, "config": config, "infer_type": column.infer, "nullable": true,
            "protections": [],
        },
        "definition": {
            "definition": properties::rest_definition(&definition),
            "property_options": definition.options.iter().map(|o| properties::rest_option(&definition, o)).collect::<Vec<_>>(),
        },
        "shared_outside_database": false,
        "sql_name": quoted(&column.name),
        "writable": column.formula.is_none(),
    })
}

/// A database with its tables, columns and views.
pub fn detail(data: &Data, id: &str) -> Result<Value> {
    let item = item(data, id)?;
    let db = load(data, id)?;
    let tables: Vec<Value> = db
        .tables_in_order()
        .into_iter()
        .map(|(table_id, table)| {
            json!({
                "table": table_json(id, table_id, table),
                "sql_name": format!("{}.{}", quoted(item.name()), quoted(&table.name)),
                "columns": db.columns_of(table_id).into_iter().map(|(c, col)| column_json(&item, &db, c, col)).collect::<Vec<_>>(),
                "views": db.views_of(table_id),
            })
        })
        .collect();
    Ok(json!({ "database": database_json(&item), "grant": grant(data, &item), "tables": tables }))
}

pub fn list(data: &Data) -> Vec<Value> {
    let mut all = data.items(&["database"]);
    all.retain(|i| i.trashed().is_none());
    all.sort_by_key(|i| std::cmp::Reverse(i.updated()));
    all.iter()
        .filter_map(|item| {
            let db = load(data, &item.id).ok()?;
            let tables: Vec<Value> =
                db.tables_in_order().into_iter().map(|(t, table)| table_json(&item.id, t, table)).collect();
            Some(json!({ "database": database_json(item), "grant": grant(data, item), "tables": tables }))
        })
        .collect()
}

/// A new database: one table with a title column, as upstream starts them.
pub fn create(data: &Data, id: Option<&str>, name: &str, first_table: Option<&str>, parent: Option<&str>) -> Result<Value> {
    let name = name.trim();
    if name.is_empty() {
        bail!("a name is needed");
    }
    let id = match id {
        Some(id) => key(&database_id(id)?),
        None => key(&DatabaseId::generate()),
    };
    if data.item(&id).is_none() {
        let space = data.space_for_parent(parent);
        data.create(&id, &space, "database", json!({ "name": name, "parent": parent }))?;
        let (table, column) = (TableId::generate(), ColumnId::generate());
        let ops = [
            DatabaseOp::Table {
                table,
                change: TableChange::Create { name: first_table.unwrap_or("Table 1").to_owned() },
            },
            DatabaseOp::Column {
                table,
                column,
                change: ColumnChange::Create {
                    definition: databases_types::NewColumn::New {
                        name: "Name".into(),
                        kind: ColumnKind::Text,
                        options: Vec::new(),
                        infer_type: false,
                    },
                    after: None,
                },
            },
        ];
        let mut db = Db::default();
        apply(data, database_id(&id)?, &mut db, &ops).map_err(|r| anyhow!(r.message))?;
        save(data, &id, &Db::default(), &db)?;
    }
    Ok(database_json(&item(data, &id)?))
}

/// Applies a batch and keeps it for undo. The answer is the status and body the page expects.
pub fn run(server: &Shared, id: &str, ops: &[DatabaseOp], base: &Value) -> Result<(StatusCode, Value)> {
    let data = &server.data;
    item(data, id)?;
    let _one_at_a_time = server.writes.lock().unwrap();
    let before = load(data, id)?;
    for (table, version) in base.as_object().into_iter().flatten() {
        let current = parse::<TableId>(table).and_then(|t| before.tables.get(&t)).map(|t| t.version);
        if current.is_some() && current != version.as_i64() {
            return Ok((StatusCode::CONFLICT, json!({ "message": "the table changed; read it again" })));
        }
    }
    let mut after = before.clone();
    let results = match apply(data, database_id(id)?, &mut after, ops) {
        Ok(results) => results,
        Err(r) => {
            let refusal = json!({
                "message": r.message, "op": r.op, "row": r.row, "column": r.column, "taken": r.taken,
            });
            return Ok((StatusCode::BAD_REQUEST, refusal));
        }
    };
    save(data, id, &before, &after)?;
    data.update(id, json!({}))?;
    let change = server.history.keep(id, &before, &after);
    let mut changes: Vec<Value> = Vec::new();
    for result in &results {
        let Some(table) = serde_json::to_value(result).ok().and_then(|v| v["table"].as_str().map(str::to_owned))
        else {
            continue;
        };
        if let Some(found) = parse::<TableId>(&table).and_then(|t| after.tables.get(&t))
            && !changes.iter().any(|c| c["table"] == table.as_str())
        {
            changes.push(json!({ "change": change, "table": table, "version": found.version }));
        }
    }
    Ok((StatusCode::OK, json!({ "results": results, "changes": changes })))
}

fn undo(server: &Shared, id: &str, change: i64) -> Result<Value> {
    let data = &server.data;
    item(data, id)?;
    let rows = {
        let changes = server.history.changes.lock().unwrap();
        changes.iter().find(|c| c.id == change && c.database == id).map(|c| c.rows.clone())
    };
    let refused = |reason: &str| Ok(json!({ "outcome": { "kind": "refused", "reason": reason, "by": null } }));
    let Some(rows) = rows else { return refused("not_yours") };
    if rows.is_empty() {
        return refused("not_undoable");
    }
    let _one_at_a_time = server.writes.lock().unwrap();
    let before = load(data, id)?;
    let mut after = before.clone();
    let mut skipped = Vec::new();
    // A row somebody changed since keeps what it says.
    let same = |a: Option<&Row>, b: Option<&Row>| a.map(|r| (&r.table, &r.cells)) == b.map(|r| (&r.table, &r.cells));
    for (row, (was, became)) in &rows {
        if !same(before.rows.get(row), became.as_ref()) {
            skipped.push(json!({ "row": row, "column": "", "by": null }));
            continue;
        }
        match was {
            Some(was) if after.tables.contains_key(&was.table) => {
                let mut was = was.clone();
                was.cells.retain(|c, _| after.columns.contains_key(c));
                after.rows.insert(*row, was);
            }
            Some(_) => {}
            None => {
                after.rows.remove(row);
            }
        }
    }
    if skipped.len() == rows.len() {
        return refused("row_edited_since");
    }
    let tables: Vec<TableId> =
        rows.values().filter_map(|(a, b)| a.as_ref().or(b.as_ref()).map(|r| r.table)).collect();
    for table in &tables {
        if let Some(t) = after.tables.get_mut(table) {
            t.version = (cowork_core::now_ms() as i64).max(t.version + 1);
        }
    }
    save(data, id, &before, &after)?;
    let change = server.history.keep(id, &before, &after);
    let mut changes: Vec<Value> = Vec::new();
    for table in tables {
        let value = key(&table);
        if let Some(t) = after.tables.get(&table)
            && !changes.iter().any(|c| c["table"] == value.as_str())
        {
            changes.push(json!({ "change": change, "table": value, "version": t.version }));
        }
    }
    Ok(json!({ "outcome": if skipped.is_empty() {
        json!({ "kind": "reverted", "changes": changes })
    } else {
        json!({ "kind": "partial", "changes": changes, "skipped": skipped })
    } }))
}

// ---- rows ----

/// The rows of one table as list items: what the page's lists, filters and groups work on.
fn row_items(data: &Data, database: &Item, db: &Db, table_id: TableId) -> Vec<Item> {
    let Some(table) = db.tables.get(&table_id) else { return Vec::new() };
    let columns: Vec<(ColumnId, Definition)> = db
        .columns_of(table_id)
        .into_iter()
        .map(|(c, col)| (c, definition(&database.id, db, c, col, database.created)))
        .collect();
    let computed = values::computed(db, table_id);
    db.rows_of(table_id)
        .into_iter()
        .map(|(row_id, row)| {
            let id = key(&row_id);
            let mut cells: BTreeMap<ColumnId, Value> = row.cells.clone();
            cells.extend(computed.get(&row_id).into_iter().flatten().cloned());
            let props: serde_json::Map<String, Value> =
                cells.iter().map(|(c, v)| (key(c), v.clone())).collect();
            let rendered: Vec<Value> = columns
                .iter()
                .filter_map(|(c, d)| Some(properties::graphql(d, &id, cells.get(c)?)))
                .collect();
            let meta = json!({
                "name": db.title(row, data), "owner": row.by, "updatedAt": row.updated,
                "databaseId": database.id, "databaseName": database.name(),
                "databaseAppearance": database.meta.get("appearance"),
                "tableId": table_id, "tableName": table.name, "position": row.at,
                "props": props, "rendered": rendered,
            });
            Item {
                id,
                space: database.space.clone(),
                kind: "row".into(),
                created: row.created,
                meta: meta.as_object().cloned().unwrap_or_default(),
            }
        })
        .collect()
}

/// Every row this person can see that a row filter (`tableId`, `id`) could let through.
pub fn rows(data: &Data, filter: &Value) -> Vec<Item> {
    // Most lists ask about one table: read only the databases that could have it.
    let wanted = filter.to_string();
    data.items(&["database"])
        .into_iter()
        .filter(|d| d.trashed().is_none())
        .filter_map(|database| {
            let db = load(data, &database.id).ok()?;
            let all: Vec<Item> = db
                .tables
                .keys()
                .filter(|t| !wanted.contains("tableId") || wanted.contains(&key(*t)))
                .flat_map(|t| row_items(data, &database, &db, *t))
                .collect();
            Some(all)
        })
        .flatten()
        .collect()
}

/// A row as the page's GraphQL lists carry it.
pub fn row_item(row: &Item) -> Value {
    let created = time(row.created);
    let updated = time(row.updated());
    let owner = row.owner();
    let fact = |k: &str| row.meta.get(k).cloned().unwrap_or(Value::Null);
    json!({
        "__typename": "GraphqlSoupDatabaseRow",
        "id": row.id,
        "entityType": "DATABASE_ROW",
        "displayName": row.name(),
        "tableId": fact("tableId"),
        "databaseId": fact("databaseId"),
        "tableName": fact("tableName"),
        "databaseName": fact("databaseName"),
        "databaseAppearance": fact("databaseAppearance"),
        "position": fact("position"),
        "ownerId": owner,
        "creatorId": owner,
        "createdAt": created,
        "updatedAt": updated,
        "metadata": {
            "ownerId": owner, "ownerType": "USER", "createdAt": created, "updatedAt": updated,
            "viewedAt": null, "deletedAt": null,
        },
        "properties": fact("rendered"),
        "isFavorited": false,
        "viewerPermission": { "__typename": "GraphqlAccessLevelPermission", "accessLevel": "EDIT" },
    })
}

/// `IS_ANY_OF` as `isAnyOf`, the way the types spell it.
fn camel(screaming: &str) -> String {
    let mut out = String::new();
    let mut up = false;
    for c in screaming.chars() {
        if c == '_' {
            up = true;
        } else if up {
            out.push(c.to_ascii_uppercase());
            up = false;
        } else {
            out.push(c.to_ascii_lowercase());
        }
    }
    out
}

/// The GraphQL filter tree (one field names each kind) as the types read it.
fn filter_of(group: &Value) -> Value {
    let conditions: Vec<Value> = group["conditions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|node| {
            if node["group"].is_object() {
                let mut inner = filter_of(&node["group"]);
                inner["kind"] = json!("group");
                return Some(inner);
            }
            let condition = &node["condition"];
            let (kind, test) = condition["test"].as_object()?.iter().find(|(_, v)| !v.is_null())?;
            let mut test = test.clone();
            test["kind"] = json!(kind);
            if let Some(operator) = test["operator"].as_str() {
                test["operator"] = json!(camel(operator));
            }
            Some(json!({ "kind": "condition", "column": condition["column"], "test": test }))
        })
        .collect();
    json!({ "conjunction": group["conjunction"].as_str().map(str::to_lowercase), "conditions": conditions })
}

/// A view's filter on a row. An empty cell passes the tests that ask what it is not.
fn passes(group: &FilterGroup, cells: &HashMap<ColumnId, CellValue>) -> bool {
    use databases_types::views::{Conjunction, DateRangeOperator, NumberOperator, SetOperator, TextOperator};
    let holds = |node: &FilterNode| match node {
        FilterNode::Group(group) => passes(group, cells),
        FilterNode::Condition(c) => {
            let negated = matches!(
                &c.test,
                FilterTest::Text { operator: TextOperator::IsNot | TextOperator::DoesNotContain, .. }
                    | FilterTest::Number { operator: NumberOperator::IsNot, .. }
                    | FilterTest::DateRange { operator: DateRangeOperator::DoesNotContain, .. }
                    | FilterTest::Options { operator: SetOperator::IsNoneOf | SetOperator::HasNone, .. }
                    | FilterTest::Entities { operator: SetOperator::IsNoneOf | SetOperator::HasNone, .. }
                    | FilterTest::Checkbox { checked: false }
            );
            (negated && !cells.contains_key(&c.column))
                || eval::matches(
                    &FilterGroup { conjunction: Conjunction::And, conditions: vec![node.clone()] },
                    cells,
                )
        }
    };
    match group.conjunction {
        _ if group.conditions.is_empty() => true,
        Conjunction::And => group.conditions.iter().all(holds),
        Conjunction::Or => group.conditions.iter().any(holds),
    }
}

/// How two cells of a column sort; empty ones last either way.
fn compare(db: &Db, column: ColumnId, a: Option<&CellValue>, b: Option<&CellValue>, data: &Data) -> std::cmp::Ordering {
    use std::cmp::Ordering::{Equal, Greater, Less};
    let choice = |v: &CellValue| match v {
        CellValue::Options(refs) => refs
            .first()
            .and_then(|r| match r {
                OptionRef::Id(o) => db.choices(column).iter().position(|(id, _)| id == o),
                OptionRef::Label(_) => None,
            }),
        _ => None,
    };
    match (a, b) {
        (None, None) => Equal,
        (None, Some(_)) => Greater,
        (Some(_), None) => Less,
        (Some(CellValue::Number(a)), Some(CellValue::Number(b))) => a.total_cmp(b),
        (Some(CellValue::Date(a)), Some(CellValue::Date(b))) => a.cmp(b),
        (Some(CellValue::DateRange(a)), Some(CellValue::DateRange(b))) => (a.start, a.end).cmp(&(b.start, b.end)),
        (Some(CellValue::Boolean(a)), Some(CellValue::Boolean(b))) => a.cmp(b),
        (Some(a @ CellValue::Options(_)), Some(b @ CellValue::Options(_))) => choice(a).cmp(&choice(b)),
        (Some(a), Some(b)) => {
            let text = |v: &CellValue| {
                values::stored(v).map(|v| values::text(db, column, &v, data).to_lowercase()).unwrap_or_default()
            };
            text(a).cmp(&text(b))
        }
    }
}

/// `user.databaseViewRows`: one page of a table's rows as a view filters and sorts them.
pub fn view_rows(data: &Data, id: &str, input: &Value) -> Result<Value> {
    let database = item(data, id)?;
    let db = load(data, id)?;
    let table: TableId = input["tableId"].as_str().and_then(parse).ok_or_else(|| anyhow!("which table?"))?;
    let filter: Option<FilterGroup> = input["query"]["filter"]
        .is_object()
        .then(|| serde_json::from_value(filter_of(&input["query"]["filter"])))
        .transpose()?;
    let sort: Vec<SortKey> = input["query"]["sort"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|s| {
            serde_json::from_value(
                json!({ "column": s["column"], "direction": camel(s["direction"].as_str().unwrap_or("ASCENDING")) }),
            )
        })
        .collect::<Result<_, _>>()?;
    let computed = values::computed(&db, table);
    let mut rows: Vec<(Item, HashMap<ColumnId, CellValue>)> = row_items(data, &database, &db, table)
        .into_iter()
        .filter_map(|item| {
            let row_id: RowId = parse(&item.id)?;
            let mut cells = db.rows.get(&row_id)?.cells.clone();
            cells.extend(computed.get(&row_id).into_iter().flatten().cloned());
            let cells = cells.iter().filter_map(|(c, v)| Some((*c, values::cell(v)?))).collect();
            Some((item, cells))
        })
        .collect();
    if let Some(filter) = &filter {
        rows.retain(|(_, cells)| passes(filter, cells));
    }
    // Stable, so rows equal in every key keep the table's own order.
    rows.sort_by(|a, b| {
        sort.iter()
            .map(|s| {
                let (x, y) = (a.1.get(&s.column), b.1.get(&s.column));
                let order = compare(&db, s.column, x, y, data);
                let down = matches!(s.direction, databases_types::views::SortDirection::Descending);
                if down && x.is_some() && y.is_some() { order.reverse() } else { order }
            })
            .find(|o| !o.is_eq())
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let offset: usize = input["cursor"].as_str().and_then(|c| c.parse().ok()).unwrap_or(0);
    let limit = input["limit"].as_u64().unwrap_or(200).clamp(1, 1000) as usize;
    let next = (offset + limit < rows.len()).then(|| (offset + limit).to_string());
    let page: Vec<Value> = rows.iter().skip(offset).take(limit).map(|(item, _)| row_item(item)).collect();
    Ok(json!({
        "items": page,
        "nextCursor": next,
        "version": db.tables.get(&table).map_or(0, |t| t.version),
    }))
}

/// Rows of any database whose title holds the words.
pub fn search_rows(data: &Data, query: &str, limit: usize) -> Vec<Value> {
    let wanted = query.to_lowercase();
    rows(data, &Value::Null)
        .into_iter()
        .filter(|r| r.name().to_lowercase().contains(&wanted))
        .take(limit)
        .map(|r| {
            let fact = |k: &str| r.meta.get(k).cloned().unwrap_or(Value::Null);
            json!({
                "id": r.id, "tableId": fact("tableId"), "databaseId": fact("databaseId"), "title": r.name(),
                "tableName": fact("tableName"), "databaseName": fact("databaseName"),
                "databaseAppearance": fact("databaseAppearance"), "updatedAt": time(r.updated()),
            })
        })
        .collect()
}

// ---- types ----

/// Which cells of a column would not survive becoming `to`.
fn misfits(db: &Db, data: &Data, column: ColumnId, to: ColumnKind) -> Vec<String> {
    db.rows
        .values()
        .filter_map(|r| r.cells.get(&column))
        .map(|v| values::text(db, column, v, data))
        .filter(|text| values::read_text(text, to).is_none())
        .collect()
}

fn column_of<'a>(db: &'a Db, table: &str, column: &str) -> Result<(ColumnId, &'a Column)> {
    let id: ColumnId = parse(column).ok_or_else(|| anyhow!("no such column"))?;
    let table: TableId = parse(table).ok_or_else(|| anyhow!("no such table"))?;
    let found = db.columns.get(&id).filter(|c| c.table == table).ok_or_else(|| anyhow!("no such column"))?;
    Ok((id, found))
}

async fn casts(State(server): State<Shared>, Path((id, table, column)): Path<(String, String, String)>) -> Answer {
    let data = &server.data;
    let db = load(data, &id)?;
    let (column_id, column) = column_of(&db, &table, &column)?;
    let filled = db.rows.values().any(|r| r.cells.contains_key(&column_id));
    let contents = if filled { Contents::Filled } else { Contents::Empty };
    let out: Vec<Value> = TARGETS
        .iter()
        .filter(|t| **t != column.kind)
        .map(|to| {
            let (data_type, multi, entity) = data_type(*to);
            let (verdict, reason, bad) = match cast(CastKind::from(column.kind), CastKind::from(*to), contents) {
                Cast::Safe => ("safe", None, Vec::new()),
                Cast::Checked => ("checked", None, misfits(&db, data, column_id, *to)),
                Cast::Never(why) => ("never", Some(why), Vec::new()),
            };
            json!({
                "cast": verdict, "reason": reason, "data_type": data_type, "is_multi_select": multi,
                "percentage": *to == ColumnKind::Percentage, "relation": false, "specific_entity_type": entity,
                "failures": bad.len(), "examples": bad.iter().take(3).collect::<Vec<_>>(),
                "summary": (!bad.is_empty()).then(|| format!("{} values don't fit", bad.len())),
            })
        })
        .collect();
    ok(json!(out))
}

/// What a column's values would become under another type; nothing changes.
async fn conversion(
    State(server): State<Shared>,
    Path((id, table, column)): Path<(String, String, String)>,
    bytes: Bytes,
) -> Answer {
    let data = &server.data;
    let db = load(data, &id)?;
    let (column_id, column) = column_of(&db, &table, &column)?;
    let to: ColumnKind = serde_json::from_value(body(&bytes)["to"].clone())?;
    let filled = db.rows.values().any(|r| r.cells.contains_key(&column_id));
    let contents = if filled { Contents::Filled } else { Contents::Empty };
    if let Cast::Never(why) = cast(CastKind::from(column.kind), CastKind::from(to), contents) {
        return Err(Fail(StatusCode::BAD_REQUEST, why.into()));
    }
    let mut cells = Vec::new();
    let mut options: Vec<String> = Vec::new();
    let mut bad = 0;
    for (row_id, row) in db.rows_of(column.table) {
        let Some(kept) = row.cells.get(&column_id) else { continue };
        match values::read_text(&values::text(&db, column_id, kept, data), to) {
            Some(Read::Value(value)) => cells.push(json!({ "row": row_id, "value": value })),
            Some(Read::Labels(labels)) => {
                for label in &labels {
                    if !options.contains(label) {
                        options.push(label.clone());
                    }
                }
                let refs = labels.into_iter().map(OptionRef::Label).collect();
                cells.push(json!({ "row": row_id, "value": CellValue::Options(refs) }));
            }
            None => bad += 1,
        }
    }
    let version = db.tables.get(&column.table).map_or(0, |t| t.version);
    ok(json!({ "cells": cells, "options": options, "misfits": bad, "tableVersion": version }))
}

async fn infer(
    State(server): State<Shared>,
    Path((id, table, column)): Path<(String, String, String)>,
    bytes: Bytes,
) -> Result<Response, Fail> {
    let request = body(&bytes);
    let db = load(&server.data, &id)?;
    let (column_id, found) = column_of(&db, &table, &column)?;
    let table_id = found.table;
    let to = match request["dataType"].as_str().unwrap_or_default() {
        "NUMBER" => ColumnKind::Number,
        "BOOLEAN" => ColumnKind::Boolean,
        "DATE" => ColumnKind::Date,
        "DATE_RANGE" => ColumnKind::DateRange,
        "LINK" => ColumnKind::Link,
        "SELECT_STRING" => ColumnKind::Select { multi: false },
        "SELECT_NUMBER" => ColumnKind::SelectNumber { multi: false },
        "TAG" => ColumnKind::Tag,
        "ENTITY" => ColumnKind::Entity {
            target: serde_json::from_value(request["specificEntityType"].clone())?,
            multi: false,
        },
        _ => ColumnKind::Text,
    };
    let ops = [DatabaseOp::Column {
        table: table_id,
        column: column_id,
        change: ColumnChange::ChangeType { to },
    }];
    let base = json!({ table.as_str(): request["baseVersion"] });
    let (status, answer) = run(&server, &id, &ops, &base)?;
    if status != StatusCode::OK {
        return Ok((status, axum::Json(answer)).into_response());
    }
    let item = item(&server.data, &id)?;
    let db = load(&server.data, &id)?;
    let (column_id, found) = column_of(&db, &table, &column)?;
    let version = db.tables.get(&table_id).map_or(0, |t| t.version);
    Ok(axum::Json(json!({ "column": column_json(&item, &db, column_id, found), "table_version": version }))
        .into_response())
}

/// The kind a column of imported text is best read as.
fn guess(cells: &[&str]) -> ColumnKind {
    let filled: Vec<&str> = cells.iter().copied().filter(|c| !c.trim().is_empty()).collect();
    let all = |kind| !filled.is_empty() && filled.iter().all(|c| values::read_text(c, kind).is_some());
    // "1" and "0" are numbers, not a checkbox.
    [ColumnKind::Number, ColumnKind::Boolean, ColumnKind::Date, ColumnKind::Link]
        .into_iter()
        .find(|kind| all(*kind))
        .unwrap_or(ColumnKind::Text)
}

/// A table made from a CSV file's rows.
async fn import(State(server): State<Shared>, Path(id): Path<String>, bytes: Bytes) -> Result<Response, Fail> {
    let request = body(&bytes);
    let names: Vec<String> =
        request["columns"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_owned)).collect();
    let rows: Vec<Vec<String>> = serde_json::from_value(request["rows"].clone()).unwrap_or_default();
    // The request's id names the table, so sending it again changes nothing.
    let table: TableId =
        request["requestId"].as_str().and_then(parse).unwrap_or_else(TableId::generate);
    let db = load(&server.data, &id)?;
    if !db.tables.contains_key(&table) {
        let wanted = request["name"].as_str().unwrap_or("Imported").trim();
        let mut name = wanted.to_owned();
        let mut n = 2;
        while db.tables.values().any(|t| t.name.eq_ignore_ascii_case(&name)) {
            name = format!("{wanted} {n}");
            n += 1;
        }
        let mut ops = vec![DatabaseOp::Table { table, change: TableChange::Create { name } }];
        let mut used: Vec<String> = Vec::new();
        let mut columns = Vec::new();
        for (index, raw) in names.iter().enumerate() {
            let base = if raw.trim().is_empty() { format!("Column {}", index + 1) } else { raw.trim().to_owned() };
            let mut name = base.clone();
            let mut n = 2;
            while used.iter().any(|u| u.eq_ignore_ascii_case(&name)) {
                name = format!("{base} {n}");
                n += 1;
            }
            used.push(name.clone());
            let cells: Vec<&str> = rows.iter().filter_map(|r| r.get(index).map(String::as_str)).collect();
            // The first column titles the rows, so it stays text.
            let kind = if index == 0 { ColumnKind::Text } else { guess(&cells) };
            let column = ColumnId::generate();
            columns.push((column, kind));
            ops.push(DatabaseOp::Column {
                table,
                column,
                change: ColumnChange::Create {
                    definition: databases_types::NewColumn::New { name, kind, options: Vec::new(), infer_type: false },
                    after: None,
                },
            });
        }
        let inserted: Vec<Vec<databases_types::CellWrite>> = rows
            .iter()
            .map(|row| {
                columns
                    .iter()
                    .zip(row)
                    .filter_map(|((column, kind), text)| match values::read_text(text, *kind)? {
                        Read::Value(value) => Some(databases_types::CellWrite { column: *column, value }),
                        Read::Labels(_) => None,
                    })
                    .collect()
            })
            .collect();
        ops.push(DatabaseOp::Rows {
            table,
            change: databases_types::RowsChange::Insert { rows: inserted, ids: None },
        });
        let (status, answer) = run(&server, &id, &ops, &Value::Null)?;
        if status != StatusCode::OK {
            return Ok((status, axum::Json(answer)).into_response());
        }
    }
    let db = load(&server.data, &id)?;
    let found = db.tables.get(&table).ok_or_else(|| anyhow!("the table was not made"))?;
    Ok(axum::Json(table_json(&id, table, found)).into_response())
}

/// A copy with ids of its own, so that rows of the two are never taken for each other.
pub fn duplicate(data: &Data, id: &str, name: &str, space: &str) -> Result<Item> {
    let source = item(data, id)?;
    let db = load(data, id)?;
    let copy = key(&DatabaseId::generate());
    data.create(
        &copy,
        space,
        "database",
        json!({ "name": name, "appearance": source.meta.get("appearance") }),
    )?;
    // Every id of the source, and the database's own, replaced wherever it is written.
    let mut old: Vec<String> = db.tables.keys().map(key).collect();
    old.extend(db.columns.keys().map(key));
    old.extend(db.options.keys().map(|(_, o)| key(o)));
    old.extend(db.rows.keys().map(key));
    old.extend(db.views.keys().map(key));
    let mut text = data.store.json(id)?.to_string().replace(id, &copy);
    for id in old {
        text = text.replace(&id, &new_id());
    }
    let fresh: Value = serde_json::from_str(&text)?;
    save(data, &copy, &Db::default(), &Db::from_json(&fresh))?;
    item(data, &copy)
}

fn sharing(data: &Data, id: &str) -> Result<Value> {
    let item = item(data, id)?;
    let shared = item.space != PERSONAL;
    let channels: Vec<Value> = data
        .items(&["channel"])
        .iter()
        .filter(|c| shared && c.space == item.space)
        .map(|c| json!({ "channel_id": c.id, "access_level": "edit" }))
        .collect();
    let team = account::team_space(data).filter(|t| t.id == item.space).map(|_| "edit");
    Ok(json!({
        "id": item.id, "owner": item.owner(), "teamShareAccessLevel": team,
        "channelSharePermissions": channels,
    }))
}

// ---- routes ----

async fn all(State(server): State<Shared>) -> Answer {
    ok(json!(list(&server.data)))
}

async fn make(State(server): State<Shared>, bytes: Bytes) -> Answer {
    let request = body(&bytes);
    ok(create(
        &server.data,
        request["id"].as_str(),
        request["name"].as_str().unwrap_or("Untitled database"),
        request["firstTable"].as_str(),
        request["projectId"].as_str(),
    )?)
}

async fn one(State(server): State<Shared>, Path(id): Path<String>) -> Result<Response, Fail> {
    match detail(&server.data, &id) {
        Ok(found) => Ok(axum::Json(found).into_response()),
        Err(_) => Err(Fail::not_found()),
    }
}

async fn ops(State(server): State<Shared>, Path(id): Path<String>, bytes: Bytes) -> Result<Response, Fail> {
    let request = body(&bytes);
    let ops: Vec<DatabaseOp> = serde_json::from_value(request["ops"].clone())?;
    let (status, answer) = run(&server, &id, &ops, &request["baseVersions"])?;
    Ok((status, axum::Json(answer)).into_response())
}

async fn undo_change(State(server): State<Shared>, Path((id, change)): Path<(String, i64)>) -> Answer {
    ok(undo(&server, &id, change)?)
}

/// The page reads the table again when told it may have missed something.
async fn changes(State(server): State<Shared>, Path((id, table)): Path<(String, String)>) -> Answer {
    let db = load(&server.data, &id)?;
    let version = parse::<TableId>(&table).and_then(|t| db.tables.get(&t)).map_or(0, |t| t.version);
    ok(json!({ "version": version, "complete": false, "truncated": true, "columns": [], "rows": [] }))
}

async fn positions(State(server): State<Shared>, Path((id, view)): Path<(String, String)>) -> Answer {
    let db = load(&server.data, &id)?;
    let view: ViewId = parse(&view).ok_or_else(Fail::not_found)?;
    let positions: Vec<Value> = db
        .positions
        .iter()
        .filter(|((v, _), _)| *v == view)
        .map(|((_, row), (lane, position))| json!({ "row": row, "lane": lane, "position": position }))
        .collect();
    ok(json!({ "positions": positions }))
}

async fn copy(State(server): State<Shared>, Path(id): Path<String>, bytes: Bytes) -> Answer {
    let name = match body(&bytes)["name"].as_str() {
        Some(name) => name.to_owned(),
        None => format!("{} (copy)", item(&server.data, &id)?.name()),
    };
    ok(database_json(&duplicate(&server.data, &id, &name, PERSONAL)?))
}

async fn permissions(State(server): State<Shared>, Path(id): Path<String>) -> Answer {
    ok(sharing(&server.data, &id)?)
}

async fn share(State(server): State<Shared>, Path(id): Path<String>, bytes: Bytes) -> Answer {
    items::set_sharing(&server.data, &id, &body(&bytes))?;
    ok(sharing(&server.data, &id)?)
}

/// What the page was last told of a database: its shape, and each table's version.
type Told = (String, BTreeMap<TableId, i64>);

fn told(data: &Data, id: &str) -> Option<Told> {
    let item = item(data, id).ok()?;
    let db = load(data, id).ok()?;
    let shape = json!([
        database_json(&item),
        db.tables.iter().map(|(id, t)| (id, &t.name, &t.at)).collect::<Vec<_>>(),
        db.columns,
        db.options.iter().collect::<Vec<_>>(),
        db.views.values().collect::<Vec<_>>(),
    ]);
    Some((shape.to_string(), db.tables.iter().map(|(id, t)| (*id, t.version)).collect()))
}

/// Tells the open page when a database changed, here or on another computer. Only what did
/// change is named: each message makes the page read again, and stops what it was reading.
pub async fn watch(server: Shared) {
    let mut changes = server.data.store.subscribe();
    let mut last: HashMap<String, Told> = server
        .data
        .items(&["database"])
        .iter()
        .filter_map(|i| Some((i.id.clone(), told(&server.data, &i.id)?)))
        .collect();
    loop {
        let change = match changes.recv().await {
            Ok(change) => change,
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
            Err(_) => return,
        };
        if change.kind != "database" {
            continue;
        }
        let Some(now) = told(&server.data, &change.doc) else { continue };
        let before = last.insert(change.doc.clone(), now.clone());
        if before.as_ref().is_none_or(|b| b.0 != now.0) {
            gateway::event(&server, "database_changed", json!({ "databaseId": change.doc }));
        }
        for (table, version) in &now.1 {
            if before.as_ref().and_then(|b| b.1.get(table)) != Some(version) {
                gateway::event(
                    &server,
                    "database_table_changed",
                    json!({ "databaseId": change.doc, "tableId": table, "version": version }),
                );
            }
        }
    }
}

pub fn router() -> Router<Shared> {
    let column = "/dss/databases/{id}/tables/{table}/columns/{column}";
    Router::new()
        .route("/dss/databases", get(all).post(make))
        // No starter database: a new person starts with nothing.
        .route(
            "/dss/databases/starter",
            post(|| async { ok(json!({ "created": false, "databaseId": null, "tableId": null, "viewId": null })) }),
        )
        .route("/dss/databases/{id}", get(one))
        .route("/dss/databases/{id}/ops", post(ops))
        .route("/dss/databases/{id}/changes/{change}/undo", post(undo_change))
        .route("/dss/databases/{id}/tables/{table}/changes", get(changes))
        .route(&format!("{column}/casts"), get(casts))
        .route(&format!("{column}/conversion"), post(conversion))
        .route(&format!("{column}/infer-type"), post(infer))
        .route("/dss/databases/{id}/views/{view}/positions", get(positions))
        .route("/dss/databases/{id}/import", post(import))
        .route("/dss/databases/{id}/duplicate", post(copy))
        .route("/dss/databases/{id}/permissions", get(permissions).patch(share))
        // Other people's cursors in a table are not carried between computers.
        .route("/dss/databases/{id}/awareness", put(|| async { StatusCode::NO_CONTENT }))
        // A webhook needs a public address, which a computer does not have.
        .route("/dss/databases/{id}/webhooks", get(|| async { ok(json!([])) }))
        .route("/dss/databases/{id}/webhooks/{hook}", delete(|| async { StatusCode::NO_CONTENT }))
}
